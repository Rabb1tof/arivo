//! Only whitelisted IDs and system privileges compiled into the executor are
//! supported. Signed updates may only change a privileged image within its repository.
//! A repository's x-arivo extension is ignored, even when it copies a known id.
use crate::{
    deploy::{Config, ContainerPort, Deployment, Method, Protocol},
    runtime::{control_dir, state_dir},
    util::{digest, hostname, text, write_atomic},
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

macro_rules! recipes {
    ($($id:literal => $category:literal),+ $(,)?) => {
        &[$(($id, include_bytes!(concat!("../templates/", $id, "/compose.yaml")), $category)),+]
    };
}
const RECIPES: &[(&str, &[u8], &str)] = recipes![
    "uptime-kuma" => "recipe.group_monitoring",
    "n8n" => "recipe.group_development",
    "wordpress" => "recipe.group_web",
    "wg-easy" => "recipe.group_vpn",
    "amneziawg" => "recipe.group_vpn",
    "outline" => "recipe.group_vpn",
    "headscale" => "recipe.group_vpn",
    "adguard-home" => "recipe.group_network",
    "telemt" => "recipe.group_vpn",
    "3x-ui" => "recipe.group_vpn",
    "gost" => "recipe.group_vpn",
    "umami" => "recipe.group_monitoring",
    "plainstats" => "recipe.group_monitoring",
    "gitea" => "recipe.group_development",
    "it-tools" => "recipe.group_development",
    "open-webui" => "recipe.group_development",
    "vaultwarden" => "recipe.group_web",
    "filebrowser" => "recipe.group_web",
    "nextcloud" => "recipe.group_web",
    "immich" => "recipe.group_web",
    "postgres" => "recipe.group_databases",
    "mariadb" => "recipe.group_databases",
    "redis" => "recipe.group_databases",
    "adminer" => "recipe.group_databases",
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
    pub(crate) disk: u32,
    pub(crate) port: u16,
    #[serde(default)]
    notice: String,
    #[serde(default)]
    pub domain: bool,
    #[serde(default)]
    amd64: bool,
    #[serde(default)]
    pub(crate) ports: Vec<ContainerPort>,
    #[serde(default)]
    pub(crate) secrets: Vec<String>,
    #[serde(default)]
    pub(crate) fields: BTreeMap<String, String>,
}

/// Reuse the catalog metadata format without creating a signed entry or
/// granting privileges. Exact deployment limits remain in the draft.
pub(crate) const PERSONAL_METADATA: [(&str, crate::language::Msg); 3] = [
    ("category", crate::language::Msg("server.personal.category")),
    ("about", crate::language::Msg("server.personal.about")),
    ("notice", crate::language::Msg("server.personal.notice")),
];

pub(crate) fn personal(name: &str, cfg: &Config, secrets: Vec<String>, domain: bool) -> Recipe {
    Recipe {
        name: name.into(),
        category: PERSONAL_METADATA[0].1.english(),
        about: PERSONAL_METADATA[1].1.english(),
        docs: "https://github.com/Rabb1tof/arivo".into(),
        version: "1".into(),
        cpu: cfg.cpu.ceil() as u16,
        memory: cfg.memory,
        disk: 0,
        port: cfg.port,
        notice: PERSONAL_METADATA[2].1.english(),
        domain,
        amd64: false,
        ports: vec![],
        secrets,
        fields: BTreeMap::new(),
    }
}

pub fn source(id: &str) -> Result<&'static [u8]> {
    RECIPES
        .iter()
        .find(|r| r.0 == id)
        .map(|r| r.1)
        .ok_or_else(|| crate::language::Msg("server.apps.missing_template").into())
}

pub fn get(id: &str) -> Result<Recipe> {
    metadata(source(id)?)
}

pub fn metadata(bytes: &[u8]) -> Result<Recipe> {
    #[derive(Deserialize)]
    struct Definition {
        #[serde(rename = "x-arivo")]
        recipe: Recipe,
    }
    Ok(serde_saphyr::from_slice::<Definition>(bytes)?.recipe)
}

/// Validate data, not just provenance. The two kernel-assisted recipes may
/// change only their pinned app image, without changing its repository.
pub fn validate_document(id: &str, bytes: &[u8]) -> Result<()> {
    let meta = metadata(bytes)?;
    let docs = url::Url::parse(&meta.docs)?;
    ensure!(
        docs.scheme() == "https"
            && docs.username().is_empty()
            && docs.password().is_none()
            && !meta.version.is_empty()
            && meta.version.len() <= 90
            && !meta.version.chars().any(|c| c.is_control())
            && meta.secrets.len() + meta.fields.len() <= 100
            && meta.ports.len() <= 16
            && meta
                .secrets
                .iter()
                .chain(meta.fields.keys())
                .all(|k| !k.is_empty()
                    && k.len() < 80
                    && !k.starts_with("ARIVO_")
                    && k.bytes()
                        .all(|v| v.is_ascii_uppercase() || v.is_ascii_digit() || v == b'_')),
        crate::language::Msg("server.apps.template_details")
    );
    ensure!(
        !meta.amd64 || cfg!(target_arch = "x86_64"),
        crate::language::Msg("server.apps.amd64")
    );
    let recipe: Value = serde_saphyr::from_slice(bytes)?;
    crate::template_tags::check_group(id, &recipe)?;
    if matches!(
        id,
        "plainstats"
            | "wg-easy"
            | "amneziawg"
            | "outline"
            | "gost"
            | "telemt"
            | "3x-ui"
            | "headscale"
            | "adguard-home"
    ) {
        let mut original: Value = serde_saphyr::from_slice(source(id)?)?;
        if id == "plainstats" {
            ensure!(
                bytes == source(id)?,
                crate::language::Msg("server.apps.plainstats")
            );
        } else {
            for (name, service) in original["services"]
                .as_object_mut()
                .ok_or(crate::language::Msg("server.apps.template_services"))?
            {
                let image = crate::util::text(&recipe["services"][name], "image")?;
                let before = crate::util::text(service, "image")?;
                ensure!(
                    image.split_once(':').map(|v| v.0) == before.split_once(':').map(|v| v.0)
                        && crate::deploy::image(image),
                    crate::language::Msg("server.apps.system_image")
                );
                if matches!(id, "wg-easy" | "amneziawg" | "headscale" | "adguard-home") {
                    ensure!(
                        image
                            .split_once('@')
                            .is_some_and(|(_, hash)| crate::versions::image_id(hash)),
                        crate::language::Msg("server.apps.digest")
                    );
                }
                service["image"] = json!(image);
            }
            original["x-arivo"]["version"] = json!(meta.version);
            ensure!(
                original == recipe,
                crate::language::Msg("server.apps.system_template")
            );
        }
    }
    let cfg: Config = serde_json::from_value(
        json!({"project":"catalog","instance":"test","method":"compose","service":"app","source":"compose.yaml"}),
    )?;
    ensure!(
        recipe["services"]
            .as_object()
            .is_some_and(|s| s.values().all(|v| v
                .get("image")
                .is_none_or(|i| i.as_str().is_some_and(crate::deploy::image)))),
        crate::language::Msg("server.apps.catalog_image")
    );
    let plan = crate::compose::plan(bytes, &cfg, "review")?;
    ensure!(
        id == "plainstats" || plan.builds.is_empty(),
        crate::language::Msg("server.apps.prebuilt")
    );
    ensure!(
        recipe["services"]["app"].is_object(),
        crate::language::Msg("server.apps.app_service")
    );
    Ok(())
}

// A project list may contain many instances of the same bundled app.
// Cache immutable catalog metadata only, never a user's selection or a
// registry lookup. Signed overlays still require their own verified source.
pub(crate) fn image_summary(cfg: &Config) -> Option<Value> {
    if cfg.template.is_empty() {
        return None;
    }
    if cfg.recipe.is_some() || cfg.installed_source.is_some() {
        let source = crate::recipes::bytes(cfg).ok()?;
        if !cfg.template_hash.is_empty() && cfg.template_hash != digest(&source) {
            return None;
        }
        return crate::template_tags::metadata(&cfg.template, &source, cfg.image_tag.as_deref())
            .ok();
    }
    static BUILTINS: std::sync::LazyLock<BTreeMap<&str, (String, Value)>> =
        std::sync::LazyLock::new(|| {
            RECIPES
                .iter()
                .filter_map(|&(id, bytes, _)| {
                    Some((
                        id,
                        (
                            digest(bytes),
                            crate::template_tags::metadata(id, bytes, None).ok()?,
                        ),
                    ))
                })
                .collect()
        });
    let (revision, meta) = BUILTINS.get(cfg.template.as_str())?;
    if !cfg.template_hash.is_empty() && &cfg.template_hash != revision {
        return None;
    }
    let mut result = meta.clone();
    if let Some(selected) = &cfg.image_tag {
        result["selected_tag"] = json!(selected);
    }
    Some(result)
}

pub fn list() -> Result<Value> {
    let mut list = Vec::new();
    for (id, bytes, _) in RECIPES {
        let recipe = get(id)?;
        let mut row = json!(recipe);
        row["id"] = json!(id);
        row["hash"] = json!(digest(bytes));
        row["template_images"] = crate::template_tags::metadata(id, bytes, None)?;
        if *id == "plainstats" {
            row["repo"] = json!(PLAINSTATS_REPO);
            row["branch"] = json!(format!("v{}", recipe.version));
        }
        list.push(row);
    }
    Ok(Value::Array(list))
}

// Keep localization at the response boundary. The original signed recipe,
// its digest and the generated deployment configuration stay byte-for-byte intact.
// A newer catalog can change individual warnings without changing the app ID.
pub(crate) fn present(rows: &mut Value, language: crate::language::Language) {
    type Catalog = BTreeMap<&'static str, (&'static str, Recipe)>;
    static BUILTINS: std::sync::LazyLock<Catalog> = std::sync::LazyLock::new(|| {
        RECIPES
            .iter()
            .filter_map(|&(id, bytes, group)| {
                metadata(bytes).ok().map(|recipe| (id, (group, recipe)))
            })
            .collect()
    });
    let items = match rows {
        Value::Array(values) => values.as_mut_slice(),
        row => std::slice::from_mut(row),
    };
    for row in items {
        let Some(fields) = row.as_object_mut() else {
            continue;
        };
        fields.remove("metadata_keys");
        let Some(id) = fields.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some((group, original)) = BUILTINS.get(id) else {
            continue;
        };
        let stem = format!("recipe.app_{}", id.replace('-', "_"));
        let mut keys = json!({});
        for (field, source, key) in [
            ("category", &original.category, (*group).to_owned()),
            ("about", &original.about, format!("{stem}.about")),
            ("notice", &original.notice, format!("{stem}.notice")),
        ] {
            if !source.is_empty()
                && fields.get(field).and_then(Value::as_str) == Some(source.as_str())
            {
                fields.insert(
                    field.to_owned(),
                    Value::String(language.format(&key, &json!({}))),
                );
                keys[field] = Value::String(key);
            }
        }
        fields.insert("metadata_keys".to_owned(), keys);
    }
}

pub fn validate(cfg: &Config) -> Result<()> {
    let id = cfg.template.as_str();
    let entry = crate::recipes::meta(cfg)?;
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
        crate::language::Msg("server.apps.built_in")
    );
    ensure!(
        !entry.domain || (!cfg.domains.is_empty() && cfg.publish == 0),
        crate::language::Msg("server.apps.https")
    );
    ensure!(
        id != "adminer" || (cfg.domains.is_empty() && cfg.publish == 0 && cfg.host_port() > 0),
        crate::language::Msg("server.apps.adminer")
    );
    ensure!(
        !matches!(id, "wg-easy" | "amneziawg" | "3x-ui") || cfg.publish == 0,
        crate::language::Msg("server.apps.admin")
    );
    crate::network_templates::validate(cfg)?;
    if id == "3x-ui" {
        ensure!(
            cfg.ports
                .iter()
                .all(|p| p.protocol != Protocol::Tcp || p.target != cfg.port),
            crate::language::Msg("server.apps.panel_port")
        );
        return Ok(());
    }
    ensure!(
        cfg.ports.len() == entry.ports.len(),
        crate::language::Msg("server.apps.port_count")
    );
    for (i, (binding, default)) in cfg.ports.iter().zip(&entry.ports).enumerate() {
        let target = match (id, i) {
            ("wg-easy" | "amneziawg", _) | ("outline", 0 | 1) => binding.host,
            _ => default.target,
        };
        ensure!(
            binding.protocol == default.protocol && binding.target == target,
            crate::language::Msg("server.apps.protocol")
        );
        if matches!(id, "postgres" | "mariadb" | "redis") || (id == "outline" && i == 2) {
            ensure!(
                !binding.public,
                crate::language::Msg("server.apps.local_only")
            );
        }
    }
    if id == "outline" {
        let ports = &cfg.ports;
        ensure!(
            ports[0].host == ports[1].host
                && ports[0].public == ports[1].public
                && ports[0].host != 9091,
            crate::language::Msg("server.apps.client_port")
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
    ensure!(
        crate::recipes::bytes(cfg)?.as_ref() == bytes,
        crate::language::Msg("server.apps.template_contents")
    );
    let meta = crate::recipes::meta(cfg)?;
    for key in meta.secrets.iter().chain(meta.fields.keys()) {
        let value =
            cfg.env
                .get(key)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| crate::language::Text {
                    key: "server.apps.template_parameter",
                    args: json!({"key":key}),
                })?;
        let hex = |n| value.len() == n && value.bytes().all(|b| b.is_ascii_hexdigit());
        match key.as_str() {
            "PUBLIC_HOST" => endpoint(value)?,
            "ADMIN_PASSWORD" if cfg.template == "adguard-home" => ensure!(
                (16..=72).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
                crate::language::Msg("server.apps.adguard_password")
            ),
            "TG_SECRET" => ensure!(hex(32), crate::language::Msg("server.apps.telegram_secret")),
            "TWO_FACTOR_ENCRYPTION_KEY" => {
                ensure!(hex(64), crate::language::Msg("server.apps.key_length"))
            }
            "SIGNUPS_ALLOWED" => ensure!(
                matches!(value.as_str(), "true" | "false"),
                crate::language::Msg("server.apps.registration")
            ),
            "PROXY_TYPE" => ensure!(
                matches!(value.as_str(), "socks5" | "http"),
                crate::language::Msg("server.apps.socks")
            ),
            "TZ" => ensure!(
                value.len() <= 64
                    && !value.starts_with('/')
                    && !value.contains("..")
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b)),
                crate::language::Msg("server.apps.timezone")
            ),
            _ if meta.fields.contains_key(key) => ensure!(
                value.len() <= 512 && !value.contains(['\n', '\r', '\0']),
                crate::language::Text {
                    key: "server.checks.value",
                    args: serde_json::json!({"key": key.to_string()})
                }
            ),
            _ => ensure!(
                (16..=128).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
                crate::language::Text {
                    key: "server.checks.length",
                    args: serde_json::json!({"key": key.to_string()})
                }
            ),
        }
    }
    for key in cfg.env.keys() {
        ensure!(
            meta.fields.contains_key(key) || meta.secrets.contains(key),
            crate::language::Text {
                key: "server.checks.template",
                args: serde_json::json!({"key": key.to_string()})
            }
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

pub fn configure(model: &mut Value, cfg: &Config) -> Result<()> {
    if let Some(tag) = &cfg.image_tag {
        crate::template_tags::apply(&cfg.template, model, tag)?;
    }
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
        "adguard-home" => {
            // The upstream CoreDNS executable has cap_net_bind_service=ep.
            // Linux can reject exec before it reads the high-port Corefile
            // if that file capability is missing from the bounding set.
            let gate = &mut model["services"]["dns"];
            ensure!(
                gate["image"]
                    .as_str()
                    .and_then(|image| image.split_once('@'))
                    .is_some_and(|(name, digest)| name.starts_with("coredns/coredns:")
                        && crate::versions::image_id(digest))
                    && gate["cap_drop"] == json!(["ALL"])
                    && gate["read_only"] == true
                    && gate["security_opt"] == json!(["no-new-privileges:true"]),
                crate::language::Msg("server.apps.coredns")
            );
            gate["cap_add"] = json!(["NET_BIND_SERVICE"]);
        }
        _ => {}
    }
    crate::network_templates::render(model, cfg)
}

pub fn check_host(cfg: &Config) -> Result<()> {
    ensure!(
        !crate::recipes::meta(cfg)?.amd64 || cfg!(target_arch = "x86_64"),
        crate::language::Msg("server.apps.amd64_only")
    );
    if cfg.template == "amneziawg" {
        ensure!(
            Path::new("/dev/net/tun").exists(),
            crate::language::Msg("server.apps.tun")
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
        crate::language::Msg("server.apps.telegram")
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
