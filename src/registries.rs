//! Per-invocation Docker configuration. No login, daemon-wide config edit or
//! build argument is needed for either a private pull or a private FROM.
use super::{
    BTreeMap, Config, Path, Result, Value, ensure, field, json, program, resolve, text,
    write_atomic,
};
use anyhow::{Context, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use tokio::process::Command;

pub fn check_host(host: &str) -> Result<()> {
    ensure!(
        !host.is_empty()
            && host.len() <= 255
            && host == host.to_lowercase()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
            && !host.contains("..")
            && (host.contains('.') || host.contains(':') || host == "localhost"),
        "Укажите адрес реестра без схемы и пути"
    );
    let parsed = url::Url::parse(&format!("https://{host}/")).context("Неверное имя реестра")?;
    ensure!(
        parsed.host().is_some() && !host.ends_with(':'),
        "Проверьте адрес и порт реестра"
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
                key,
                json!({"auth":STANDARD.encode(format!("{}:{}",c.login,c.secret))}),
            );
        }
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
                self.apply(&mut program("/usr/bin/docker")).args(args),
                secs,
                4 * 1024 * 1024,
            )
            .await?,
        )?
        .trim()
        .to_owned())
    }
    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }
}

pub async fn inspect(root: &Path, data: &Value) -> Result<Value> {
    let image = text(data, "image")?;
    ensure!(crate::deploy::image(image), "Проверьте имя и тег образа");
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
    let manifest: Value =
        serde_json::from_slice(&bytes).context("Не удалось прочитать манифест образа")?;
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
    bail!("Нет образа для Linux/{arch}. Проверьте тег и архитектуру сервера")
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
