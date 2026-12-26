//! Only recipes compiled into this executor can request extra container rights.
//! A repository's x-arivo extension is ignored, even when it copies a known id.
use crate::{
    deploy::{Config, ContainerPort, Deployment, Method, Protocol},
    runtime::{control_dir, state_dir},
    util::{digest, hostname, text, write_atomic},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

macro_rules! recipes {
    ($($id:literal),+ $(,)?) => {
        &[$(($id, include_bytes!(concat!("../templates/", $id, "/compose.yaml")))),+]
    };
}
const RECIPES: &[(&str, &[u8])] = recipes![
    "uptime-kuma",
    "n8n",
    "wordpress",
    "wg-easy",
    "amneziawg",
    "outline",
    "telemt",
    "3x-ui",
    "gost",
    "umami",
    "plainstats",
    "gitea",
    "it-tools",
    "open-webui",
    "vaultwarden",
    "filebrowser",
    "nextcloud",
    "immich",
    "postgres",
    "mariadb",
    "redis",
    "adminer",
];
pub const PLAINSTATS_REPO: &str = "https://github.com/enotcode/plainstats.git";
pub const PLAINSTATS_COMMIT: &str = "8fb6f905bd95788036a6eb4bca408eeef42ec6c5";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    name: String,
    category: String,
    about: String,
    docs: String,
    pub version: String,
    cpu: u16,
    memory: u32,
    disk: u32,
    port: u16,
    #[serde(default)]
    notice: String,
    #[serde(default)]
    pub domain: bool,
    #[serde(default)]
    amd64: bool,
    #[serde(default)]
    ports: Vec<ContainerPort>,
    #[serde(default)]
    secrets: Vec<String>,
    #[serde(default)]
    fields: BTreeMap<String, String>,
}

pub fn source(id: &str) -> Result<&'static [u8]> {
    RECIPES
        .iter()
        .find(|r| r.0 == id)
        .map(|r| r.1)
        .context("Нет такого шаблона на выбранном сервере. Проверьте версию Arivo")
}

pub fn get(id: &str) -> Result<Recipe> {
    #[derive(Deserialize)]
    struct Definition {
        #[serde(rename = "x-arivo")]
        recipe: Recipe,
    }
    Ok(serde_yaml_ng::from_slice::<Definition>(source(id)?)?.recipe)
}

pub fn list() -> Result<Value> {
    let mut list = Vec::new();
    for (id, bytes) in RECIPES {
        let recipe = get(id)?;
        let mut row = json!(recipe);
        row["id"] = json!(id);
        row["hash"] = json!(digest(bytes));
        if *id == "plainstats" {
            row["repo"] = json!(PLAINSTATS_REPO);
            row["branch"] = json!(format!("v{}", recipe.version));
        }
        list.push(row);
    }
    Ok(Value::Array(list))
}

pub fn validate(cfg: &Config) -> Result<()> {
    let id = cfg.template.as_str();
    let entry = get(id)?;
    ensure!(
        cfg.method == Method::Compose
            && cfg.service == "app"
            && cfg.source == format!("templates/{id}/compose.yaml")
            && cfg.start.is_empty()
            && cfg.build.is_empty()
            && cfg.directory.is_empty()
            && cfg.port == entry.port
            && cfg.paths.is_empty()
            && !cfg.automatic
            && if id == "plainstats" {
                cfg.repo == PLAINSTATS_REPO && cfg.branch == format!("v{}", entry.version)
            } else {
                cfg.repo.is_empty() && cfg.branch.is_empty()
            },
        "Проверьте источник, сервис и порт встроенного шаблона"
    );
    ensure!(
        !entry.domain || (!cfg.domains.is_empty() && cfg.publish == 0),
        "Для этого приложения нужен HTTPS-домен без публичного HTTP-порта"
    );
    ensure!(
        id != "adminer" || (cfg.domains.is_empty() && cfg.publish == 0 && cfg.host_port() > 0),
        "Adminer доступен только на локальном порту сервера"
    );
    ensure!(
        !matches!(id, "wg-easy" | "amneziawg" | "3x-ui") || cfg.publish == 0,
        "Для панели управления используйте localhost или HTTPS-домен"
    );
    if id == "3x-ui" {
        ensure!(
            cfg.ports
                .iter()
                .all(|p| p.protocol != Protocol::Tcp || p.target != cfg.port),
            "Порт панели 3x-ui нельзя публиковать как клиентский"
        );
        return Ok(());
    }
    ensure!(
        cfg.ports.len() == entry.ports.len(),
        "Проверьте количество портов шаблона"
    );
    for (i, (binding, default)) in cfg.ports.iter().zip(&entry.ports).enumerate() {
        let target = match (id, i) {
            ("wg-easy" | "amneziawg", _) | ("outline", 0 | 1) => binding.host,
            _ => default.target,
        };
        ensure!(
            binding.protocol == default.protocol && binding.target == target,
            "Протокол и внутренний порт не совпадают с шаблоном"
        );
        if matches!(id, "postgres" | "mariadb" | "redis") || (id == "outline" && i == 2) {
            ensure!(
                !binding.public,
                "Этот порт должен оставаться доступным только на сервере"
            );
        }
    }
    if id == "outline" {
        let ports = &cfg.ports;
        ensure!(
            ports[0].host == ports[1].host
                && ports[0].public == ports[1].public
                && ports[0].host != 9091,
            "Укажите один клиентский порт TCP и UDP, отличный от 9091"
        );
    }
    Ok(())
}

fn endpoint(host: &str) -> Result<()> {
    if host.parse::<std::net::Ipv4Addr>().is_err() {
        hostname(host)?;
    }
    Ok(())
}

/// Check the merged variables, after saved credentials have been restored on edit.
pub fn check_inputs(cfg: &Config, bytes: &[u8]) -> Result<()> {
    validate(cfg)?;
    let id = cfg.template.as_str();
    ensure!(source(id)? == bytes, "Содержимое шаблона изменилось");
    let meta = get(id)?;
    for key in meta.secrets.iter().chain(meta.fields.keys()) {
        let value = cfg
            .env
            .get(key)
            .filter(|v| !v.is_empty())
            .with_context(|| format!("Заполните параметр шаблона {key}"))?;
        let hex = |n| value.len() == n && value.bytes().all(|b| b.is_ascii_hexdigit());
        match key.as_str() {
            "PUBLIC_HOST" => endpoint(value)?,
            "TG_SECRET" => ensure!(
                hex(32),
                "TG_SECRET должен содержать 32 шестнадцатеричных знака"
            ),
            "TWO_FACTOR_ENCRYPTION_KEY" => {
                ensure!(hex(64), "Нужен ключ из 64 шестнадцатеричных знаков")
            }
            "SIGNUPS_ALLOWED" => ensure!(
                matches!(value.as_str(), "true" | "false"),
                "Выберите режим регистрации"
            ),
            "PROXY_TYPE" => ensure!(
                matches!(value.as_str(), "socks5" | "http"),
                "Выберите SOCKS5 или HTTP"
            ),
            "TZ" => ensure!(
                value.len() <= 64
                    && !value.starts_with('/')
                    && !value.contains("..")
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b)),
                "Проверьте часовой пояс"
            ),
            _ => ensure!(
                (16..=128).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
                "Для {key} нужно от 16 до 128 латинских букв, цифр, дефисов или подчёркиваний"
            ),
        }
    }
    for key in cfg.env.keys() {
        ensure!(
            meta.fields.contains_key(key) || meta.secrets.contains(key),
            "Переменная {key} не предусмотрена шаблоном"
        );
    }
    Ok(())
}

pub fn derived(cfg: &Config) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if let Some(domain) = cfg.domains.first() {
        env.insert("ARIVO_DOMAIN".into(), domain.clone());
    }
    if let Some(port) = cfg.ports.first() {
        env.insert("ARIVO_CLIENT_PORT".into(), port.host.to_string());
    }
    env.insert(
        "ARIVO_LOCAL_HTTP".into(),
        cfg.domains.is_empty().to_string(),
    );
    env
}

pub fn configure(model: &mut Value, cfg: &Config) {
    let app = &mut model["services"]["app"];
    match cfg.template.as_str() {
        "wg-easy" | "amneziawg" => {
            app["cap_add"] = json!(["NET_ADMIN"]);
            app["sysctls"] =
                json!({"net.ipv4.ip_forward":"1","net.ipv4.conf.all.src_valid_mark":"1"});
            if cfg.template == "amneziawg" {
                app["devices"] = json!(["/dev/net/tun:/dev/net/tun"]);
            }
        }
        "telemt" => {
            app["configs"] = json!([{"source":"telemt","target":"/etc/telemt.toml"}]);
            model["configs"]["telemt"]["content"] =
                json!(include_str!("../templates/telemt/telemt.toml"));
        }
        "gost" => {
            app["configs"] = json!([{"source":"gost","target":"/etc/gost.json"}]);
            let service = json!({"name":"proxy","addr":":1080","listener":{"type":"tcp"},
                "handler":{"type":"${PROXY_TYPE}","auth":{"username":"arivo","password":"${PROXY_PASSWORD}"}}});
            model["configs"]["gost"]["content"] = json!(json!({"services":[service]}).to_string());
        }
        "outline" => {
            app["configs"] = json!([{"source":"cert","target":"/run/outline.crt"},{"source":"key","target":"/run/outline.key"}]);
            model["configs"] =
                json!({"cert":{"file":"./outline.crt"},"key":{"file":"./outline.key"}});
        }
        _ => {}
    }
}

pub fn check_host(cfg: &Config) -> Result<()> {
    ensure!(
        !get(&cfg.template)?.amd64 || cfg!(target_arch = "x86_64"),
        "Для выбранной версии шаблона опубликован только образ AMD64"
    );
    if cfg.template == "amneziawg" {
        ensure!(
            Path::new("/dev/net/tun").exists(),
            "На сервере нет устройства /dev/net/tun для AmneziaWG"
        );
    }
    Ok(())
}

/// Keep the API certificate stable across releases. The key stays with the
/// executor, outside the project worktree and all panel/agent responses.
pub fn outline_identity(root: &Path, item: &mut Deployment) -> Result<()> {
    let state = state_dir(root, &item.config.id()).join("outline-identity.json");
    let identity: Value = if state.try_exists()? {
        serde_json::from_slice(&crate::runtime::read_limited(&state, 32768)?)?
    } else {
        let identity = rcgen::generate_simple_self_signed(vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
        ])?;
        let v = json!({"key":identity.signing_key.serialize_pem(),"cert":identity.cert.pem(),
            "fingerprint":digest(identity.cert.der()).to_uppercase()});
        write_atomic(&state, serde_json::to_vec(&v)?, 0o600)?;
        v
    };
    let dir = control_dir(root, item);
    write_atomic(&dir.join("outline.crt"), text(&identity, "cert")?, 0o600)?;
    write_atomic(&dir.join("outline.key"), text(&identity, "key")?, 0o600)?;
    item.runtime.outline_fingerprint = text(&identity, "fingerprint")?.into();
    Ok(())
}

/// Only encode the owner's new input. Never load a saved secret from a project.
pub fn telegram_link(input: &Value) -> Result<Value> {
    let host = text(input, "host")?;
    endpoint(host)?;
    let port: u16 = serde_json::from_value(input["port"].clone())?;
    let secret = text(input, "secret")?;
    ensure!(
        port >= 1024 && secret.len() == 32 && secret.bytes().all(|b| b.is_ascii_hexdigit()),
        "Проверьте порт и секрет Telegram"
    );
    let link = format!("tg://proxy?server={host}&port={port}&secret=dd{secret}");
    let svg = qrcode::QrCode::new(link.as_bytes())?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(216, 216)
        .build();
    Ok(json!({"link":link,"qr":STANDARD.encode(svg)}))
}

#[cfg(test)]
#[path = "../tests/cases/templates.rs"]
mod tests;
