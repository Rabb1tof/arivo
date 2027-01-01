//! Per-invocation Docker configuration. No login, daemon-wide config edit or
//! build argument is needed for either a private pull or a private FROM.
use super::{
    BTreeMap, Config, Path, Result, Value, ensure, field, json, program, resolve, text,
    write_atomic,
};
use anyhow::bail;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{collections::BTreeSet, time::Duration};
use tokio::process::Command;

pub fn check_host(host: &str) -> Result<()> {
    ensure!(
        !host.is_empty()
            && host.len() <= 255
            && host == host.to_lowercase()
            && !host.starts_with('.')
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            && !host.contains("..")
            && (host.contains('.') || host.contains(':') || host == "localhost"),
        crate::language::Msg("server.apps.registry_address")
    );
    let parsed = url::Url::parse(&format!("https://{host}/"))
        .map_err(|e| crate::language::Msg("server.apps.registry_name").because(e))?;
    ensure!(
        parsed.host().is_some() && !host.ends_with(':'),
        crate::language::Msg("server.apps.registry_port")
    );
    Ok(())
}

pub fn host(image: &str) -> &str {
    match image.split_once('/') {
        Some(("index.docker.io" | "registry-1.docker.io", _)) => "docker.io",
        Some((h, _)) if h.contains('.') || h.contains(':') || h == "localhost" => h,
        _ => "docker.io",
    }
}

use crate::problem::RegistryUnavailable as Temporary;
// Never return the daemon's raw message. It can contain a signed blob
// URL or the response body from a private registry.

pub(super) fn failure(raw: &[u8]) -> anyhow::Error {
    let s = String::from_utf8_lossy(raw).to_ascii_lowercase();
    let has = |names: &[&str]| names.iter().any(|v| s.contains(v));
    let reason = if has(&["toomanyrequests", "too many requests", "rate limit", "429 "]) {
        crate::language::Msg("server.apps.registry_rate")
    } else if has(&["certificate", "x509"]) {
        crate::language::Msg("server.apps.registry_certificate")
    } else if has(&[
        "unauthorized",
        "forbidden",
        "denied",
        "authentication required",
        "insufficient_scope",
        "401 ",
        "403 ",
    ]) {
        crate::language::Msg("server.apps.registry_denied")
    } else if has(&["manifest unknown", "no such manifest", "not found", "404 "]) {
        crate::language::Msg("server.apps.manifest_missing")
    } else if has(&["no matching manifest", "no match for platform"]) {
        crate::language::Msg("server.apps.unsupported_platform")
    } else if has(&[
        "digest mismatch",
        "verification failed",
        "checksum mismatch",
    ]) {
        crate::language::Msg("server.apps.image_verify")
    } else if has(&["no such host"]) {
        crate::language::Msg("server.apps.registry_dns")
    } else if has(&[
        "i/o timeout",
        "connection reset",
        "connection refused",
        "tls handshake timeout",
        "timeout awaiting response",
        "temporary failure",
        "context deadline exceeded",
        "unexpected eof",
        "service unavailable",
        "bad gateway",
        "gateway timeout",
        "502 bad",
        "503 service",
        "504 gateway",
    ]) || s.trim_end().ends_with(": eof")
    {
        return Temporary.into();
    } else if has(&["lookup "]) {
        crate::language::Msg("server.apps.registry_dns")
    } else {
        crate::language::Msg("server.apps.image_download")
    };
    anyhow::anyhow!(reason)
}

// Only the pull is safe to repeat. Keep the same arguments, credentials,
// pinned reference and total time budget. Do not retry a build or deployment.
async fn pull_command(cmd: &mut Command, seconds: u64) -> Result<()> {
    use std::time::Duration;
    use tokio::time::{Instant, sleep, timeout_at};
    let deadline = Instant::now() + Duration::from_secs(seconds);
    timeout_at(deadline, async {
        let mut attempt = super::checked_output(cmd, seconds, false).await;
        for delay in [1, 3] {
            if !matches!(&attempt,Err(e) if e.is::<Temporary>()) {
                break;
            }
            ensure!(
                Instant::now() + Duration::from_secs(delay) < deadline,
                crate::language::Msg("server.apps.pull_timeout")
            );
            sleep(Duration::from_secs(delay)).await;
            attempt = super::checked_output(cmd, seconds, false).await;
        }
        attempt.map(|_| ())
    })
    .await
    .map_err(|e| crate::language::Msg("server.apps.pull_timeout").because(e))?
}

#[derive(Default)]
pub struct Auth(Option<tempfile::TempDir>);

impl Auth {
    pub fn from_config(root: &Path, cfg: &Config) -> Result<Self> {
        Self::new(root, &cfg.project, &cfg.connections.registries)
    }
    fn new(root: &Path, project: &str, links: &BTreeMap<String, String>) -> Result<Self> {
        if links.is_empty() {
            return Ok(Self(None));
        }
        let mut auths = BTreeMap::new();
        for (host, id) in links {
            check_host(host)?;
            let c = resolve(root, id, project, "registry", host)?;
            let key = if host == "docker.io" {
                "https://index.docker.io/v1/"
            } else {
                host
            };
            auths.insert(
                key.to_owned(),
                json!({"auth":STANDARD.encode(format!("{}:{}",c.login,c.secret))}),
            );
        }
        Self::with_credentials(auths)
    }
    fn with_credentials(auths: BTreeMap<String, Value>) -> Result<Self> {
        let tmp = tempfile::Builder::new().prefix("arivo-docker-").tempdir()?;
        write_atomic(
            &tmp.path().join("config.json"),
            serde_json::to_vec(&json!({"auths":auths}))?,
            0o600,
        )?;
        Ok(Self(Some(tmp)))
    }
    pub fn apply<'a>(&self, cmd: &'a mut Command) -> &'a mut Command {
        if let Some(dir) = &self.0 {
            cmd.env("DOCKER_CONFIG", dir.path());
        }
        cmd
    }
    pub async fn run(&self, args: &[&str], secs: u64) -> Result<String> {
        Ok(String::from_utf8(
            super::output(
                self.apply(&mut crate::containers::docker()).args(args),
                secs,
                4 * 1024 * 1024,
            )
            .await?,
        )?
        .trim()
        .to_owned())
    }
    pub async fn pull(&self, image: &str, seconds: u64) -> Result<()> {
        let mut cmd = crate::containers::docker();
        self.apply(&mut cmd)
            .args(["image", "pull", "--quiet", "--", image]);
        pull_command(&mut cmd, seconds).await
    }
    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }
}

pub(super) async fn verify_candidate(c: &super::Credential, images: &[String]) -> Result<()> {
    ensure!(
        !images.is_empty(),
        crate::language::Msg("server.apps.no_images")
    );
    let key = if c.target == "docker.io" {
        "https://index.docker.io/v1/"
    } else {
        &c.target
    };
    let auth = Auth::with_credentials(BTreeMap::from([(
        key.to_owned(),
        json!({"auth":STANDARD.encode(format!("{}:{}",c.login,c.secret))}),
    )]))?;
    for image in images {
        ensure!(
            crate::deploy::image(image) && host(image) == c.target,
            crate::language::Msg("server.apps.other_registry")
        );
        manifest(&auth, image).await?;
    }
    Ok(())
}

pub async fn inspect(root: &Path, data: &Value) -> Result<Value> {
    let image = text(data, "image")?;
    ensure!(
        crate::deploy::image(image),
        crate::language::Msg("server.apps.image_tag")
    );
    let host = host(image);
    check_host(host)?;
    let id = field(data, "id");
    let mut links = BTreeMap::new();
    if !id.is_empty() {
        links.insert(host.to_owned(), id.to_owned());
    }
    let access = Auth::new(root, field(data, "project"), &links)?;
    manifest(&access, image).await
}

pub async fn verify_private(auth: &Auth, cfg: &Config, image: &str, service: &str) -> Result<()> {
    if cfg.connections.registries.contains_key(host(image)) {
        manifest(auth, image)
            .await
            .map_err(|e| anyhow::anyhow!("{service} · {image} · {e}"))?;
    }
    Ok(())
}

async fn manifest(access: &Auth, image: &str) -> Result<Value> {
    let host = host(image);
    let mut cmd = program("/usr/bin/docker");
    access
        .apply(&mut cmd)
        .args(["manifest", "inspect", "--verbose", "--", image]);
    let bytes = crate::connections::checked_output(&mut cmd, 25, false).await?;
    let manifest: Value = serde_json::from_slice(&bytes)
        .map_err(|e| crate::language::Msg("server.apps.image_manifest").because(e))?;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let (digest, verified) = select(&manifest, arch)?;
    Ok(
        json!({"image":image,"host":host,"digest":digest,"architecture":arch,"platform_verified":verified}),
    )
}

fn select<'a>(manifest: &'a Value, arch: &str) -> Result<(&'a str, bool)> {
    let list = manifest
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(manifest));
    let mut unverified = None;
    for m in list {
        let d = &m["Descriptor"];
        let digest = field(d, "digest");
        if !crate::versions::image_id(digest) {
            continue;
        }
        let platform = &d["platform"];
        if platform.is_null() {
            unverified = Some(digest)
        } else if platform["architecture"] == arch && platform["os"] == "linux" {
            return Ok((digest, true));
        }
    }
    if let Some(digest) = unverified {
        return Ok((digest, false));
    }
    bail!(crate::language::Text {
        key: "server.checks.no_image",
        args: serde_json::json!({"arch": arch.to_string()})
    })
}

// A Dockerfile may calculate a FROM via ARG or reuse a previous stage. Only
// report literal external names, without executing any instructions.
pub fn bases(bytes: &[u8]) -> Vec<String> {
    let source = String::from_utf8_lossy(bytes);
    let mut stages = std::collections::BTreeSet::new();
    let mut names = vec![];
    for line in source.lines() {
        let mut fields = line.split_whitespace();
        if !fields
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("FROM"))
        {
            continue;
        }
        let Some(image) = fields.find(|s| !s.starts_with("--")) else {
            continue;
        };
        if !image.eq_ignore_ascii_case("scratch")
            && !stages.contains(&image.to_lowercase())
            && crate::deploy::image(image)
            && !names.iter().any(|n| n == image)
        {
            names.push(image.to_owned());
        }
        if fields.next().is_some_and(|s| s.eq_ignore_ascii_case("AS"))
            && let Some(alias) = fields.next()
        {
            stages.insert(alias.to_lowercase());
        }
        if names.len() == 32 {
            break;
        }
    }
    names
}

// Tags are a second observation, independent of the digest of the installed
// tag. Only compare stable SemVer tags using the same leading 'v' convention.
fn alternatives<'a>(tag: &str, values: impl Iterator<Item = &'a str>) -> Value {
    let parse = |s: &str| {
        semver::Version::parse(s.strip_prefix('v').unwrap_or(s))
            .ok()
            .filter(|v| v.pre.is_empty() && v.build.is_empty())
    };
    let Some(current) = parse(tag) else {
        return json!({});
    };
    let (mut minor, mut major) = (None, None);
    for value in values {
        if tag.starts_with('v') != value.starts_with('v') {
            continue;
        }
        let Some(v) = parse(value).filter(|v| v > &current) else {
            continue;
        };
        let slot = if v.major == current.major {
            &mut minor
        } else {
            &mut major
        };
        if slot.as_ref().is_none_or(|(old, _)| old < &v) {
            *slot = Some((v, value));
        }
    }
    json!({"tag":minor.map(|x|x.1),"major":major.map(|x|x.1)})
}

pub(super) async fn releases(root: &Path, data: &Value) -> Result<Value> {
    let image = text(data, "image")?;
    ensure!(
        crate::deploy::image(image) && !image.contains('@'),
        crate::language::Msg("server.apps.tag_required")
    );
    let Some((_, tag)) = image.rsplit_once(':') else {
        return Ok(json!({}));
    };
    if semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).is_err() {
        return Ok(json!({}));
    }
    let (tags, _) = read_tags(
        root,
        image,
        field(data, "project"),
        field(data, "id"),
        false,
    )
    .await?;
    Ok(alternatives(tag, tags.iter().map(String::as_str)))
}

// Trust a Docker registry CA only on requests to this exact registry. The
// public certificate may be readable by others but must be managed by root.
fn registry_ca(dir: &Path, server: &str) -> Result<Option<reqwest::Certificate>> {
    use std::{
        fs,
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let invalid = crate::language::Msg("server.apps.registry_certificate");
    check_host(server)?;
    let mut path = dir.to_path_buf();
    for name in ["docker", "certs.d", server] {
        path.push(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            info => {
                let info = info.map_err(|_| invalid)?;
                ensure!(
                    info.is_dir() && info.uid() == 0 && info.mode() & 0o022 == 0,
                    invalid
                );
            }
        }
    }
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join("ca.crt"))
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result.map_err(|_| invalid)?,
    };
    let info = file.metadata().map_err(|_| invalid)?;
    ensure!(
        info.is_file() && info.uid() == 0 && info.mode() & 0o022 == 0,
        invalid
    );
    let mut pem = Vec::new();
    file.take(65537)
        .read_to_end(&mut pem)
        .map_err(|_| invalid)?;
    ensure!(pem.len() <= 65536, invalid);
    Ok(Some(
        reqwest::Certificate::from_pem(&pem).map_err(|_| invalid)?,
    ))
}

pub(crate) async fn release_tags(
    root: &Path,
    image: &str,
    project: &str,
    id: &str,
) -> Result<(BTreeSet<String>, bool)> {
    read_tags(root, image, project, id, true).await
}

async fn read_tags(
    root: &Path,
    image: &str,
    project: &str,
    id: &str,
    paged: bool,
) -> Result<(BTreeSet<String>, bool)> {
    ensure!(
        crate::deploy::image(image) && !image.contains('@'),
        crate::language::Msg("server.apps.tag_required")
    );
    let repo = crate::template_update::repository(image);
    ensure!(
        repo != image,
        crate::language::Msg("server.apps.tag_required")
    );
    let server = host(image);
    check_host(server)?;
    let path = repo
        .split_once('/')
        .filter(|(h, _)| h.contains(['.', ':']) || *h == "localhost")
        .map(|(_, p)| p)
        .unwrap_or(repo);
    ensure!(
        path.split('/').all(|segment| !segment.is_empty()
            && segment != "."
            && segment
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))),
        crate::language::Msg("server.apps.image_name")
    );
    let hub = server == "docker.io";
    let limit = if hub || !paged { 100 } else { 1000 };
    let endpoint = if hub {
        let (ns, name) = path.split_once('/').unwrap_or(("library", path));
        ensure!(
            !name.contains('/'),
            crate::language::Msg("server.apps.docker_hub")
        );
        format!("https://hub.docker.com/v2/namespaces/{ns}/repositories/{name}/tags?page_size=100")
    } else {
        format!("https://{server}/v2/{path}/tags/list?n={limit}")
    };
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none());
    if !hub && let Some(ca) = registry_ca(Path::new("/etc"), server)? {
        builder = builder.add_root_certificate(ca);
    }
    let client = builder.build()?;
    let auth = if !id.is_empty() {
        ensure!(!hub, crate::language::Msg("server.apps.token_scope"));
        Some(resolve(root, id, project, "registry", server)?)
    } else {
        None
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut tags = TagList::default();
    let mut budget = 2 * 1024 * 1024;
    // Public GHCR repositories use an anonymous token. Never trust a realm,
    // redirect target or pagination URL supplied by a remote server.
    let token = if server == "ghcr.io" && auth.is_none() {
        let url = format!("https://ghcr.io/token?service=ghcr.io&scope=repository:{path}:pull");
        let (raw, _) = read_page(client.get(url), &mut 16384).await?;
        Some(text(&raw, "token")?.to_owned())
    } else {
        None
    };
    for page in 1..=if paged { 8 } else { 1 } {
        let mut request = client.get(&endpoint);
        if page > 1 {
            request = if hub {
                request.query(&[("page", page)])
            } else {
                request.query(&[("last", &tags.last)])
            };
        }
        if let Some(c) = &auth {
            request = request.basic_auth(&c.login, Some(&c.secret));
        } else if let Some(token) = &token {
            request = request.bearer_auth(token);
        }
        let response = tokio::time::timeout_at(deadline, read_page(request, &mut budget)).await;
        if page > 1 && !matches!(&response, Ok(Ok(_))) {
            return Ok((tags.names, true));
        }
        let (raw, link) = response.map_err(|_| crate::language::Msg("server.apps.tag_reply"))??;
        if !hub && raw.get("name").is_some() && raw["name"] != path {
            return Ok((tags.names, true));
        }
        if !tags.add_page(&raw, hub, limit, link)? {
            return Ok((tags.names, tags.incomplete));
        }
    }
    Ok((tags.names, true))
}

#[derive(Default)]
struct TagList {
    names: BTreeSet<String>,
    last: String,
    incomplete: bool,
}

impl TagList {
    fn add_page(&mut self, raw: &Value, hub: bool, limit: usize, link: bool) -> Result<bool> {
        let rows = raw[if hub { "results" } else { "tags" }]
            .as_array()
            .ok_or(crate::language::Msg("server.apps.tags"))?;
        let mut cursor = None;
        for value in rows.iter().take(limit) {
            cursor = if hub {
                value["name"].as_str()
            } else {
                value.as_str()
            };
            if let Some(tag) = cursor.filter(|tag| crate::template_tags::validate_tag(tag).is_ok())
            {
                self.names.insert(tag.to_owned());
            } else {
                self.incomplete = true;
            }
        }
        if rows.len() > limit {
            self.incomplete = true;
            return Ok(false);
        }
        let more = if hub {
            !raw["next"].is_null()
        } else {
            link || rows.len() == limit
        };
        if !more {
            if hub
                && raw["count"]
                    .as_u64()
                    .is_some_and(|count| count > self.names.len() as u64)
            {
                self.incomplete = true;
            }
            return Ok(false);
        }
        let Some(next) =
            cursor.filter(|s| crate::template_tags::validate_tag(s).is_ok() && *s != self.last)
        else {
            self.incomplete = true;
            return Ok(false);
        };
        self.last = next.to_owned();
        Ok(true)
    }
}

async fn read_page(request: reqwest::RequestBuilder, budget: &mut usize) -> Result<(Value, bool)> {
    let mut reply = request
        .send()
        .await
        .map_err(|_| crate::language::Msg("server.apps.tag_reply"))?;
    ensure!(
        reply.status().is_success(),
        crate::language::Msg("server.apps.tag_list")
    );
    let link = reply.headers().contains_key(reqwest::header::LINK);
    let mut payload = Vec::new();
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(|_| crate::language::Msg("server.apps.tag_reply"))?
    {
        ensure!(
            chunk.len() <= *budget,
            crate::language::Msg("server.apps.tag_size")
        );
        *budget -= chunk.len();
        payload.extend_from_slice(&chunk);
    }
    Ok((
        serde_json::from_slice(&payload).map_err(|_| crate::language::Msg("server.apps.tags"))?,
        link,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tag_pages_are_bounded_and_never_supply_a_remote_url() -> Result<()> {
        let mut hub = TagList::default();
        let reply = json!({"results":[{"name":"1.0.1"},{"name":"1.0.2"}],"next":"https://other.invalid/private"});
        assert!(hub.add_page(&reply, true, 2, false)?);
        assert_eq!(hub.last, "1.0.2");
        assert!(!hub.add_page(&reply, true, 2, false)?);
        assert!(hub.incomplete);
        let mut truncated = TagList::default();
        assert!(!truncated.add_page(
            &json!({"results":[{"name":"1.0.1"}],"count":3,"next":null}),
            true,
            2,
            false
        )?);
        assert!(truncated.incomplete);
        let mut registry = TagList::default();
        assert!(registry.add_page(&json!({"tags":["1.0.3"]}), false, 3, true)?);
        assert_eq!(registry.last, "1.0.3");
        assert!(!registry.add_page(&json!({"tags":["1.1.0","latest"]}), false, 3, false)?);
        assert_eq!(registry.names.len(), 3);
        assert!(!registry.incomplete);
        assert!(!registry.add_page(
            &json!({"tags":["1.2.0","other/repo:tag","1.3.0"]}),
            false,
            2,
            true
        )?);
        assert!(registry.incomplete);
        assert!(registry.names.contains("1.2.0"));
        assert!(!registry.names.contains("1.3.0") && !registry.names.contains("other/repo:tag"));
        assert!(
            registry
                .add_page(&json!({"tags":"1.2.0"}), false, 3, false)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn registry_ca_never_follows_a_symlink_or_trusts_a_writable_directory() -> Result<()> {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt, symlink},
        };
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let name = "registry.test:5443";
        assert!(registry_ca(root, name)?.is_none());
        assert!(registry_ca(root, ".").is_err());
        assert!(registry_ca(root, "../registry.test").is_err());
        let certs = root.join("docker/certs.d");
        fs::create_dir_all(&certs)?;
        symlink(root, certs.join(name))?;
        assert!(registry_ca(root, name).is_err());
        let path = certs.join("registry.test:5000");
        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o777))?;
        assert!(registry_ca(root, "registry.test:5000").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn temporary_registry_errors_repeat_only_the_same_pull_without_leaking_output()
    -> Result<()> {
        use std::fs;
        let dir = tempfile::tempdir()?;
        let mut cli = program("/bin/sh");
        cli.current_dir(dir.path()).args([
            "-c",
            r#"
          printf '%s\n' "$1" >> calls
          if test ! -f fetched; then
              echo 'Get "https://private.invalid/image?secret=hidden": i/o timeout' >&2
              touch fetched
              exit 1
          fi
          echo ok
        "#,
            "pull",
            "example/app@sha256:fixture",
        ]);
        pull_command(&mut cli, 10).await?;
        assert_eq!(
            fs::read_to_string(dir.path().join("calls"))?,
            "example/app@sha256:fixture\nexample/app@sha256:fixture\n"
        );
        let cases = [
            "429 Too Many Requests",
            "unauthorized",
            "x509: expired certificate",
            "manifest unknown",
            "pull access denied",
            "no matching manifest",
            "digest mismatch",
            "no such host",
            "unknown failure",
        ];
        for permanent in cases {
            let mut denied = program("/bin/sh");
            denied.current_dir(dir.path()).args([
                "-c",
                r#"echo x >> permanent; echo "$1 private.invalid?secret=hidden" >&2; exit 1"#,
                "pull",
                permanent,
            ]);
            let error = pull_command(&mut denied, 5).await.unwrap_err();
            assert!(!error.is::<Temporary>());
            assert!(!format!("{error:#}").contains("hidden"));
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("permanent"))?
                .lines()
                .count(),
            cases.len()
        );
        for cause in [
            "TLS handshake timeout",
            "503 Service Unavailable",
            "read: connection reset by peer",
            "unexpected EOF",
        ] {
            assert!(failure(cause.as_bytes()).is::<Temporary>());
        }
        let transient = failure(b"Get https://private.invalid/image?secret=hidden: i/o timeout");
        for (tag, text) in [
            ("en", "Temporary registry"),
            ("de", "Vorübergehender"),
            ("ru", "Временная ошибка"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let body = crate::problem::executor_reply(&transient);
                    assert!(body["error"].as_str().unwrap().contains(text));
                    assert_eq!(
                        body["presentation"]["key"],
                        "server.apps.registry_temporary"
                    );
                    assert!(!body.to_string().contains("hidden"));
                    assert!(
                        !crate::problem::from_executor(&body)
                            .unwrap()
                            .is::<Temporary>()
                    );
                })
                .await;
        }
        assert!(!format!("{transient:#}").contains("hidden"));
        assert!(!failure(b"unauthorized: context deadline exceeded").is::<Temporary>());
        let mut unavailable = program("/bin/sh");
        unavailable.current_dir(dir.path()).args([
            "-c",
            "echo retry >> bounded; echo 'i/o timeout' >&2; exit 1",
        ]);
        let error = pull_command(&mut unavailable, 1).await.unwrap_err();
        assert!(error.to_string().contains("download timed out"));
        assert_eq!(fs::read_to_string(dir.path().join("bounded"))?, "retry\n");
        let exhausted = pull_command(&mut unavailable, 10).await.unwrap_err();
        assert!(exhausted.is::<Temporary>());
        assert_eq!(
            fs::read_to_string(dir.path().join("bounded"))?
                .lines()
                .count(),
            4
        );
        Ok(())
    }
    #[test]
    fn stable_tags_are_independent_from_major_versions_and_digest_changes() {
        let set = alternatives(
            "1.2.3",
            [
                "latest",
                "v4.0.0",
                "1.2.4-alpine",
                "1.2.4",
                "2.1.0",
                "2.2.0-rc.1",
            ]
            .into_iter(),
        );
        assert_eq!(set, json!({"tag":"1.2.4","major":"2.1.0"}));
        assert_eq!(alternatives("latest", ["9.9.9"].into_iter()), json!({}));
    }
    #[tokio::test]
    async fn no_request_for_opaque_or_untrusted_image_names() {
        let root = Path::new("/nonexistent");
        assert_eq!(
            releases(root, &json!({"image":"team/app:nightly"}))
                .await
                .unwrap(),
            json!({})
        );
        assert!(
            releases(root, &json!({"image":"localhost/../test:1.0.0"}))
                .await
                .is_err()
        );
    }
}
