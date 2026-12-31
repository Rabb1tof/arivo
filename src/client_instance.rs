//! Resolve one trusted, active template. Names supplied by a caller can never
//! select a Docker container, a CLI executable, or a management endpoint.
use super::*;

#[derive(Serialize)]
pub(super) struct Service {
    pub provider: String,
    pub container: String,
    pub endpoint: String,
    pub local: bool,
    pub release: String,
}

pub(super) fn trusted<'a>(
    root: &Path,
    item: &'a Deployment,
    release: &str,
) -> Result<(&'a str, String)> {
    let cfg = &item.config;
    let active = &item.runtime;
    ensure!(active.running, crate::language::Msg("server.apps.stopped"));
    ensure!(
        active.release == release
            && release.len() == 32
            && release.bytes().all(|c| c.is_ascii_hexdigit()),
        STALE
    );
    ensure!(
        matches!(cfg.template.as_str(), "outline" | "headscale"),
        UNTRUSTED
    );
    cfg.validate().map_err(|e| UNTRUSTED.because(e))?;
    let source = crate::recipes::bytes(cfg).map_err(|e| UNTRUSTED.because(e))?;
    crate::templates::check_inputs(cfg, &source).map_err(|e| UNTRUSTED.because(e))?;
    let dir = runtime::control_dir(root, item);
    let saved = runtime::read_limited(&dir.join("template.yaml"), 112 * 1024)
        .map_err(|e| UNTRUSTED.because(e))?;
    ensure!(
        cfg.template_hash == digest(&source) && saved == source.as_ref(),
        UNTRUSTED
    );
    let recipe: Value = serde_saphyr::from_slice(&source).map_err(|e| UNTRUSTED.because(e))?;
    let image = field(&recipe["services"]["app"], "image");
    ensure!(
        recipe["services"].as_object().is_some_and(|s| s.len() == 1)
            && cfg.bind == 0
            && cfg.publish == 0,
        UNTRUSTED
    );
    if cfg.template == "outline" {
        ensure!(
            image.starts_with("quay.io/outline/shadowbox:")
                && cfg.port == 0
                && cfg.domains.is_empty()
                && cfg.ports.len() == 3
                && cfg.ports[2].target == 9091
                && !cfg.ports[2].public,
            UNTRUSTED
        );
    } else {
        ensure!(
            image.starts_with("ghcr.io/juanfont/headscale:")
                && image
                    .split_once('@')
                    .is_some_and(|(_, id)| crate::versions::image_id(id))
                && cfg.port == 8080
                && cfg.host_port() == 0
                && cfg.ports.is_empty()
                && cfg.domains.len() == 1,
            UNTRUSTED
        );
    }
    let primary = active.primary.as_ref().ok_or(UNTRUSTED)?;
    ensure!(
        active.targets.as_slice() == std::slice::from_ref(primary),
        UNTRUSTED
    );
    let name = ident(primary.strip_prefix("docker:").ok_or(UNTRUSTED)?)
        .map_err(|e| UNTRUSTED.because(e))?;
    let mut pins = crate::containers::release_images(&dir, &cfg.runtime(), release)
        .map_err(|e| UNTRUSTED.because(e))?;
    ensure!(pins.len() == 1, UNTRUSTED);
    let pin = pins
        .remove(&format!("{}-app:{}", cfg.runtime(), &release[..12]))
        .ok_or(UNTRUSTED)?;
    Ok((name, pin))
}

pub(super) fn checked(
    root: &Path,
    item: &Deployment,
    name: &str,
    pin: &str,
    status: &Value,
) -> Result<Service> {
    let cfg = &item.config;
    let owner = cfg.runtime();
    let release = &item.runtime.release;
    let id = field(status, "id");
    ensure!(
        status["running"] == true && status["paused"] == false && status["restarting"] == false,
        OFFLINE
    );
    ensure!(
        id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && status["name"] == format!("/{name}")
            && status["image"] == pin
            && status["instance"] == owner
            && status["project"] == owner
            && status["service"] == "app"
            && release
                .get(..12)
                .is_some_and(|tag| status["release"] == tag)
            && status["privileged"] == false
            && status["network"].as_str().is_some_and(|network| !matches!(
                network,
                "host" | "none" | ""
            ) && !network
                .starts_with("container:")),
        UNTRUSTED
    );
    let mounts = status["mounts"].as_array().ok_or(UNTRUSTED)?;
    let data = if cfg.template == "outline" {
        "state"
    } else {
        "data"
    };
    let path = if cfg.template == "outline" {
        "/state"
    } else {
        "/var/lib/headscale"
    };
    ensure!(
        mounts.iter().any(|m| m["Destination"] == path
            && m["Type"] == "volume"
            && m["Name"] == format!("{owner}_{data}")),
        UNTRUSTED
    );
    let ports = status["ports"].as_object().ok_or(UNTRUSTED)?;
    let (endpoint, local) = if cfg.template == "outline" {
        let bindings = ports
            .get("9091/tcp")
            .and_then(Value::as_array)
            .ok_or(UNTRUSTED)?;
        ensure!(
            bindings.len() == 1
                && bindings[0]["HostIp"] == "127.0.0.1"
                && field(&bindings[0], "HostPort").parse::<u16>().ok() == Some(cfg.ports[2].host),
            crate::language::Msg("server.apps.outline_port")
        );
        (
            format!(
                "{}:{}",
                cfg.env.get("PUBLIC_HOST").ok_or(UNTRUSTED)?,
                cfg.ports[0].host
            ),
            !cfg.ports[0].public,
        )
    } else {
        ensure!(
            ports
                .values()
                .all(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty)),
            crate::language::Msg("server.apps.headscale_ports")
        );
        let config = runtime::control_dir(root, item).join("headscale.yaml");
        ensure!(
            mounts
                .iter()
                .any(|m| m["Destination"] == "/etc/headscale/config.yaml"
                    && m["Type"] == "bind"
                    && m["RW"] == false
                    && Path::new(field(m, "Source")) == config)
                && runtime::read_limited(&config, 64 * 1024).map_err(|e| UNTRUSTED.because(e))?
                    == crate::network_templates::headscale_config(cfg)?.as_bytes(),
            crate::language::Msg("server.apps.headscale_check")
        );
        (
            format!("https://{}", cfg.domains.first().ok_or(UNTRUSTED)?),
            false,
        )
    };
    Ok(Service {
        container: id.into(),
        provider: cfg.template.clone(),
        endpoint,
        local,
        release: release.clone(),
    })
}

pub(super) async fn inspect(root: &Path, item: &Deployment, release: &str) -> Result<Service> {
    let (name, pin) = trusted(root, item, release)?;
    // Select named fields only. Docker's full inspect response includes env.
    const FIELDS: &str = r#"{"id":{{json .Id}},"name":{{json .Name}},"image":{{json .Image}},"instance":{{json (index .Config.Labels "io.arivo.instance")}},"project":{{json (index .Config.Labels "com.docker.compose.project")}},"service":{{json (index .Config.Labels "com.docker.compose.service")}},"release":{{json (index .Config.Labels "io.arivo.release")}},"running":{{json .State.Running}},"paused":{{json .State.Paused}},"restarting":{{json .State.Restarting}},"network":{{json .HostConfig.NetworkMode}},"privileged":{{json .HostConfig.Privileged}},"ports":{{json .NetworkSettings.Ports}},"mounts":{{json .Mounts}}}"#;
    let raw = output(
        program("/usr/bin/docker").args(["container", "inspect", "--format", FIELDS, "--", name]),
        5,
        32 * 1024,
    )
    .await
    .map_err(|_| OFFLINE)?;
    checked(
        root,
        item,
        name,
        &pin,
        &serde_json::from_slice(&raw).map_err(|e| UNTRUSTED.because(e))?,
    )
}
