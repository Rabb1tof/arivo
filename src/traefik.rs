//! Managed Traefik. A private, directory-watched File Provider handles route
//! changes. Only changes to the startup configuration interrupt connections.
use crate::{
    bridge,
    routes::{Route, check_port, listener_ports, upstream},
    util::{digest, hostname, random_token, write_atomic},
};
#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "proxy_candidate.rs"]
pub(crate) mod candidate_unit;
#[path = "traefik_config.rs"]
mod config;
#[path = "traefik_guard.rs"]
mod guard;
pub(crate) use guard::check_guards;
#[path = "traefik_system.rs"]
mod system;
use config::{Config, Settings, accepted};
pub(crate) use system::PROBE;
pub(crate) use system::guard_installed;
use system::{ACTIVE, TOKEN, systemctl};
pub use system::{check_removal, owned_unit, remove};

pub type Certificates = BTreeMap<String, (PathBuf, PathBuf)>;
pub const VERSION: &str = "3.8.3";
pub const PROXY: &str = "/usr/local/lib/arivo/traefik";
pub const BRIDGE: &str = "/usr/local/lib/arivo/bridge";
pub const UNIT: &str = "/etc/systemd/system/arivo-traefik.service";
pub const BRIDGE_UNIT: &str = "/etc/systemd/system/arivo-bridge.service";
pub const BRIDGE_SOCKET: &str = "/etc/systemd/system/arivo-bridge.socket";
pub const ACME: &str = "/var/lib/arivo-traefik/acme.json";
pub const FILE: &str = "/etc/arivo-traefik/active/traefik.yml";
pub const DYNAMIC: &str = "/etc/arivo-traefik/active/rules/routes.yml";
type Routes = BTreeMap<String, Route>;
pub(crate) const API_PORT: u16 = 28732;
const SERVICE: &str = "arivo-traefik.service";
pub(crate) const DASHBOARD_REFRESH: crate::language::Msg =
    crate::language::Msg("server.dashboard.refresh");

// The router name is recorded in the request log. An ordinal can be reused
// by another project after any insertion, deletion or reordering of routes.
pub(crate) fn router_name(route: &Route, entry: &str, path: &str) -> String {
    let prefix = if route.instance == "@panel" {
        "panel"
    } else {
        "app"
    };
    let key = digest(format!(
        "{}\0{}\0{entry}\0{path}\0{}",
        route.instance,
        route.host,
        route.redirect_to.as_deref().unwrap_or_default()
    ));
    format!("{prefix}-{key}")
}

fn panel_ip() -> Option<IpAddr> {
    let env = fs::read_to_string("/etc/arivo/panel.env").ok()?;
    let origin = env.lines().find_map(|s| s.strip_prefix("ARIVO_ORIGIN="))?;
    url::Url::parse(origin)
        .ok()?
        .host_str()?
        .trim_matches(['[', ']'])
        .parse()
        .ok()
}

fn prior(path: &str) -> Result<Option<Vec<u8>>> {
    if Path::new(path).try_exists()? {
        Ok(Some(fs::read(path)?))
    } else {
        Ok(None)
    }
}

fn settings(
    root: &Path,
    dir: PathBuf,
    preview: bool,
    probe: String,
    secret: String,
) -> Result<Settings> {
    let mut ports = listener_ports()?;
    // The uninstall CLI may not have the socket-activated broker's overrides.
    if std::env::var_os("ARIVO_PROXY_HTTP_PORT").is_none()
        && std::env::var_os("ARIVO_PROXY_HTTPS_PORT").is_none()
        && let Some(data) = prior(FILE)?
    {
        let old: Value = serde_json::from_slice(&data)?;
        let port = |name: &str| {
            old["entryPoints"][name]["address"]
                .as_str()?
                .strip_prefix(':')?
                .parse()
                .ok()
        };
        if let (Some(http), Some(https)) = (port("web"), port("secure")) {
            ports = (http, https);
        }
    }
    Ok(Settings {
        dashboard: !root.join("kept-apps").exists() && crate::dashboard::enabled(root)?,
        dir,
        preview,
        ip: panel_ip(),
        ports,
        bridge: SocketAddr::from((Ipv4Addr::LOCALHOST, bridge::PORT)),
        secret,
        probe,
    })
}

async fn check_private_ports() -> Result<()> {
    for port in [API_PORT, bridge::PORT] {
        if port == bridge::PORT
            && owned_unit()
            && systemctl(&["is-active", "--quiet", "arivo-bridge.socket"])
                .await
                .is_ok()
        {
            continue;
        }
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| {
            crate::language::Text {
                key: "server.network.busy",
                args: serde_json::json!({"port":port.to_string()}),
            }
            .because(e)
        })?;
    }
    Ok(())
}

impl Config {
    fn assets(&self, base: &Path) -> Result<()> {
        // Only the root-owned outer directory is traversable on the host. A
        // read-only bind mount exposes its contents to the DynamicUser, even
        // after atomic renames, without giving it ownership of configuration.
        for (name, data) in &self.assets {
            let path = base.join("tls").join(name);
            if fs::read(&path).ok().as_ref() != Some(data) {
                write_atomic(&path, data, 0o444)?;
            }
        }
        Ok(())
    }

    fn address(&self, name: &str) -> Result<SocketAddr> {
        let value = self.startup["entryPoints"][name]["address"]
            .as_str()
            .ok_or(crate::language::Msg("server.gateway.traefik_address"))?;
        let addr = if let Some(port) = value.strip_prefix(':') {
            SocketAddr::from((Ipv4Addr::LOCALHOST, port.parse::<u16>()?))
        } else {
            value.parse()?
        };
        ensure!(
            addr.ip().is_loopback(),
            crate::language::Msg("server.gateway.traefik_local")
        );
        Ok(addr)
    }

    async fn confirm(&self, token: &str) -> Result<()> {
        wait_for(&self.rules, self.address("control")?, token).await?;
        if !self.leaves.is_empty() {
            for (host, der) in &self.leaves {
                let addr = if let Some(entry) = self.origins.get(host) {
                    let value = self.startup["entryPoints"][entry]["address"]
                        .as_str()
                        .ok_or(crate::language::Msg("server.node_routes.origin"))?;
                    value.parse::<SocketAddr>()?
                } else {
                    self.address("secure")?
                };
                check_certificate(addr, host, der).await?;
            }
        }
        Ok(())
    }
}

// Pin the exact supplied leaf, including private .test chains. The request
// reaches only loopback or the private returning bridge listener. An unmatched HTTP Host
// cannot invoke an application. Do not follow redirects or trust system proxies.
async fn check_certificate(addr: SocketAddr, host: &str, expected: &[u8]) -> Result<()> {
    ensure!(
        addr.ip().is_loopback()
            || matches!(addr.ip(),IpAddr::V4(ip) if ip.is_private() && (31000..=31999).contains(&addr.port())),
        crate::language::Msg("server.gateway.local_certs")
    );
    hostname(host)?;
    let response = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .resolve(host, addr)
        .tls_info(true)
        .danger_accept_invalid_certs(true)
        .build()?
        .head(format!("https://{host}:{}/", addr.port()))
        .header("host", "invalid")
        .send()
        .await
        .map_err(|e| {
            crate::language::Text {
                key: "server.network.traefik",
                args: serde_json::json!({"host":host}),
            }
            .because(e)
        })?;
    let leaf = response
        .extensions()
        .get::<reqwest::tls::TlsInfo>()
        .and_then(|tls| tls.peer_certificate());
    ensure!(
        leaf == Some(expected),
        crate::language::Text {
            key: "server.checks.traefik",
            args: serde_json::json!({"host": host.to_string()})
        }
    );
    Ok(())
}

pub(crate) fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

async fn check_bridge() -> Result<()> {
    let token = fs::read_to_string(TOKEN)?;
    let response = client()?
        .get(format!("http://127.0.0.1:{}/cookies", bridge::PORT))
        .header("X-Arivo-Bridge", token)
        .header("Cookie", "arivo_123=hidden; app=preserved")
        .send()
        .await
        .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.gateway.bridge")))?;
    ensure!(
        response.status() == 204
            && response
                .headers()
                .get("Cookie")
                .is_some_and(|h| h == "app=preserved"),
        crate::language::Msg("server.gateway.cookie")
    );
    Ok(())
}

async fn wait_for(expected: &Value, addr: SocketAddr, token: &str) -> Result<()> {
    ensure!(
        addr.ip().is_loopback(),
        crate::language::Msg("server.gateway.traefik_probe")
    );
    let client = client()?;
    let url = format!("http://{addr}/api/rawdata");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let observed = async {
            let mut response = client
                .get(&url)
                .header("X-Arivo-Probe", token)
                .send()
                .await?
                .error_for_status()?;
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    bytes.len() + chunk.len() <= 32 * 1024 * 1024,
                    crate::language::Msg("server.gateway.traefik_size")
                );
                bytes.extend_from_slice(&chunk);
            }
            accepted(expected, &serde_json::from_slice(&bytes)?)
        }
        .await;
        if observed.is_ok() || Instant::now() >= deadline {
            return observed.map_err(|e| {
                anyhow::anyhow!(crate::language::Text {
                    key: "server.detail.routes",
                    args: serde_json::json!({"e": crate::problem::detail(&e)})
                })
            });
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

pub(crate) async fn running_verified() -> Result<bool> {
    Ok(owned_unit() && system::inspect().await?)
}

pub async fn verify() -> Result<()> {
    ensure!(
        running_verified().await?,
        crate::language::Msg("server.gateway.traefik_service")
    );
    let rules = serde_json::from_slice(&fs::read(DYNAMIC)?)?;
    let token = fs::read_to_string(PROBE)?;
    wait_for(
        &rules,
        SocketAddr::from((Ipv4Addr::LOCALHOST, API_PORT)),
        &token,
    )
    .await?;
    check_bridge().await
}

pub(crate) async fn reopen_log(signal: bool) -> Result<u32> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.gateway.reopen")
    );
    ensure!(
        owned_unit() && system::inspect().await?,
        crate::language::Msg("server.gateway.check_traefik")
    );
    let raw = crate::broker::output(
        crate::broker::program("/usr/bin/systemctl").args([
            "show",
            "--property=MainPID",
            "--value",
            SERVICE,
        ]),
        5,
        128,
    )
    .await?;
    let pid = std::str::from_utf8(&raw)?.trim().parse::<u32>()?;
    ensure!(
        pid > 1,
        crate::language::Msg("server.gateway.traefik_process")
    );
    if signal {
        systemctl(&["kill", "--kill-who=main", "--signal=USR1", SERVICE]).await?;
    }
    Ok(pid)
}

// A static entry-point change can stop the writer even with other sites
// still active. Preserve the same loss signal on handover and compensation.
async fn stop_writer(root: &Path, disable: bool) -> Result<()> {
    let args: &[&str] = if disable {
        &["disable", "--now", SERVICE]
    } else {
        &["stop", SERVICE]
    };
    crate::requests::proxy::spool::on_stop(
        root,
        Path::new(crate::requests::proxy::TRAEFIK),
        systemctl(args),
    )
    .await
}

async fn stop_units(root: &Path) -> Result<()> {
    if owned_unit() {
        system::inspect().await?;
        stop_writer(root, true).await?;
        systemctl(&["stop", "arivo-bridge.socket", "arivo-bridge.service"]).await?;
    }
    Ok(())
}

pub async fn stop(root: &Path) -> Result<()> {
    if !guard_installed()? {
        return stop_units(root).await;
    }
    // Stopping the last site does not normally regenerate the provider.
    // Retire old loopback targets before removing its startup check.
    let running = system::inspect().await?;
    system::preflight()?;
    let path = Path::new(DYNAMIC);
    let before = prior(DYNAMIC)?;
    let clean = if let Some(bytes) = &before {
        let mut rules = serde_json::from_slice(bytes)?;
        guard::restrict(&mut rules, &Default::default())
            .then(|| serde_json::to_vec(&rules))
            .transpose()?
    } else {
        None
    };
    let result = async {
        stop_units(root).await?;
        if let Some(bytes) = clean {
            write_atomic(path, bytes, 0o444)?;
        }
        system::set_guard(false).await
    }
    .await;
    if let Err(error) = result {
        system::set_guard(true).await?;
        if let Some(bytes) = before {
            write_atomic(path, bytes, 0o444)?;
        }
        if running {
            resume().await?;
        }
        return Err(error);
    }
    Ok(())
}

pub async fn resume() -> Result<()> {
    ensure!(
        owned_unit(),
        crate::language::Msg("server.gateway.traefik_owner")
    );
    system::inspect().await?;
    system::preflight()?;
    systemctl(&["enable", "--now", SERVICE]).await?;
    verify().await
}

fn advance_generation(next: &mut Value) -> Result<()> {
    let routers = next["http"]["routers"]
        .as_object_mut()
        .ok_or(crate::language::Msg("server.gateway.traefik_routes"))?;
    let name = routers
        .keys()
        .find(|k| k.starts_with("control-"))
        .cloned()
        .ok_or(crate::language::Msg("server.gateway.probe_rule"))?;
    let rule = routers
        .remove(&name)
        .ok_or(crate::language::Msg("server.gateway.probe_rule"))?;
    routers.insert(format!("control-{}", uuid::Uuid::new_v4().simple()), rule);
    Ok(())
}

pub async fn retry() -> Result<()> {
    // Changing only the API router gives the resolver a fresh provider event
    // without replacing its ACME store or restarting open connections.
    verify().await?;
    let before = fs::read(DYNAMIC)?;
    let mut next: Value = serde_json::from_slice(&before)?;
    advance_generation(&mut next)?;
    write_atomic(Path::new(DYNAMIC), serde_json::to_vec(&next)?, 0o444)?;
    if let Err(error) = verify().await {
        write_atomic(Path::new(DYNAMIC), before, 0o444)?;
        verify().await?;
        return Err(error);
    }
    Ok(())
}

// The rc.2 installer and updater know nothing about the new host routes.
// Compare the saved provider only with a live local Dashboard binding.
// This path never provisions a binary, enables a unit or restarts Traefik.
fn dashboard_file(path: &Path) -> Result<Vec<u8>> {
    ensure!(crate::routes::trusted_file(path)?, DASHBOARD_REFRESH);
    crate::runtime::read_limited(path, 16 * 1024 * 1024)
}

fn dashboard_patch(
    all: &Routes,
    before: &[u8],
    token: &Path,
    bridge: SocketAddr,
) -> Result<Option<Vec<u8>>> {
    crate::node_routes::validate(all)?;
    ensure!(crate::routes::trusted_file(token)?, DASHBOARD_REFRESH);
    let secret = String::from_utf8(crate::runtime::read_limited(token, 43)?)?;
    ensure!(
        secret.len() == 43
            && secret
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        DASHBOARD_REFRESH
    );
    let mut next: Value = serde_json::from_slice(before)?;
    if !Config::upgrade_dashboard(all, &mut next, bridge, &secret)? {
        return Ok(None);
    }
    advance_generation(&mut next)?;
    let candidate = serde_json::to_vec(&next)?;
    ensure!(candidate.len() <= 16 * 1024 * 1024, DASHBOARD_REFRESH);
    Ok(Some(candidate))
}

pub(crate) fn dashboard_active(root: &Path, all: &Routes) -> Result<bool> {
    Ok(all
        .values()
        .any(|r| crate::dashboard::Site::active(all, r).is_some())
        && !root.join("kept-apps").try_exists()?
        && crate::gateway::engine(root)? == crate::gateway::Engine::Traefik
        && crate::dashboard::enabled(root)?
        && crate::gateway::running(crate::gateway::Engine::Traefik))
}

pub(crate) fn dashboard_pending(root: &Path, all: &Routes) -> Result<bool> {
    if !dashboard_active(root, all)? {
        return Ok(false);
    }
    let inspect = || -> Result<bool> {
        let before = dashboard_file(Path::new(DYNAMIC))?;
        Ok(dashboard_patch(
            all,
            &before,
            Path::new(TOKEN),
            SocketAddr::from((Ipv4Addr::LOCALHOST, bridge::PORT)),
        )?
        .is_some())
    };
    inspect().map_err(|_| DASHBOARD_REFRESH.into())
}

async fn publish_dashboard(
    file: &Path,
    before: &[u8],
    candidate: &[u8],
    check: impl AsyncFn() -> Result<()>,
) -> Result<()> {
    check().await?;
    ensure!(dashboard_file(file)? == before, DASHBOARD_REFRESH);
    write_atomic(file, candidate, 0o444)?;
    if let Err(failure) = check().await {
        // Never restore over a competing edit. Keep the durable discovery
        // marker until the provider and saved file agree again.
        ensure!(dashboard_file(file)? == candidate, DASHBOARD_REFRESH);
        write_atomic(file, before, 0o444)?;
        check()
            .await
            .map_err(|_| crate::language::Msg("server.gateway.recovery_error"))?;
        return Err(failure);
    }
    ensure!(dashboard_file(file)? == candidate, DASHBOARD_REFRESH);
    Ok(())
}

pub(crate) async fn refresh_dashboard(root: &Path, all: &Routes) -> Result<()> {
    if !dashboard_active(root, all)? {
        return Ok(());
    }
    let file = Path::new(DYNAMIC);
    let before = dashboard_file(file)?;
    let Some(next) = dashboard_patch(
        all,
        &before,
        Path::new(TOKEN),
        SocketAddr::from((Ipv4Addr::LOCALHOST, bridge::PORT)),
    )?
    else {
        return verify().await;
    };
    publish_dashboard(file, &before, &next, verify).await
}

/// A separate, time-limited unprivileged process. No ACME provider, network
/// egress, online credentials or writes to the live File Provider.
pub async fn candidate(root: &Path, all: &Routes, certs: &Certificates) -> Result<()> {
    if !all.values().any(|r| r.enabled && !r.external) {
        return Ok(());
    }
    if !system::inspect().await? {
        check_private_ports().await?;
    }
    system::preflight()?;
    system::binary(root).await?;
    let runtime = candidate_unit::runtime();
    let temp = tempfile::Builder::new()
        .prefix("arivo-traefik-")
        .tempdir_in("/run")?;
    let base = temp.path().join("active");
    for path in [&base, &base.join("rules"), &base.join("tls")] {
        system::directory(path, 0o755)?;
    }
    let dir = runtime.join("config");
    let settings = settings(root, dir.clone(), true, random_token(32), random_token(32))?;
    let config = Config::render(all, certs, &settings)?;
    config.assets(&base)?;
    write_atomic(
        &base.join("traefik.yml"),
        serde_json::to_vec(&config.startup)?,
        0o444,
    )?;
    write_atomic(
        &base.join("rules/routes.yml"),
        serde_json::to_vec(&config.rules)?,
        0o444,
    )?;
    candidate_unit::run(
        &runtime,
        &base,
        "config",
        &[
            PROXY,
            &format!("--configFile={}/traefik.yml", dir.display()),
        ],
        config.confirm(&settings.probe),
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.traefik_test").because(e))
}

struct Snapshot {
    startup: Option<Vec<u8>>,
    rules: Option<Vec<u8>>,
}

// Only the two generated provider documents belong in the short-lived,
// root-only first-start journal. The paths, ACME store and keys are fixed
// outside the journal. Never overwrite another writer's configuration.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBackup {
    startup: Option<String>,
    rules: Option<String>,
    next_startup: String,
    next_rules: String,
    guarded: bool,
    autostart: bool,
}

impl StartBackup {
    fn encode(
        old: &Snapshot,
        startup: &[u8],
        rules: &[u8],
        guarded: bool,
        autostart: bool,
    ) -> Result<Vec<u8>> {
        let document = |bytes: &Option<Vec<u8>>| -> Result<Option<String>> {
            Ok(bytes
                .as_deref()
                .map(std::str::from_utf8)
                .transpose()?
                .map(str::to_owned))
        };
        Ok(serde_json::to_vec(&Self {
            startup: document(&old.startup)?,
            rules: document(&old.rules)?,
            next_startup: digest(startup),
            next_rules: digest(rules),
            guarded,
            autostart,
        })?)
    }

    fn check(&self, startup: &Path, rules: &Path) -> Result<()> {
        for (path, old, next) in [
            (startup, &self.startup, &self.next_startup),
            (rules, &self.rules, &self.next_rules),
        ] {
            if crate::routes::trusted_file(path)? {
                let current = crate::runtime::read_limited(path, 32 * 1024 * 1024)?;
                ensure!(
                    Some(current.as_slice()) == old.as_deref().map(str::as_bytes)
                        || digest(&current) == *next,
                    crate::routes::START_PENDING
                );
            } else {
                ensure!(old.is_none(), crate::routes::START_PENDING);
            }
        }
        Ok(())
    }

    fn restore(self, startup: &Path, rules: &Path) -> Result<()> {
        self.check(startup, rules)?;
        Snapshot {
            startup: self.startup.map(String::into_bytes),
            rules: self.rules.map(String::into_bytes),
        }
        .restore(startup, rules)
    }
}

pub(crate) async fn restore_start(root: &Path) -> Result<()> {
    let backup: StartBackup = serde_json::from_slice(&crate::routes::start_backup(root)?)
        .map_err(|e| crate::routes::START_PENDING.because(e))?;
    let startup = Path::new(FILE);
    let rules = Path::new(DYNAMIC);
    ensure!(owned_unit(), crate::routes::START_PENDING);
    system::inspect().await?;
    // Cancel a queued restart as well as a running candidate. An enabled
    // unit that was manually stopped must retain its boot policy.
    stop_writer(root, !backup.autostart).await?;
    systemctl(&["stop", "arivo-bridge.socket", "arivo-bridge.service"]).await?;
    ensure!(
        !system::inspect().await? && system::autostart().await? == backup.autostart,
        crate::routes::START_PENDING
    );
    system::preflight()?;
    backup.check(startup, rules)?;
    if guard_installed()? != backup.guarded {
        system::set_guard(backup.guarded).await?;
    }
    backup.restore(startup, rules)
}

impl Snapshot {
    // Applying a dynamic route must not bounce a running proxy just to
    // migrate log fields. Only retain the exact old allowlist. A capture
    // toggle, a privacy change or a required restart uses the new format.
    fn defer_log_migration(&self, desired: &mut Value) {
        let Some(old) = self
            .startup
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        else {
            return;
        };
        if !old["accessLog"].is_object() || !desired["accessLog"].is_object() {
            return;
        }
        let mut legacy = desired.clone();
        let Some(names) = legacy["accessLog"]["fields"]["names"].as_object_mut() else {
            return;
        };
        names.remove("entryPointName");
        names.remove("RouterName");
        for field in ["RequestPort", "RequestScheme"] {
            names.insert(field.into(), json!("keep"));
        }
        if old == legacy || self.only_throttle_changed(&legacy) {
            *desired = legacy;
        }
    }

    // Saving the startup fix alone must not interrupt existing sites or TCP
    // streams. It takes effect the next time Traefik needs to start anyway.
    fn only_throttle_changed(&self, desired: &Value) -> bool {
        let Some(mut old) = self
            .startup
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        else {
            return false;
        };
        if old["providers"]["providersThrottleDuration"] != "100ms"
            || desired["providers"]["providersThrottleDuration"] != "0s"
        {
            return false;
        }
        old["providers"]["providersThrottleDuration"] = json!("0s");
        old == *desired
    }

    fn restore(&self, startup: &Path, dynamic: &Path) -> Result<()> {
        for (path, old) in [(startup, &self.startup), (dynamic, &self.rules)] {
            if let Some(bytes) = old {
                write_atomic(path, bytes, 0o444)?;
            } else if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

pub async fn apply(
    root: &Path,
    all: &Routes,
    certs: &Certificates,
    reviewed_running: Option<bool>,
) -> Result<()> {
    if !all.values().any(|r| r.enabled && !r.external) {
        return stop(root).await;
    }
    let running = system::inspect().await?;
    if let Some(expected) = reviewed_running {
        ensure!(
            running == expected,
            crate::language::Msg("server.gateway.rules_services")
        );
    }
    if !running {
        check_private_ports().await?;
    }
    system::preflight()?;
    system::binary(root).await?;
    let (probe, secret) = system::layout()?;
    let previous = Snapshot {
        startup: prior(FILE)?,
        rules: prior(DYNAMIC)?,
    };
    let settings = settings(
        root,
        "/run/arivo-traefik/config".into(),
        false,
        probe,
        secret,
    )?;
    let mut config = Config::render(all, certs, &settings)?;
    if crate::requests::proxy::enabled(root) && !root.join("kept-apps").exists() {
        crate::requests::proxy::traefik(&mut config.startup, crate::requests::proxy::agents(root));
    }
    if std::env::var_os("ARIVO_TRAEFIK_CA_SERVER").is_none()
        && config.startup.get("certificatesResolvers").is_some()
        && let Some(old) = &previous.startup
    {
        let old: Value = serde_json::from_slice(old)?;
        if old["certificatesResolvers"]["arivo"]["acme"]
            .get("caServer")
            .is_some()
        {
            config.startup["certificatesResolvers"] = old["certificatesResolvers"].clone();
        }
    }
    if running {
        previous.defer_log_migration(&mut config.startup);
    }
    config.assets(Path::new(ACTIVE))?;
    let previous_guard = guard_installed()?;
    let protect = all.values().any(|r| {
        r.enabled
            && r.editor
                .as_deref()
                .is_some_and(|rule| rule.spec.target.starts_with("grant:"))
    });
    // At boot a missing reservation must not prevent unrelated sites
    // starting. During an edit the reviewed table must apply in full.
    ensure!(
        !guard::limit(&mut config.rules, root).await?,
        crate::language::Msg("server.route_guard.service")
    );
    // A reviewed edit can still be refused by the state or journal check.
    // Change the guard only inside the recoverable publication below.
    let add_guard = reviewed_running.is_some() && protect && !previous_guard;
    system::install_units(protect && !add_guard).await?;
    let startup = serde_json::to_vec(&config.startup)?;
    let rules = serde_json::to_vec(&config.rules)?;
    let changed = previous.startup.as_ref() != Some(&startup);
    let restart = running && changed && !previous.only_throttle_changed(&config.startup);
    if let Some(expected) = reviewed_running {
        let backup = if running {
            None
        } else {
            Some(StartBackup::encode(
                &previous,
                &startup,
                &rules,
                previous_guard,
                system::autostart().await?,
            )?)
        };
        ensure!(
            previous.startup == prior(FILE)? && previous.rules == prior(DYNAMIC)?,
            crate::language::Msg("server.gateway.rules_services")
        );
        crate::routes::begin_edit(root, all, expected, system::inspect().await?, backup)?;
    }
    let result = async {
        if add_guard {
            system::set_guard(true).await?;
        }
        if restart {
            stop_writer(root, false).await?;
        }
        if changed {
            write_atomic(Path::new(FILE), startup, 0o444)?;
        }
        if previous.rules.as_ref() != Some(&rules) {
            write_atomic(Path::new(DYNAMIC), rules, 0o444)?;
        }
        if !running {
            if Path::new(ACME).try_exists()? {
                let state = crate::broker::output(
                    crate::broker::program("/usr/bin/systemctl").args([
                        "show",
                        "-p",
                        "ActiveState",
                        "--value",
                        SERVICE,
                    ]),
                    5,
                    256,
                )
                .await?;
                ensure!(
                    matches!(std::str::from_utf8(&state)?.trim(), "inactive" | "failed")
                        && owned_unit(),
                    crate::language::Msg("server.gateway.traefik_wait")
                );
                crate::gateway_tls::retire_superseded(root, Path::new(ACME), certs)?;
            }
            systemctl(&["enable", "--now", SERVICE]).await?;
        } else if restart {
            systemctl(&["start", SERVICE]).await?;
        }
        config.confirm(&settings.probe).await?;
        check_bridge().await?;
        // The last external route must have left the live provider before
        // systemd is allowed to start Traefik without its preflight.
        if previous_guard && !protect {
            system::set_guard(false).await?;
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if let Err(error) = result {
        let restored: Result<()> = async {
            if reviewed_running == Some(false) {
                restore_start(root).await?;
                return crate::routes::finish_restored_start(root);
            }
            if !running {
                stop_units(root).await?;
            } else if restart {
                stop_writer(root, false).await?;
            }
            if previous_guard && !protect {
                system::set_guard(true).await?;
            }
            previous.restore(Path::new(FILE), Path::new(DYNAMIC))?;
            if running {
                if restart {
                    systemctl(&["start", SERVICE]).await?;
                } else {
                    // An older process can still have the previous provider throttle.
                    tokio::time::sleep(Duration::from_millis(220)).await;
                }
                verify().await?;
            }
            if !previous_guard && protect {
                system::set_guard(false).await?;
            }
            Ok(())
        }
        .await;
        if let Err(rollback) = restored {
            bail!(crate::language::Text {
                key: "server.detail.rollback",
                args: serde_json::json!({"rollback": crate::problem::detail(&rollback),"error": crate::problem::detail(&error)})
            });
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/traefik.rs"]
mod tests;
