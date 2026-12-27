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
    key.verify_strict(bytes, &Signature::from_slice(signature)?)
        .context("Неверная подпись релиза")?;
    let manifest: Manifest = serde_json::from_slice(bytes)?;
    ensure!(
        manifest.arch == std::env::consts::ARCH,
        "Пакет для другой архитектуры"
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
        "Неверное описание релиза"
    );
    semver::Version::parse(&manifest.version)?;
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
            Some(v) => {
                serde_json::from_value(v.clone()).context("Выберите доступный канал обновлений")
            }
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
fn supports(base: &str) -> bool {
    official(base)
        || base
            .strip_prefix("file://")
            .is_some_and(|dir| Path::new(dir).join("prereleases.json").is_file())
}
fn candidate(index: &Value, arch: &str) -> Result<String> {
    let rows = index.as_array().context("Нет списка выпусков")?;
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
        .context("Для этой архитектуры пока нет опубликованного предрелиза с подписью")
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
pub fn history(source: &str) -> Vec<Value> {
    source
        .split("\n## v")
        .skip(1)
        .filter_map(|block| {
            let (version, text) = block.split_once('\n')?;
            let version = version.trim();
            semver::Version::parse(version).ok()?;
            let changes = text
                .lines()
                .filter_map(|line| line.strip_prefix("- "))
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(360).collect::<String>())
                .take(24)
                .collect::<Vec<_>>();
            (!changes.is_empty()).then(|| json!({"version":version,"changes":changes}))
        })
        .take(24)
        .collect()
}
impl Channel {
    async fn resolve(&mut self, track: Track) -> Result<Option<String>> {
        let expected = match track {
            Track::Installed => return Ok(None),
            Track::Stable => {
                ensure!(
                    official(&self.base),
                    "Для собственного источника используйте канал установки"
                );
                self.base = format!("{RELEASES}/latest/download");
                return Ok(None);
            }
            Track::Prerelease => {
                if let Some(dir) = self.base.strip_prefix("file://") {
                    let bytes =
                        read_limited(&Path::new(dir).join("prereleases.json"), 4 * 1024 * 1024)
                            .context("В локальном источнике нет списка предрелизов")?;
                    let version =
                        candidate(&serde_json::from_slice(&bytes)?, std::env::consts::ARCH)?;
                    self.base = format!("{}/previews/v{version}", self.base);
                    version
                } else {
                    ensure!(
                        official(&self.base),
                        "Для этого источника предрелизы недоступны"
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
                        "Список выпусков Arivo",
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
            "Версия пакета не соответствует выбранному предрелизу"
        );
        ensure!(
            track != Track::Stable || !preview(&m.version),
            "Стабильный канал вернул предрелиз. Установка отменена"
        );
        if track == Track::Installed && official(&self.base) {
            if let Some(pinned) = self.base.strip_prefix(&format!("{RELEASES}/download/v")) {
                ensure!(
                    pinned == m.version,
                    "Версия пакета не совпадает с закреплённым выпуском"
                )
            } else {
                ensure!(
                    !preview(&m.version),
                    "Стабильный канал вернул предрелиз. Установка отменена"
                )
            }
        }
        Ok(m)
    }
    fn load() -> Result<Self> {
        let base = fs::read_to_string("/etc/arivo/channel")
            .context("Канал релизов не настроен. Установите подписанный пакет")?;
        let key =
            VerifyingKey::from_public_key_pem(&fs::read_to_string("/etc/arivo/release.pub")?)?;
        let base = base.trim().trim_end_matches('/').to_owned();
        ensure!(
            base.starts_with("https://") || base.starts_with("file:///"),
            "Нужен HTTPS или локальный каталог"
        );
        Ok(Self { base, key })
    }
    async fn download(&self, suffix: &str, dest: &Path, limit: u64) -> Result<()> {
        let file = match suffix {
            "CHANGELOG.md" | "CHANGELOG.sig" => suffix.to_string(),
            _ => format!("arivo-linux-{}.{}", std::env::consts::ARCH, suffix),
        };
        if let Some(dir) = self.base.strip_prefix("file://") {
            let source = Path::new(dir).join(file);
            ensure!(
                fs::symlink_metadata(&source)?.is_file() && fs::metadata(&source)?.len() <= limit,
                "Пакет недоступен"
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
        .context("Не удалось получить релиз")?;
        Ok(())
    }
    async fn release_notes(&self, tmp: &Path, version: &str) -> Result<Value> {
        let file = tmp.join("CHANGELOG.md");
        let signature = tmp.join("CHANGELOG.sig");
        self.download("CHANGELOG.md", &file, 128 * 1024).await?;
        self.download("CHANGELOG.sig", &signature, 64).await?;
        let bytes = read_limited(&file, 128 * 1024)?;
        self.key.verify_strict(
            &bytes,
            &Signature::from_slice(&read_limited(&signature, 64)?)?,
        )?;
        let notes = history(std::str::from_utf8(&bytes)?);
        notes
            .into_iter()
            .find(|row| row["version"] == version)
            .context("В истории нет этой версии")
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
            "Контрольная сумма архива не совпала"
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
            "Контрольная сумма пакета не совпала"
        );
        binary.sync_all()?;
        binary.set_permissions(fs::Permissions::from_mode(0o755))?;
        drop(binary);
        let version = output(
            program(path.to_str().context("Путь к пакету")?).arg("--version"),
            8,
            1024,
        )
        .await?;
        ensure!(
            String::from_utf8(version)?.trim() == format!("arivo {}", m.version),
            "Версия пакета не совпала"
        );
        Ok(path)
    }
}
fn service() -> Result<&'static str> {
    match fs::read_to_string("/etc/arivo/role")?.trim() {
        "panel" => Ok("arivo.service"),
        "agent" => Ok("arivo-agent.service"),
        _ => bail!("Неизвестная роль"),
    }
}
fn status(root: &Path) -> Result<Value> {
    let file = root.join("update-state.json");
    let last: Value = if file.exists() {
        serde_json::from_slice(&fs::read(file)?)?
    } else {
        json!({})
    };
    let cache = root.join("release-check.json");
    let cached: Value = if cache.exists() {
        serde_json::from_slice(&fs::read(cache)?)?
    } else {
        json!({})
    };
    let base = fs::read_to_string("/etc/arivo/channel").unwrap_or_default();
    let base = base.trim().trim_end_matches('/');
    let mut result = json!({"current":VERSION,"available":cached["available"],"checked":cached["checked"],"configured":!base.is_empty(),
        "checked_track":cached.get("track").and_then(Value::as_str).unwrap_or("installed"),
        "pinned":official_pin(base).is_some(),"pinned_version":official_pin(base),
        "official":official(base),"prerelease_supported":supports(base),
        "rollback":root.join("previous/arivo").is_file(),"last":last,"notes":cached["notes"]});
    annotate(&mut result, Track::parse(&cached).unwrap_or_default());
    Ok(result)
}
fn report(root: &Path, request_id: Uuid, state: &str, detail: &str) -> Result<()> {
    write_atomic(
        &root.join("update-state.json"),
        serde_json::to_vec(
            &json!({"state":state,"message":detail,"time":now(),"request_id":request_id}),
        )?,
        0o600,
    )
}
fn copy_binary(from: &Path, to: &Path) -> Result<()> {
    let dir = to.parent().context("Не найден каталог установки")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::copy(&mut fs::File::open(from)?, tmp.as_file_mut())?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    tmp.as_file().sync_all()?;
    tmp.persist(to)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
fn backup(dir: &Path) -> Result<()> {
    fs::create_dir(dir)?;
    copy_binary(Path::new(BIN), &dir.join("arivo"))?;
    // The service has stopped. Copy the closed database and any residual WAL
    // together, without loading user-controlled SQLite extensions as root.
    for name in ["arivo.sqlite", "arivo.sqlite-wal", "agent.json"] {
        let src = Path::new(HOME).join(name);
        if src.exists() {
            ensure!(
                fs::symlink_metadata(&src)?.is_file(),
                "Недопустимый файл в каталоге данных"
            );
            use std::os::unix::fs::OpenOptionsExt;
            let mut reader = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(src)?;
            let mut dest = fs::File::create(dir.join(name))?;
            std::io::copy(&mut reader, &mut dest)?;
            dest.sync_all()?;
        }
    }
    Ok(())
}
fn restore(dir: &Path) -> Result<()> {
    ensure!(dir.join("arivo").is_file(), "Предыдущий релиз отсутствует");
    copy_binary(&dir.join("arivo"), Path::new(BIN))?;
    let uid = std::os::unix::fs::MetadataExt::uid(&fs::metadata(HOME)?);
    let gid = std::os::unix::fs::MetadataExt::gid(&fs::metadata(HOME)?);
    for name in [
        "arivo.sqlite",
        "arivo.sqlite-wal",
        "arivo.sqlite-shm",
        "agent.json",
    ] {
        let dest = Path::new(HOME).join(name);
        let source = dir.join(name);
        if source.is_file() {
            let mut tmp = tempfile::NamedTempFile::new_in(HOME)?;
            std::io::copy(&mut fs::File::open(source)?, tmp.as_file_mut())?;
            tmp.as_file().sync_all()?;
            std::os::unix::fs::fchown(tmp.as_file(), Some(uid), Some(gid))?;
            tmp.persist(dest)?;
        } else if matches!(name, "arivo.sqlite-shm" | "arivo.sqlite-wal") && dest.exists() {
            fs::remove_file(dest)?;
        }
    }
    Ok(())
}
async fn control(op: &str, svc: &str) -> Result<()> {
    output(program("/usr/bin/systemctl").args([op, svc]), 45, 2048).await?;
    Ok(())
}
fn stopped(properties: &str) -> bool {
    ["ActiveState=inactive", "MainPID=0", "ControlPID=0"]
        .iter()
        .all(|expected| properties.lines().any(|line| line == *expected))
}
async fn stop(svc: &str, docker: bool) -> Result<()> {
    control("stop", svc).await?;
    let state = output(
        program("/usr/bin/systemctl").args([
            "show",
            "--all",
            "--property=ActiveState,MainPID,ControlPID",
            svc,
        ]),
        10,
        2048,
    )
    .await?;
    ensure!(
        stopped(std::str::from_utf8(&state)?),
        "Не подтверждена остановка {svc}"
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
            "Контейнер arivo-panel ещё существует"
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
            bail!("Файлы не заменены. {error:#}. Не удалось запустить прежнюю службу: {restart:#}");
        }
        return Err(error);
    }
    Ok(())
}
async fn recover(
    root: &Path,
    tmp: tempfile::TempDir,
    stop: impl Future<Output = Result<()>>,
    restore: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let emergency = root.join("recovery");
    let saved = tmp.path().join("before");
    // Keep the only pre-switch snapshot even if rotation or service control fails.
    let promote = || -> std::io::Result<()> {
        if emergency.try_exists()? {
            fs::rename(&emergency, tmp.path().join("prior-recovery"))?;
        }
        fs::rename(&saved, &emergency)
    };
    if let Err(e) = promote() {
        let _dir = tmp.keep();
        bail!("Не удалось переместить копию из {}: {e}", saved.display());
    }
    stop.await.map_err(|e| {
        anyhow::anyhow!(
            "Остановка не подтверждена. Файлы не заменены. Копия в {}. {e:#}",
            emergency.display()
        )
    })?;
    restore(&emergency)
}
async fn healthy(svc: &str) -> Result<()> {
    let panel = svc == "arivo.service";
    for _ in 0..if panel { 20 } else { 60 } {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if control("is-active", svc).await.is_err() {
            continue;
        }
        if panel {
            if crate::install::health(Path::new("/etc/arivo/panel.env"))
                .await
                .is_ok()
            {
                return Ok(());
            }
        } else if fs::metadata("/run/arivo/connected").is_ok() {
            return Ok(());
        }
    }
    bail!("Проверка новой версии не пройдена")
}
pub async fn perform(
    op: Op,
    expected: Option<&str>,
    request_id: Option<Uuid>,
    track: Track,
) -> Result<Value> {
    ensure!(
        crate::install::root(),
        "Запустите локальное обновление через sudo"
    );
    let root = Path::new(ROOT);
    if op == Op::Status {
        return status(root);
    }
    let id = request_id.unwrap_or_else(Uuid::new_v4);
    let result = run(root, op, expected, id, track).await;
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
    lock.try_lock().context("Уже выполняется задание на узле")?;
    if matches!(op, Op::Apply | Op::Rollback) {
        crate::netchange::guard(root)?;
    }
    let tmp = tempfile::Builder::new()
        .prefix("update-")
        .tempdir_in(root)?;
    let previous = root.join("previous");
    let new = if op == Op::Rollback {
        ensure!(previous.join("arivo").is_file(), "Нет сохранённой версии");
        None
    } else {
        let mut src = Channel::load()?;
        ensure!(
            op != Op::Apply || track != Track::Prerelease || expected.is_some(),
            "Укажите проверенную версию предрелиза"
        );
        let m = src.checked(track, tmp.path()).await?;
        ensure!(
            expected.is_none_or(|v| v == m.version),
            "Версия канала изменилась. Проверьте релиз заново"
        );
        let newer = semver::Version::parse(&m.version)?
            .cmp_precedence(&semver::Version::parse(VERSION)?)
            .is_gt();
        // Optional signed notes must never prevent an otherwise verified update.
        let notes = if newer && op == Op::Check {
            tokio::time::timeout(
                std::time::Duration::from_secs(8),
                src.release_notes(tmp.path(), &m.version),
            )
            .await
            .ok()
            .and_then(Result::ok)
        } else {
            None
        };
        let check = json!({"checked":now(),"track":track,"available":m.version,"newer":newer,"notes":notes});
        write_atomic(
            &root.join("release-check.json"),
            serde_json::to_vec(&check)?,
            0o600,
        )?;
        if op == Op::Check {
            return status(root);
        }
        ensure!(newer, "Более новой версии нет");
        let db_size = fs::metadata(Path::new(HOME).join("arivo.sqlite")).map_or(0, |m| m.len());
        ensure!(
            crate::metrics::space(root)?.2 > db_size + m.bytes * 3 + 100 * 1024 * 1024,
            "Недостаточно места для резервной копии"
        );
        Some(src.unpack(tmp.path(), &m).await?)
    };
    let saved = tmp.path().join("before");
    let svc = service()?;
    let docker = svc == "arivo.service" && crate::install::installed_mode()? == "docker";
    report(root, id, "switching", "Переключение версии")?;
    prepare_switch(stop(svc, docker), || backup(&saved), control("start", svc)).await?;
    let switch = async {
        if let Some(bin) = new {
            copy_binary(&bin, Path::new(BIN))?
        } else {
            restore(&previous)?
        }
        control("start", svc).await?;
        healthy(svc).await
    }
    .await;
    if let Err(e) = switch {
        recover(root, tmp, stop(svc, docker), restore).await?;
        control("start", svc).await?;
        healthy(svc).await?;
        report(
            root,
            id,
            "reverted",
            "Сбой обновления. Восстановлены предыдущая версия и данные",
        )?;
        bail!("Новая версия не прошла проверку: {e}. Выполнен откат")
    }
    if previous.exists() {
        fs::rename(&previous, tmp.path().join("older"))?;
    }
    fs::rename(saved, previous)?;
    if op == Op::Rollback {
        report(
            root,
            id,
            "rolled_back",
            "Восстановлена предыдущая версия и база данных",
        )?;
    } else {
        report(root, id, "done", "Проверка службы пройдена")?;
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
        run.arg("rollback");
    }
    run.arg("--request-id").arg(id.to_string());
    if op == Op::Apply {
        ensure!(
            track != Track::Prerelease || expected.as_deref().is_some_and(preview),
            "Для предрелиза требуется точная предварительная версия"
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
    output(&mut run, 12, 1024).await?;
    report(root, id, "queued", "Задание принято")?;
    Ok(json!({"state":"queued","request_id":id}))
}
fn record_failure(root: &Path, id: Uuid, e: &anyhow::Error) -> Result<()> {
    let reverted = status(root)
        .is_ok_and(|s| s["last"]["state"] == "reverted" && s["last"]["request_id"] == json!(id));
    if reverted {
        return Ok(());
    }
    report(root, id, "failed", &e.to_string())
        .with_context(|| format!("{e:#}. Не удалось записать статус обновления"))
}
#[cfg(test)]
mod tests {
    use super::*;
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
