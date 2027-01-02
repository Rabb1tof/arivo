//! Signed updates. The channel and release key are owned by root, not by
//! the web account. An independent systemd task survives the service restart.
use crate::{
    broker::{output, program},
    now,
    runtime::read_limited,
    util::write_atomic,
};
use anyhow::{Context, Result, bail, ensure};
use ed25519_dalek::{Signature, VerifyingKey, pkcs8::DecodePublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
const ROOT: &str = "/var/lib/arivo-executor";
const BIN: &str = "/usr/local/bin/arivo";
const HOME: &str = "/var/lib/arivo";
const VERSION: &str = env!("CARGO_PKG_VERSION");
#[path = "reinstall.rs"]
pub(crate) mod reinstall;
#[path = "update_switch.rs"]
mod switching;
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Check,
    Apply,
    Rollback,
    Status,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Manifest {
    arch: String,
    version: String,
    bytes: u64,
    sha256: String,
    archive_sha256: String,
}
fn verify(bytes: &[u8], signature: &[u8], key: &VerifyingKey) -> Result<Manifest> {
    key.verify_strict(
        bytes,
        &Signature::from_slice(signature)
            .map_err(|e| crate::language::Msg("server.installer.signature").because(e))?,
    )
    .map_err(|e| crate::language::Msg("server.installer.signature").because(e))?;
    let manifest: Manifest = serde_json::from_slice(bytes)
        .map_err(|e| crate::language::Msg("server.installer.release_info").because(e))?;
    ensure!(
        manifest.arch == std::env::consts::ARCH,
        crate::language::Msg("server.installer.architecture")
    );
    ensure!(
        manifest.bytes > 0
            && manifest.bytes <= 64 * 1024 * 1024
            && manifest.archive_sha256.len() == 64
            && manifest
                .archive_sha256
                .bytes()
                .all(|x| x.is_ascii_hexdigit())
            && manifest.sha256.len() == 64
            && manifest.sha256.bytes().all(|x| x.is_ascii_hexdigit()),
        crate::language::Msg("server.installer.release_info")
    );
    semver::Version::parse(&manifest.version)
        .map_err(|e| crate::language::Msg("server.installer.release_info").because(e))?;
    Ok(manifest)
}
// Public channels are resolved exclusively by the executor. A client
// supplies a choice, never a download URL, signing key or filesystem path.
const RELEASES: &str = "https://github.com/Rabb1tof/arivo/releases";
const INDEX: &str = "https://api.github.com/repos/Rabb1tof/arivo/releases?per_page=50";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    #[default]
    Installed,
    Stable,
    Prerelease,
}
impl Track {
    pub fn parse(data: &Value) -> Result<Self> {
        match data.get("track") {
            None => Ok(Self::Installed),
            Some(v) => serde_json::from_value(v.clone())
                .map_err(|e| crate::language::Msg("server.installer.channel").because(e)),
        }
    }
    pub fn initial(&self) -> bool {
        *self == Self::Installed
    }
    fn flag(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Stable => "stable",
            Self::Prerelease => "prerelease",
        }
    }
}
pub fn preview(version: &str) -> bool {
    semver::Version::parse(version).is_ok_and(|v| !v.pre.is_empty())
}
fn official_pin(base: &str) -> Option<&str> {
    base.strip_prefix(&format!("{RELEASES}/download/v"))
        .filter(|s| semver::Version::parse(s).is_ok())
}
fn official(base: &str) -> bool {
    base == format!("{RELEASES}/latest/download") || official_pin(base).is_some()
}

// Never turn a custom feed, an older unmarked cache, or a URL supplied by
// a peer into a public link. The executor marks the source at verification.
pub(crate) fn release_page(status: &Value) -> Option<String> {
    let version = status["available"].as_str()?;
    (status["official"] == true
        && status["checked_official"] == true
        && status["track"].is_string()
        && status["track"] == status["checked_track"]
        && version.len() <= 90
        && !version.contains('+')
        && semver::Version::parse(version).is_ok())
    .then(|| format!("{RELEASES}/tag/v{version}"))
}

fn published_installer(release: &Value, version: &str) -> bool {
    let uploaded = |file: &str| {
        release["assets"].as_array().is_some_and(|assets| {
            assets
                .iter()
                .any(|a| a["name"] == file && a["state"] == "uploaded")
        })
    };
    release["tag_name"] == format!("v{version}")
        && release["draft"] == false
        && release["prerelease"] == preview(version)
        && uploaded("install.sh")
        && ["x86_64", "aarch64"].iter().all(|arch| {
            ["json", "sig", "gz"]
                .iter()
                .all(|suffix| uploaded(&format!("arivo-linux-{arch}.{suffix}")))
        })
}

/// Never derive an installer URL from the invitation, a mirror or the response body.
pub(crate) async fn installer_info(status: &Value) -> Value {
    let source = if status["official"] == true {
        "official"
    } else if status["configured"] == true {
        "custom"
    } else {
        "unknown"
    };
    let mut result = json!({"version":VERSION, "prerelease":preview(VERSION), "source":source, "published":false});
    if source != "official" {
        return result;
    }
    let verify = async {
        let client = reqwest::Client::builder()
            .user_agent("Arivo agent installer")
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(4))
            .build()?;
        let address =
            format!("https://api.github.com/repos/Rabb1tof/arivo/releases/tags/v{VERSION}");
        let bytes = crate::recipes::download(
            &client,
            &address,
            1024 * 1024,
            crate::recipes::Download::Releases,
        )
        .await?;
        let info: Value = serde_json::from_slice(&bytes)?;
        Ok::<bool, anyhow::Error>(published_installer(&info, VERSION))
    };
    result["published"] = json!(verify.await.unwrap_or(false));
    result
}
fn supports(base: &str) -> bool {
    official(base)
        || base
            .strip_prefix("file://")
            .is_some_and(|dir| Path::new(dir).join("prereleases.json").is_file())
}
fn candidate(index: &Value, arch: &str) -> Result<String> {
    let rows = index
        .as_array()
        .ok_or(crate::language::Msg("server.installer.releases"))?;
    let stem = format!("arivo-linux-{arch}.");
    rows.iter()
        .filter(|row| row["draft"] == false && row["prerelease"] == true)
        .filter_map(|row| {
            let tag = row["tag_name"].as_str()?.strip_prefix('v')?;
            if tag.len() > 90 || tag.contains('+') {
                return None;
            }
            let version = semver::Version::parse(tag).ok()?;
            if version.pre.is_empty() {
                return None;
            }
            let assets = row["assets"].as_array()?;
            ["json", "sig", "gz"]
                .iter()
                .all(|ext| {
                    assets
                        .iter()
                        .any(|a| a["name"] == format!("{stem}{ext}") && a["state"] == "uploaded")
                })
                .then_some(version)
        })
        .max()
        .map(|v| v.to_string())
        .ok_or_else(|| crate::language::Msg("server.installer.none").into())
}

// Status is always tagged with its channel, so a failed refresh or a CLI
// check cannot silently relabel a previously cached build.
pub fn annotate(status: &mut Value, track: Track) {
    status["track"] = json!(track);
    let checked = status
        .get("checked_track")
        .and_then(Value::as_str)
        .unwrap_or("installed");
    if checked != track.flag() {
        for key in ["available", "checked", "notes"] {
            status[key] = Value::Null;
        }
    }
    status["prerelease"] = json!(preview(status["current"].as_str().unwrap_or_default()));
    status["available_prerelease"] =
        json!(preview(status["available"].as_str().unwrap_or_default()));
}

struct Channel {
    base: String,
    key: VerifyingKey,
}
#[path = "release_notes.rs"]
mod release_notes;
pub(crate) use release_notes::history;

impl Channel {
    async fn resolve(&mut self, track: Track) -> Result<Option<String>> {
        let expected = match track {
            Track::Installed => return Ok(None),
            Track::Stable => {
                ensure!(
                    official(&self.base),
                    crate::language::Msg("server.installer.custom")
                );
                self.base = format!("{RELEASES}/latest/download");
                return Ok(None);
            }
            Track::Prerelease => {
                if let Some(dir) = self.base.strip_prefix("file://") {
                    let bytes =
                        read_limited(&Path::new(dir).join("prereleases.json"), 4 * 1024 * 1024)
                            .map_err(|e| {
                                crate::language::Msg("server.installer.local_source").because(e)
                            })?;
                    let version =
                        candidate(&serde_json::from_slice(&bytes)?, std::env::consts::ARCH)?;
                    self.base = format!("{}/previews/v{version}", self.base);
                    version
                } else {
                    ensure!(
                        official(&self.base),
                        crate::language::Msg("server.installer.unsupported")
                    );
                    let client = reqwest::Client::builder()
                        .https_only(true)
                        .user_agent("Arivo signed releases")
                        .redirect(reqwest::redirect::Policy::none())
                        .connect_timeout(Duration::from_secs(8))
                        .timeout(Duration::from_secs(18))
                        .build()?;
                    let bytes = crate::recipes::download(
                        &client,
                        INDEX,
                        4 * 1024 * 1024,
                        crate::recipes::Download::Releases,
                    )
                    .await?;
                    let version =
                        candidate(&serde_json::from_slice(&bytes)?, std::env::consts::ARCH)?;
                    self.base = format!("{RELEASES}/download/v{version}");
                    version
                }
            }
        };
        Ok(Some(expected))
    }
    async fn checked(&mut self, track: Track, tmp: &Path) -> Result<Manifest> {
        let published = self.resolve(track).await?;
        let m = self.verify(tmp).await?;
        ensure!(
            published.as_ref().is_none_or(|v| *v == m.version),
            crate::language::Msg("server.installer.different_preview")
        );
        ensure!(
            track != Track::Stable || !preview(&m.version),
            crate::language::Msg("server.installer.stable")
        );
        if track == Track::Installed && official(&self.base) {
            if let Some(pinned) = self.base.strip_prefix(&format!("{RELEASES}/download/v")) {
                ensure!(
                    pinned == m.version,
                    crate::language::Msg("server.installer.pinned")
                )
            } else {
                ensure!(
                    !preview(&m.version),
                    crate::language::Msg("server.installer.stable")
                )
            }
        }
        Ok(m)
    }
    fn load() -> Result<Self> {
        let base = fs::read_to_string("/etc/arivo/channel")
            .map_err(|e| crate::language::Msg("server.installer.unconfigured").because(e))?;
        let key =
            VerifyingKey::from_public_key_pem(&fs::read_to_string("/etc/arivo/release.pub")?)?;
        let base = base.trim().trim_end_matches('/').to_owned();
        ensure!(
            base.starts_with("https://") || base.starts_with("file:///"),
            crate::language::Msg("server.installer.source")
        );
        Ok(Self { base, key })
    }
    async fn download(&self, suffix: &str, dest: &Path, limit: u64) -> Result<()> {
        let file = match suffix {
            "json" | "sig" | "gz" => format!("arivo-linux-{}.{}", std::env::consts::ARCH, suffix),
            name if release_notes::allowed_file(name) => name.to_owned(),
            _ => bail!(crate::language::Msg("server.update.unknown")),
        };
        if let Some(dir) = self.base.strip_prefix("file://") {
            let source = Path::new(dir).join(file);
            ensure!(
                fs::symlink_metadata(&source)?.is_file() && fs::metadata(&source)?.len() <= limit,
                crate::language::Msg("server.installer.unavailable")
            );
            fs::copy(source, dest)?;
            return Ok(());
        }
        let url = format!("{}/{file}", self.base);
        output(
            program("/usr/bin/curl")
                .args([
                    "--disable",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--max-filesize",
                    &limit.to_string(),
                    "--connect-timeout",
                    "10",
                    "--max-time",
                    "120",
                    "--output",
                ])
                .arg(dest)
                .arg(url),
            125,
            1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.installer.fetch").because(e))?;
        Ok(())
    }
    async fn verify(&self, tmp: &Path) -> Result<Manifest> {
        let meta = tmp.join("manifest");
        let sig = tmp.join("signature");
        self.download("json", &meta, 8192).await?;
        self.download("sig", &sig, 64).await?;
        verify(
            &read_limited(&meta, 8192)?,
            &read_limited(&sig, 64)?,
            &self.key,
        )
    }
    async fn unpack(&self, tmp: &Path, m: &Manifest) -> Result<PathBuf> {
        let archive = tmp.join("download.gz");
        self.download("gz", &archive, 64 * 1024 * 1024).await?;
        let mut archive_sum = Sha256::new();
        std::io::copy(&mut fs::File::open(&archive)?, &mut archive_sum)?;
        ensure!(
            data_encoding::HEXLOWER.encode(&archive_sum.finalize()) == m.archive_sha256,
            crate::language::Msg("server.installer.archive_checksum")
        );
        let path = tmp.join("arivo");
        let mut reader = flate2::read::GzDecoder::new(fs::File::open(archive)?).take(m.bytes + 1);
        let mut binary = fs::File::create(&path)?;
        let mut sum = Sha256::new();
        let mut buf = vec![0u8; 65536];
        let mut n = 0;
        loop {
            let got = reader.read(&mut buf)?;
            if got == 0 {
                break;
            }
            sum.update(&buf[..got]);
            binary.write_all(&buf[..got])?;
            n += got as u64;
        }
        ensure!(
            n == m.bytes && data_encoding::HEXLOWER.encode(&sum.finalize()) == m.sha256,
            crate::language::Msg("server.installer.package_checksum")
        );
        binary.sync_all()?;
        binary.set_permissions(fs::Permissions::from_mode(0o755))?;
        drop(binary);
        let version = output(
            program(
                path.to_str()
                    .ok_or(crate::language::Msg("server.installer.package_path"))?,
            )
            .arg("--version"),
            8,
            1024,
        )
        .await?;
        ensure!(
            String::from_utf8(version)?.trim() == format!("arivo {}", m.version),
            crate::language::Msg("server.installer.package_version")
        );
        Ok(path)
    }
}
fn service() -> Result<&'static str> {
    match fs::read_to_string("/etc/arivo/role")?.trim() {
        "panel" => Ok("arivo.service"),
        "agent" => Ok("arivo-agent.service"),
        _ => bail!(crate::language::Msg("server.installer.unknown_role")),
    }
}
fn status(root: &Path) -> Result<Value> {
    let file = root.join("update-state.json");
    let mut last: Value = if file.exists() {
        serde_json::from_slice(&fs::read(file)?)?
    } else {
        json!({})
    };
    if let Some(message) = crate::language::Text::from_server(&last["labels"]["message"]) {
        last["message"] = json!(message.to_string());
    }
    let cache = root.join("release-check.json");
    let cached: Value = if cache.exists() {
        serde_json::from_slice(&fs::read(cache)?)?
    } else {
        json!({})
    };
    let base = fs::read_to_string("/etc/arivo/channel").unwrap_or_default();
    let base = base.trim().trim_end_matches('/');
    let pending = switching::guard(root).is_err();
    let mut previous = if pending {
        None
    } else {
        compatible(&root.join("previous"), false).ok()
    };
    let blocked = previous
        .as_deref()
        .and_then(|version| rollback_policy(root, version).err());
    if blocked.is_some() {
        previous = None;
    }
    let mut result = json!({"current":VERSION,"available":cached["available"],"checked":cached["checked"],"configured":!base.is_empty(),
        "checked_track":cached.get("track").and_then(Value::as_str).unwrap_or("installed"),
        "pinned":official_pin(base).is_some(),"pinned_version":official_pin(base),
        "official":official(base),"checked_official":cached["official"] == true,"prerelease_supported":supports(base),
        "rollback":previous.is_some(),"rollback_version":previous,"last":last,"notes":cached["notes"]});
    result["emergency_copy"] = json!(root.join("update-recovery").is_dir());
    result["legacy_emergency_copy"] = json!(
        root.join("recovery/arivo.sqlite").is_file() || root.join("recovery/arivo").is_file()
    );
    let reason = if pending {
        result["switch_pending"] = json!(true);
        Some(switching::pending_reason(root))
    } else if blocked.is_some() {
        blocked
    } else if result["rollback"] != true && root.join("previous/arivo").is_file() {
        Some(INCOMPATIBLE)
    } else {
        None
    };
    if let Some(message) = reason {
        result["rollback_reason"] = json!(message);
        result["rollback_reason_key"] = json!(message.0);
    }
    annotate(&mut result, Track::parse(&cached).unwrap_or_default());
    Ok(result)
}
// Keep a plain English message for previous binaries. The display label is
// independent of state, version and the request ID used to reconcile retries.
fn report(
    root: &Path,
    request_id: Uuid,
    state: &str,
    detail: impl Into<crate::language::Text>,
) -> Result<()> {
    let mut labels = crate::language::Labels::default();
    let message = labels.set("message", detail);
    write_atomic(
        &root.join("update-state.json"),
        serde_json::to_vec(
            &json!({"state":state,"message":message,"labels":labels,"time":now(),"request_id":request_id}),
        )?,
        0o600,
    )
}
fn copy_binary(from: &Path, to: &Path) -> Result<()> {
    let dir = to
        .parent()
        .ok_or(crate::language::Msg("server.installer.directory"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::copy(&mut fs::File::open(from)?, tmp.as_file_mut())?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    tmp.as_file().sync_all()?;
    tmp.persist(to)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
const INCOMPATIBLE: crate::language::Msg = crate::language::Msg("server.installer.incompatible");

// This marker is written only by a binary supporting a binary-only manual
// rollback. Change the epoch for incompatible formats outside the SQL schema.
fn data_format() -> String {
    // Older programs cannot interpret the separate dpkg recovery grant.
    format_digest("arivo-grants-jobs-and-instances-v5-dpkg-recovery")
}

fn format_digest(epoch: &str) -> String {
    let sql = concat!(
        include_str!("../schema.sql"),
        include_str!("../migrations/002-deliveries.sql"),
        include_str!("../migrations/003-project-events.sql"),
        include_str!("../migrations/004-audit.sql"),
        include_str!("../migrations/005-requests.sql"),
        include_str!("../migrations/006-changes.sql")
    );
    crate::util::digest(format!("{epoch}\n{sql}"))
}

// The command may have waited in a menu or come from a different build.
// A saved version and its permissions must describe the installed executable.
pub(crate) fn guard_installed(root: &Path) -> Result<()> {
    check_command(root, Path::new(BIN), Path::new("/proc/self/exe"))
}

fn check_command(root: &Path, installed: &Path, running: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    switching::guard(root)?;
    let changed = crate::language::Msg("server.installer.program_changed");
    let current = fs::symlink_metadata(installed).map_err(|e| changed.because(e))?;
    let active = fs::metadata(running).map_err(|e| changed.because(e))?;
    ensure!(current.is_file() && active.is_file(), changed);
    if (current.dev(), current.ino()) != (active.dev(), active.ino()) {
        // Allow a separate copy of the exact build. /proc/self/exe follows
        // the running image even if its original path has been replaced.
        ensure!(
            current.len() == active.len()
                && file_digest(installed)? == stream_digest(fs::File::open(running)?)?,
            changed
        );
    }
    Ok(())
}

fn file_digest(path: &Path) -> Result<String> {
    ensure!(fs::symlink_metadata(path)?.is_file(), INCOMPATIBLE);
    stream_digest(fs::File::open(path)?)
}

fn stream_digest(mut file: fs::File) -> Result<String> {
    let mut sha = Sha256::new();
    std::io::copy(&mut file, &mut sha)?;
    Ok(data_encoding::HEXLOWER.encode(&sha.finalize()))
}

// Verify that the stopped database and the previous executable belong to the
// same saved set. A manual rollback still changes *only* the executable.
fn snapshot_proof(dir: &Path) -> Result<String> {
    let ids = ["arivo", "arivo.sqlite", "arivo.sqlite-wal", "agent.json"]
        .map(|name| -> Result<_> {
            let path = dir.join(name);
            if matches!(name, "arivo.sqlite-wal" | "agent.json") && !path.try_exists()? {
                return Ok(None);
            }
            file_digest(&path).map(Some)
        })
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    Ok(crate::util::digest(serde_json::to_vec(&ids)?))
}

fn mark_compatible(dir: &Path) -> Result<()> {
    write_atomic(
        &dir.join("compatibility.json"),
        serde_json::to_vec(
            &json!({"format":data_format(),"version":VERSION,"proof":snapshot_proof(dir)?}),
        )?,
        0o600,
    )
}

fn compatible(dir: &Path, verify: bool) -> Result<String> {
    let record: Value = serde_json::from_slice(
        &read_limited(&dir.join("compatibility.json"), 1024)
            .map_err(|e| INCOMPATIBLE.because(e))?,
    )
    .map_err(|e| INCOMPATIBLE.because(e))?;
    let version = record["version"].as_str().ok_or(INCOMPATIBLE)?;
    ensure!(
        record["format"] == data_format()
            && semver::Version::parse(version).is_ok()
            && dir.join("arivo").is_file()
            && dir.join("arivo.sqlite").is_file()
            && record["proof"].as_str().is_some_and(|s| s.len() == 64)
            && (!verify
                || record["proof"] == snapshot_proof(dir).map_err(|e| INCOMPATIBLE.because(e))?),
        INCOMPATIBLE
    );
    Ok(version.to_owned())
}

// Both status and the final check under deployment.lock must agree on
// the files that remain in place when only the executable is replaced.
fn legacy_dashboard(version: &str) -> bool {
    semver::Version::parse(version).is_ok_and(|v| {
        v.cmp_precedence(&semver::Version::parse("0.20.0-rc.3").unwrap())
            .is_lt()
    })
}

fn rollback_policy(root: &Path, version: &str) -> Result<Option<fs::File>, crate::language::Msg> {
    let guard = crate::local_policy::rollback_guard(version)
        .map_err(|_| crate::local_policy::ROLLBACK_PERMISSIONS)?;
    if !crate::ssh_config::rollback_compatible(version) {
        return Err(crate::language::Msg("server.installer.rollback_ssh"));
    }
    if semver::Version::parse(version).is_ok_and(|v| (v.major, v.minor) < (0, 20)) {
        if !matches!(root.join(crate::routes::REFRESH).try_exists(), Ok(false))
            || !crate::routes::list(root)
                .is_ok_and(|all| all.values().all(|route| route.editor.is_none()))
            || !crate::route_guard::load(root).is_ok_and(|grants| grants.is_empty())
            || !matches!(crate::traefik::guard_installed(), Ok(false))
            || !matches!(crate::dashboard::enabled(root), Ok(false))
        {
            return Err(crate::language::Msg("server.installer.rollback_routes"));
        }
        // Earlier Config readers reject an explicit tag. The previous app
        // release is still selectable after a binary-only rollback.
        let unsupported = crate::language::Msg("server.installer.rollback_image_tags");
        let instances = crate::runtime::visit_active(root, |item| {
            ensure!(item.config.image_tag.is_none(), unsupported);
            if !item.config.template.is_empty()
                && let Some(previous) = &item.runtime.previous
            {
                ensure!(uuid::Uuid::try_parse(previous).is_ok(), unsupported);
                let receipt = crate::runtime::state_dir(root, &item.config.id())
                    .join(previous)
                    .join("manifest.json");
                if receipt.try_exists()? {
                    let old: crate::deploy::Deployment =
                        serde_json::from_slice(&read_limited(&receipt, 1024 * 1024)?)?;
                    ensure!(
                        old.config.id() == item.config.id() && old.config.image_tag.is_none(),
                        unsupported
                    );
                }
            }
            Ok(())
        })
        .map_err(|_| unsupported)?;
        for id in instances.keys() {
            if !crate::uninstall::retained_compatible_with_legacy(root, id).unwrap_or(false) {
                return Err(unsupported);
            }
        }
    }
    if legacy_dashboard(version) {
        crate::routes::guard_start(root).map_err(|_| crate::routes::START_PENDING)?;
        crate::routes::dashboard_rollback(root).map_err(|_| crate::routes::DASHBOARD_ROLLBACK)?;
    }
    Ok(guard)
}

fn check_target(dir: &Path, expected: Option<&str>) -> Result<(String, Option<fs::File>)> {
    switching::guard(dir.parent().ok_or(INCOMPATIBLE)?)?;
    let target = compatible(dir, true)?;
    ensure!(
        expected.is_none_or(|v| v == target),
        crate::language::Msg("server.installer.rollback")
    );
    let guard = rollback_policy(dir.parent().ok_or(INCOMPATIBLE)?, &target)?;
    Ok((target, guard))
}

fn rollback_binary(dir: &Path, dest: &Path) -> Result<()> {
    compatible(dir, true)?;
    copy_binary(&dir.join("arivo"), dest)
}

fn backup(dir: &Path) -> Result<()> {
    snapshot(dir, Path::new(BIN), Path::new(HOME))?;
    mark_compatible(dir)
}
fn snapshot(dir: &Path, binary: &Path, home: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    ensure!(
        fs::symlink_metadata(home)?.is_dir(),
        crate::language::Msg("server.installer.data_dir")
    );
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    copy_binary(binary, &dir.join("arivo"))?;
    // The service has stopped. Copy the closed database and any residual WAL
    // together, without loading user-controlled SQLite extensions as root.
    for name in ["arivo.sqlite", "arivo.sqlite-wal", "agent.json"] {
        let src = home.join(name);
        if src.is_symlink() || src.try_exists()? {
            ensure!(
                fs::symlink_metadata(&src)?.is_file(),
                crate::language::Msg("server.installer.bad_file")
            );
            use std::os::unix::fs::OpenOptionsExt;
            let mut reader = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(src)?;
            let mut dest = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dir.join(name))?;
            std::io::copy(&mut reader, &mut dest)?;
            dest.sync_all()?;
        }
    }
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
fn restore_data(dir: &Path, home: &Path) -> Result<()> {
    let data = fs::symlink_metadata(home)?;
    ensure!(
        data.is_dir(),
        crate::language::Msg("server.installer.data_dir")
    );
    let uid = std::os::unix::fs::MetadataExt::uid(&data);
    let gid = std::os::unix::fs::MetadataExt::gid(&data);
    // An unregistered agent may legitimately have no database or identity.
    // Never combine a previously absent file with the old program. Preserve
    // unexpected new data for the administrator instead of silently erasing it.
    for name in ["arivo.sqlite", "agent.json"] {
        let to = home.join(name);
        let from = dir.join(name);
        ensure!(
            !to.is_symlink() && !from.is_symlink() && (from.try_exists()? || !to.try_exists()?),
            crate::language::Text {
                key: "server.update.files",
                args: serde_json::json!({"name":name})
            }
        );
    }
    for name in [
        "arivo.sqlite",
        "arivo.sqlite-wal",
        "arivo.sqlite-shm",
        "agent.json",
    ] {
        let dest = home.join(name);
        let source = dir.join(name);
        // SHM is derived from the closed DB and WAL, and is never part of
        // the authenticated snapshot. Do not copy it from a recovery folder.
        if name != "arivo.sqlite-shm" && source.is_file() {
            let mut tmp = tempfile::NamedTempFile::new_in(home)?;
            std::io::copy(&mut fs::File::open(source)?, tmp.as_file_mut())?;
            std::os::unix::fs::fchown(tmp.as_file(), Some(uid), Some(gid))?;
            tmp.as_file().sync_all()?;
            tmp.persist(dest)?;
        } else if matches!(name, "arivo.sqlite-shm" | "arivo.sqlite-wal")
            && (dest.is_symlink() || dest.try_exists()?)
        {
            fs::remove_file(dest)?;
        }
    }
    fs::File::open(home)?.sync_all()?;
    Ok(())
}
async fn control(op: &str, svc: &str) -> Result<()> {
    output(program("/usr/bin/systemctl").args([op, svc]), 45, 2048).await?;
    Ok(())
}
fn quiescent(properties: &str, state: &str) -> bool {
    let value = |key| properties.lines().find_map(|line| line.strip_prefix(key));
    value("ActiveState=") == Some(state)
        && value("MainPID=") == Some("0")
        && value("ControlPID=") == Some("0")
        && (state != "failed" || value("SubState=") == Some("failed"))
}
async fn stop(svc: &str, docker: bool) -> Result<()> {
    control("stop", svc).await?;
    let show = async || {
        output(
            program("/usr/bin/systemctl").args([
                "show",
                "--all",
                "--property=ActiveState,SubState,MainPID,ControlPID",
                svc,
            ]),
            10,
            2048,
        )
        .await
    };
    let mut state = show().await?;
    // A failed ExecStartPre can leave a stopped unit marked failed. Clear
    // only this unit's latched failure and require a fresh inactive proof.
    if quiescent(std::str::from_utf8(&state)?, "failed") {
        control("reset-failed", svc).await?;
        state = show().await?;
    }
    ensure!(
        quiescent(std::str::from_utf8(&state)?, "inactive"),
        crate::language::Text {
            key: "server.update.stop",
            args: serde_json::json!({"svc":svc})
        }
    );
    // The Docker client belongs to the unit, but the container can outlive it.
    if docker {
        let containers = crate::versions::docker(
            &["ps", "--all", "--quiet", "--filter", "name=^/arivo-panel$"],
            10,
        )
        .await?;
        ensure!(
            containers.is_empty(),
            crate::language::Msg("server.installer.present")
        );
    }
    Ok(())
}
// Before replacement there is nothing to restore. A failed post-stop probe
// must not strand the original installation. Emergency recovery after a
// replacement deliberately has a different rule and must fail closed.
async fn prepare_switch(
    stop: impl Future<Output = Result<()>>,
    save: impl FnOnce() -> Result<()>,
    start: impl Future<Output = Result<()>>,
) -> Result<()> {
    if let Err(error) = stop.await.and_then(|()| save()) {
        if let Err(restart) = start.await {
            return Err(crate::language::Msg("server.update.start").because(error.context(restart)));
        }
        return Err(error);
    }
    Ok(())
}
fn promote_recovery(root: &Path, saved: &Path) -> Result<()> {
    // The historical 'recovery' namespace belongs to restic and its trial
    // restores. Some older releases also left a panel DB there. Never move it.
    let emergency = root.join("update-recovery");
    if emergency.try_exists()? {
        fs::rename(
            &emergency,
            root.join(format!("update-recovery-{}", Uuid::new_v4())),
        )?;
    }
    fs::rename(saved, &emergency)?;
    fs::File::open(saved.parent().ok_or(INCOMPATIBLE)?)?.sync_all()?;
    fs::File::open(root)?.sync_all()?;
    Ok(())
}
async fn recover(
    root: &Path,
    tmp: tempfile::TempDir,
    stop: impl Future<Output = Result<()>>,
    restore: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let emergency = root.join("update-recovery");
    let saved = tmp.path().join("before");
    // Keep the only pre-switch snapshot even if rotation or service control fails.
    if let Err(e) = promote_recovery(root, &saved) {
        let _dir = tmp.keep();
        return Err(crate::language::Text {
            key: "server.update.move",
            args: serde_json::json!({"path":saved.display().to_string()}),
        }
        .because(e));
    }
    if let Err(error) = stop.await {
        // Keep a single verified directory. An interrupted hard-link copy
        // could leave a partial 'before' hiding the complete emergency set.
        let _ = tmp.keep();
        return Err(crate::language::Text {
            key: "server.update.uncertain",
            args: serde_json::json!({"path":emergency.display().to_string()}),
        }
        .because(error));
    }
    restore(&emergency)
}
async fn healthy_now(svc: &str) -> bool {
    if control("is-active", svc).await.is_err() {
        return false;
    }
    if svc == "arivo.service" {
        crate::install::health(Path::new("/etc/arivo/panel.env"))
            .await
            .is_ok()
    } else {
        fs::metadata("/run/arivo/connected").is_ok()
    }
}
async fn healthy(svc: &str) -> Result<()> {
    for _ in 0..if svc == "arivo.service" { 20 } else { 60 } {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if healthy_now(svc).await {
            return Ok(());
        }
    }
    bail!(crate::language::Msg("server.installer.verification"))
}
pub async fn perform(
    op: Op,
    expected: Option<&str>,
    request_id: Option<Uuid>,
    track: Track,
) -> Result<Value> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.installer.local_update")
    );
    let root = Path::new(ROOT);
    if matches!(op, Op::Status | Op::Check) {
        // Leave the marker in place if the worker is live, or the state is
        // too uncertain to rotate. status() will explain the disabled control.
        let _ = switching::reconcile(root).await;
    }
    if op == Op::Status {
        return status(root);
    }
    let id = request_id.unwrap_or_else(Uuid::new_v4);
    let result = async {
        // A scheduled switch may outlive the original broker request.
        if request_id.is_some() {
            crate::local_policy::authorize(&crate::broker::Task::Update {
                action: op,
                track,
                expected: expected.map(str::to_owned),
                request_id,
            })?;
        }
        run(root, op, expected, id, track).await
    }
    .await;
    if matches!(op, Op::Apply | Op::Rollback)
        && let Err(e) = &result
    {
        record_failure(root, id, e)?;
    }
    result
}
async fn run(root: &Path, op: Op, expected: Option<&str>, id: Uuid, track: Track) -> Result<Value> {
    let lock = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(root.join("deployment.lock"))?;
    lock.try_lock()
        .map_err(|e| crate::language::Msg("server.ops.node_task").because(e))?;
    if matches!(op, Op::Apply | Op::Rollback) {
        guard_installed(root)?;
        crate::netchange::guard(root)?;
        crate::ssh_config::guard(root)?;
    }
    let tmp = tempfile::Builder::new()
        .prefix("update-")
        .tempdir_in(root)?;
    let previous = root.join("previous");
    let mut permission_guard = None;
    let mut redirect_only = false;
    let new = if op == Op::Rollback {
        ensure!(
            previous.join("arivo").is_file(),
            crate::language::Msg("server.installer.saved")
        );
        let (target, guard) = check_target(&previous, expected)?;
        permission_guard = guard;
        redirect_only = legacy_dashboard(&target);
        None
    } else {
        let mut src = Channel::load()?;
        ensure!(
            op != Op::Apply || track != Track::Prerelease || expected.is_some(),
            crate::language::Msg("server.installer.prerelease")
        );
        let m = src.checked(track, tmp.path()).await?;
        ensure!(
            expected.is_none_or(|v| v == m.version),
            crate::language::Msg("server.installer.version_changed")
        );
        let newer = semver::Version::parse(&m.version)?
            .cmp_precedence(&semver::Version::parse(VERSION)?)
            .is_gt();
        // Optional signed notes must never prevent an otherwise verified update.
        let notes = if newer && op == Op::Check {
            src.release_notes(tmp.path(), &m.version).await.ok()
        } else {
            None
        };
        let verified_official = official(&src.base)
            && VerifyingKey::from_public_key_pem(include_str!("../packaging/release.pub"))
                .is_ok_and(|key| key == src.key);
        let check = json!({"checked":now(),"track":track,"available":m.version,"newer":newer,"notes":notes,"official":verified_official});
        write_atomic(
            &root.join("release-check.json"),
            serde_json::to_vec(&check)?,
            0o600,
        )?;
        if op == Op::Check {
            return status(root);
        }
        ensure!(newer, crate::language::Msg("server.installer.latest"));
        let db_size = fs::metadata(Path::new(HOME).join("arivo.sqlite")).map_or(0, |m| m.len());
        ensure!(
            crate::metrics::space(root)?.2 > db_size + m.bytes * 3 + 100 * 1024 * 1024,
            crate::language::Msg("server.installer.space")
        );
        Some(src.unpack(tmp.path(), &m).await?)
    };
    let saved = tmp.path().join("before");
    let svc = service()?;
    let docker = svc == "arivo.service" && crate::install::installed_mode()? == "docker";
    if svc == "arivo.service" {
        crate::routes::dashboard_switch(root, redirect_only).await?;
    }
    report(
        root,
        id,
        "switching",
        crate::language::Msg("server.update.switching"),
    )?;
    prepare_switch(
        stop(svc, docker),
        || {
            backup(&saved)?;
            let prior = previous.join("arivo");
            switching::begin(
                root,
                tmp.path(),
                id,
                new.as_deref().unwrap_or(&prior),
                op == Op::Rollback,
            )
        },
        control("start", svc),
    )
    .await?;
    let switch = async {
        if let Some(bin) = new {
            copy_binary(&bin, Path::new(BIN))?
        } else {
            // Manual rollback must never restore old credentials, agents,
            // queue entries, or previously cancelled maintenance windows.
            rollback_binary(&previous, Path::new(BIN))?;
            drop(permission_guard);
        }
        control("start", svc).await?;
        healthy(svc).await
    }
    .await;
    if let Err(e) = switch {
        // Record the move before either directory rename.
        if let Err(error) = switching::promoting(root, tmp.path()) {
            let _ = tmp.keep();
            return Err(error.context(switching::PENDING));
        }
        recover(root, tmp, stop(svc, docker), |emergency| {
            switching::restore_stopped(root, emergency, Path::new(BIN), Path::new(HOME))
        })
        .await?;
        control("start", svc).await?;
        healthy(svc).await?;
        switching::finish(root, Path::new(BIN))?;
        return Err(crate::language::Msg("server.update.rejected").because(e));
    }
    if let Err(e) = switching::finish(root, Path::new(BIN)) {
        // Keep both snapshots when rename or fsync cannot be confirmed.
        let _ = tmp.keep();
        return Err(e.context(switching::PENDING));
    }
    Ok(json!({"state":"done"}))
}
pub async fn broker(
    op: Op,
    expected: Option<String>,
    request_id: Option<Uuid>,
    track: Track,
) -> Result<Value> {
    if matches!(op, Op::Status | Op::Check) {
        return perform(op, None, None, track).await;
    }
    let root = Path::new(ROOT);
    let id = request_id.unwrap_or_else(Uuid::new_v4);
    switching::guard(root)?;
    let mut run = program("/usr/bin/systemd-run");
    run.args([
        "--quiet",
        "--collect",
        "--unit=arivo-update",
        "--on-active=2s",
        BIN,
        "update",
    ]);
    if op == Op::Rollback {
        let (version, _guard) = check_target(&root.join("previous"), expected.as_deref())?;
        run.arg("rollback").arg("--expected").arg(version);
    }
    run.arg("--request-id").arg(id.to_string());
    if op == Op::Apply {
        ensure!(
            track != Track::Prerelease || expected.as_deref().is_some_and(preview),
            crate::language::Msg("server.installer.exact")
        );
        if !track.initial() {
            run.arg("--track").arg(track.flag());
        }
    }
    if op == Op::Apply
        && let Some(ver) = expected
    {
        semver::Version::parse(&ver)?;
        run.arg("--expected").arg(ver);
    }
    // Once systemd-run has started, a lost reply or timeout cannot prove
    // the timer was not registered. Never submit the same switch to find out.
    let mut child = run
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| crate::language::Msg("server.installer.systemd").because(e))?;
    let status = tokio::time::timeout(Duration::from_secs(12), child.wait())
        .await
        .context(crate::broker::MissingMutationReply)?
        .context(crate::broker::MissingMutationReply)?;
    confirm_timer(status)?;
    report(
        root,
        id,
        "queued",
        crate::language::Msg("server.update.queued"),
    )
    .context(crate::broker::MissingMutationReply)?;
    Ok(json!({"state":"queued","request_id":id}))
}
fn confirm_timer(status: std::process::ExitStatus) -> Result<()> {
    ensure!(status.code().is_some(), crate::broker::MissingMutationReply);
    ensure!(
        status.success(),
        crate::language::Msg("server.installer.submit")
    );
    Ok(())
}
fn record_failure(root: &Path, id: Uuid, e: &anyhow::Error) -> Result<()> {
    let reverted = status(root)
        .is_ok_and(|s| s["last"]["state"] == "reverted" && s["last"]["request_id"] == json!(id));
    if reverted {
        return Ok(());
    }
    let detail = crate::problem::presentation(e)
        .unwrap_or_else(|| crate::language::Msg("server.update.failed").presentation());
    report(root, id, "failed", detail)
        .map_err(|error| crate::language::Msg("server.update.report").because(error))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_dashboard_redirects_need_provider_reconciliation() {
        for version in ["0.20.0-rc.1", "0.20.0-rc.2", "0.20.0-rc.2+lab"] {
            assert!(legacy_dashboard(version));
        }
        for version in ["0.20.0-rc.3", "0.20.0-rc.3+lab", "0.20.0", "0.21.0-rc.1"] {
            assert!(!legacy_dashboard(version));
        }
    }
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn release_signature_covers_version_arch_size_and_digest() {
        let key = SigningKey::from_bytes(&rand::random());
        let meta = Manifest {
            arch: std::env::consts::ARCH.into(),
            version: "0.2.0".into(),
            bytes: 8,
            sha256: crate::util::digest("artifact"),
            archive_sha256: crate::util::digest("archive"),
        };
        let raw = serde_json::to_vec(&meta).unwrap();
        let sig = key.sign(&raw).to_bytes();
        assert!(verify(&raw, &sig, &key.verifying_key()).is_ok());
        let mut edited = meta;
        edited.bytes = 9;
        assert!(
            verify(
                &serde_json::to_vec(&edited).unwrap(),
                &sig,
                &key.verifying_key()
            )
            .is_err()
        );
        assert!(verify(&raw, &sig[..60], &key.verifying_key()).is_err());
    }
}

#[cfg(test)]
#[path = "../tests/cases/update.rs"]
mod scenarios;
