//! Per-node choice, ownership, guarded activation and recovery. Caddy and
//! Traefik share the deployment table and all input checks.
use crate::{
    bindings,
    broker::{output, program},
    gateway_tls as tls,
    language::{Msg, Text},
    netchange,
    routes::{self, Route},
    traefik,
    util::{digest, text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use futures_util::{TryStreamExt, stream::FuturesUnordered};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

#[path = "gateway_units.rs"]
pub(crate) mod units;

pub const ROOT: &str = "/var/lib/arivo-executor";
pub(crate) const CADDY: &str = "arivo-caddy.service";
type Table = BTreeMap<String, Route>;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Caddy,
    Traefik,
    None,
}
impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Caddy => "caddy",
            Self::Traefik => "traefik",
            Self::None => "none",
        }
    }
}

fn selected(value: &str) -> Result<Engine> {
    match value.trim() {
        "caddy" => Ok(Engine::Caddy),
        "traefik" => Ok(Engine::Traefik),
        "none" => Ok(Engine::None),
        _ => bail!(crate::language::Msg("server.gateway.engine")),
    }
}
pub fn engine(root: &Path) -> Result<Engine> {
    match fs::read_to_string(root.join("gateway")) {
        Ok(name) => selected(&name),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Engine::Caddy),
        Err(e) => Err(e.into()),
    }
}
pub fn running(mode: Engine) -> bool {
    match mode {
        Engine::Caddy => routes::owned_unit() && Path::new("/run/arivo-caddy/admin.sock").exists(),
        Engine::Traefik => traefik::owned_unit() && Path::new("/run/arivo-traefik").is_dir(),
        Engine::None => false,
    }
}
pub fn required(root: &Path) -> Result<()> {
    ensure!(
        engine(root)? != Engine::None,
        crate::language::Msg("server.gateway.need_proxy")
    );
    Ok(())
}
pub(crate) fn active(table: &Table) -> bool {
    table.values().any(|r| r.enabled && !r.external)
}
async fn version(selected: Engine) -> Option<String> {
    let path = match selected {
        Engine::Caddy if routes::exact_caddy_unit() => routes::PROXY,
        Engine::Traefik if traefik::owned_unit() => traefik::PROXY,
        _ => return None,
    };
    if !routes::trusted_file(Path::new(path)).ok()? {
        return None;
    }
    // Installation pins apply to new downloads. Existing Caddy may be older.
    // Failure to query it must not prevent the user from opening settings.
    let bytes = output(
        program(path)
            .current_dir("/")
            .gid(65534)
            .uid(65534)
            .arg("version"),
        2,
        4096,
    )
    .await
    .ok()?;
    let first = std::str::from_utf8(&bytes).ok()?.lines().next()?.trim();
    let raw = match selected {
        Engine::Caddy => first.split_ascii_whitespace().next()?.strip_prefix('v')?,
        Engine::Traefik => first.strip_prefix("Version:")?.trim(),
        Engine::None => return None,
    };
    semver::Version::parse(raw)
        .ok()
        .map(|value| value.to_string())
}

pub async fn apply(root: &Path, mode: Engine, all: &Table) -> Result<()> {
    apply_routes(root, mode, all, None).await
}

pub(crate) async fn apply_routes(
    root: &Path,
    mode: Engine,
    all: &Table,
    reviewed_running: Option<bool>,
) -> Result<()> {
    crate::node_routes::validate(all)?;
    if mode == Engine::Traefik {
        routes::guard_start(root)?;
    }
    if reviewed_running.is_some() {
        ensure!(
            mode == Engine::Traefik && engine(root)? == mode,
            Msg("server.gateway.rules_services")
        );
    }
    if !active(all) {
        if let Some(expected) = reviewed_running {
            routes::begin_edit(
                root,
                all,
                expected,
                traefik::running_verified().await?,
                None,
            )?;
        }
        return stop(root, mode, None).await;
    }
    ensure!(
        mode != Engine::None,
        crate::language::Msg("server.gateway.no_proxy")
    );
    ensure!(
        mode == Engine::Traefik
            || !all
                .values()
                .any(|r| (r.tcp || r.editor.is_some()) && r.enabled),
        crate::language::Msg("server.gateway.need_traefik")
    );
    let certs = tls::certificates(root, mode, all)?;
    if !certs.is_empty() && !root.join("kept-apps").exists() {
        tls::schedule(false).await?;
    }
    match mode {
        Engine::Traefik => traefik::apply(root, all, &certs, reviewed_running).await,
        Engine::Caddy => routes::apply_caddy(root, all, &certs).await,
        Engine::None => unreachable!(),
    }
}
async fn stop(root: &Path, mode: Engine, handover: Option<&Path>) -> Result<()> {
    match mode {
        Engine::Traefik => traefik::stop(root).await?,
        Engine::Caddy if routes::owned_unit() => {
            if let Some(folder) = handover {
                ensure!(
                    routes::exact_caddy_unit(),
                    crate::language::Msg("server.gateway.caddy_owner")
                );
                crate::caddy_probe::handover_grace(folder, false).await;
            }
            units::stop_caddy()
                .await
                .map_err(|e| crate::language::Msg("server.gateway.caddy_stop").because(e))?;
        }
        _ => (),
    }
    Ok(())
}

// Only these configuration files may be repaired automatically. Never derive
// a destination from archive entries, never restore an ACME store or a key.
struct RecoveryFiles {
    owners: Vec<std::path::PathBuf>,
    configs: Vec<(std::path::PathBuf, u32)>,
}

impl RecoveryFiles {
    fn for_engine(root: &Path, mode: Engine) -> Result<Self> {
        let mut configs = vec![(root.join("routes.json"), 0o600)];
        let owners = match mode {
            Engine::Caddy if routes::exact_caddy_unit() => {
                configs.push((routes::FILE.into(), 0o644));
                vec![routes::UNIT.into(), routes::PROXY.into()]
            }
            Engine::Traefik if traefik::owned_unit() => {
                configs.push((traefik::FILE.into(), 0o444));
                configs.push((traefik::DYNAMIC.into(), 0o444));
                vec![
                    traefik::UNIT.into(),
                    traefik::BRIDGE_UNIT.into(),
                    traefik::BRIDGE_SOCKET.into(),
                    traefik::PROXY.into(),
                    traefik::BRIDGE.into(),
                ]
            }
            _ => bail!(crate::language::Msg("server.gateway.prior_owner")),
        };
        Ok(Self { owners, configs })
    }

    fn record(&self, folder: &Path) -> Result<()> {
        let mut hashes = BTreeMap::new();
        for path in self
            .owners
            .iter()
            .chain(self.configs.iter().map(|(p, _)| p))
        {
            ensure!(
                routes::trusted_file(path)?,
                crate::language::Text {
                    key: "server.checks.file",
                    args: serde_json::json!({"path": (path.display()).to_string()})
                }
            );
            hashes.insert(path, routes::file_hash(path)?);
        }
        write_atomic(
            &folder.join("gateway-files.json"),
            serde_json::to_vec(&hashes)?,
            0o600,
        )
    }

    async fn repair(&self, folder: &Path) -> Result<()> {
        use std::io::Write;
        let mut missing = Vec::new();
        for (path, mode) in &self.configs {
            if !routes::trusted_file(path)? {
                missing.push((path, *mode));
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let archive = folder.join("gateway.tar");
        let index = folder.join("gateway-files.json");
        ensure!(
            routes::trusted_file(&archive)? && routes::trusted_file(&index)?,
            crate::language::Msg("server.gateway.missing_copy")
        );
        let hashes: BTreeMap<std::path::PathBuf, String> =
            serde_json::from_slice(&crate::runtime::read_limited(&index, 8192)?)?;
        for path in &self.owners {
            ensure!(
                routes::trusted_file(path)? && hashes.get(path) == Some(&routes::file_hash(path)?),
                crate::language::Msg("server.gateway.proxy_owner")
            );
        }
        let mut staged = Vec::new();
        for (path, mode) in missing {
            let data = output(
                program("/usr/bin/tar")
                    .args([
                        "--extract",
                        "--to-stdout",
                        "--no-recursion",
                        "--no-wildcards",
                        "--file",
                    ])
                    .arg(&archive)
                    .arg("--")
                    .arg(path.strip_prefix("/")?),
                30,
                32 * 1024 * 1024,
            )
            .await?;
            ensure!(
                !data.is_empty() && hashes.get(path) == Some(&digest(&data)),
                crate::language::Text {
                    key: "server.checks.backup",
                    args: serde_json::json!({"path": (path.display()).to_string()})
                }
            );
            let parent = path
                .parent()
                .ok_or(crate::language::Msg("server.gateway.config_folder"))?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.write_all(&data)?;
            temp.as_file()
                .set_permissions(fs::Permissions::from_mode(mode))?;
            temp.as_file().sync_all()?;
            staged.push((temp, path, parent));
        }
        for (temp, path, parent) in staged {
            temp.persist_noclobber(path)?;
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}

pub fn snapshot(root: &Path, folder: &Path) -> Result<()> {
    let old = engine(root)?;
    write_atomic(&folder.join("previous"), old.as_str(), 0o600)?;
    let (http, https) = routes::listener_ports()?;
    write_atomic(
        &folder.join("ports"),
        serde_json::to_vec(&(http, https))?,
        0o600,
    )?;
    if !running(old) {
        return Ok(());
    }
    RecoveryFiles::for_engine(root, old)?.record(folder)?;
    write_atomic(&folder.join("running"), "1", 0o600)?;
    let mut files = vec![
        root.join("routes.json"),
        root.join("served"),
        root.join("gateway-ca"),
    ];
    match old {
        Engine::Caddy => files.extend(
            [
                routes::FILE,
                routes::UNIT,
                routes::PROXY,
                "/var/lib/private/arivo-caddy/.local/share/caddy/pki",
                "/var/lib/private/arivo-caddy/.local/share/caddy/certificates",
            ]
            .map(Into::into),
        ),
        Engine::Traefik => files.extend(
            [
                traefik::UNIT,
                traefik::BRIDGE_UNIT,
                traefik::BRIDGE_SOCKET,
                traefik::PROXY,
                traefik::BRIDGE,
                "/etc/arivo-traefik",
                "/var/lib/private/arivo-traefik/acme.json",
            ]
            .map(Into::into),
        ),
        Engine::None => (),
    }
    // Back up only root-selected paths. Do not copy application directories,
    // follow links or restore an older ACME store over a more recent one.
    let mut tar = std::process::Command::new("/usr/bin/tar");
    tar.env_clear()
        .arg("-cf")
        .arg(folder.join("gateway.tar"))
        .arg("--")
        .args(files.iter().filter(|p| p.exists()));
    ensure!(
        tar.output()?.status.success(),
        crate::language::Msg("server.gateway.private_copy")
    );
    fs::set_permissions(
        folder.join("gateway.tar"),
        fs::Permissions::from_mode(0o600),
    )?;
    fs::File::open(folder.join("gateway.tar"))?.sync_all()?;
    Ok(())
}

pub async fn restore(root: &Path, folder: &Path) -> Result<()> {
    let previous = selected(&fs::read_to_string(folder.join("previous"))?)?;
    let was_running = folder.join("running").is_file();
    if was_running {
        RecoveryFiles::for_engine(root, previous)?
            .repair(folder)
            .await?;
    }
    let desired = folder.join("desired");
    if desired.exists() {
        let target = selected(&fs::read_to_string(desired)?)?;
        // A stopped trial may still be enabled for the next boot.
        if target != previous && (was_running || running(target)) {
            stop(root, target, Some(folder)).await?;
        }
    }
    // disable --now can be interrupted between disabling boot activation and
    // stopping the process. enable --now also repairs this still-running case.
    if was_running {
        match previous {
            Engine::Caddy => {
                ensure!(
                    routes::exact_caddy_unit(),
                    crate::language::Msg("server.gateway.caddy_owner")
                );
                crate::caddy_probe::handover_grace(folder, true).await;
                output(
                    program("/usr/bin/systemctl").args(["enable", "--now", CADDY]),
                    40,
                    8192,
                )
                .await
                .map_err(|e| crate::language::Msg("server.gateway.caddy_restore").because(e))?;
            }
            Engine::Traefik => traefik::resume().await?,
            Engine::None => (),
        }
    }
    write_atomic(&root.join("gateway"), previous.as_str(), 0o600)?;
    if was_running {
        verify(root, previous, &routes::list(root)?, false).await?;
    }
    Ok(())
}
pub async fn confirm(root: &Path) -> Result<()> {
    let requested = selected(&fs::read_to_string(root.join("pending-network/desired"))?)?;
    verify(root, requested, &routes::list(root)?, true).await?;
    netchange::check_deadline(root)?;
    write_atomic(&root.join("gateway"), requested.as_str(), 0o600)?;
    Ok(())
}

pub(crate) async fn verify(root: &Path, engine: Engine, table: &Table, online: bool) -> Result<()> {
    if !active(table) {
        return Ok(());
    }
    ensure!(
        running(engine),
        crate::language::Msg("server.gateway.confirm_running")
    );
    match engine {
        Engine::Caddy => crate::caddy_probe::verify(table).await?,
        Engine::Traefik => traefik::verify().await?,
        Engine::None => bail!(crate::language::Msg("server.gateway.routes_present")),
    }
    if !online {
        return Ok(());
    }
    // Do not let many slow backends hold the deployment lock across the
    // autonomous rollback deadline. Borrowed futures are cancelled on drop.
    tokio::time::timeout(Duration::from_secs(30), verify_endpoints(root, table))
        .await
        .map_err(|e| crate::language::Msg("server.gateway.site_limit").because(e))?
}

pub(crate) async fn verify_panel(root: &Path, table: &Table) -> Result<()> {
    let (_, https) = routes::listener_ports()?;
    for r in table
        .values()
        .filter(|r| r.instance == "@panel" && r.enabled && !r.external && r.redirect_to.is_none())
    {
        verify_route(root, r, https).await?;
    }
    Ok(())
}

async fn verify_endpoints(root: &Path, table: &Table) -> Result<()> {
    let (_, https) = routes::listener_ports()?;
    let mut pending = FuturesUnordered::new();
    let shadows = crate::node_routes::shadows(table);
    // The full Traefik provider was verified above. Do not send an HTTP
    // probe to a raw port, to a not-yet-configured Xray, or to a user path.
    for route in table.values().filter(|r| {
        r.enabled && !r.external && r.editor.is_none() && !shadows.contains(r.host.as_str())
    }) {
        if pending.len() == 12 {
            pending.try_next().await?;
        }
        pending.push(verify_route(root, route, https));
    }
    while pending.try_next().await?.is_some() {}
    Ok(())
}

async fn verify_route(root: &Path, route: &Route, https: u16) -> Result<()> {
    if let Some(port) = route.host.strip_prefix(':') {
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port.parse::<u16>()?)),
        )
        .await??;
    } else if route.tcp {
        tokio::time::timeout(
            Duration::from_secs(2),
            tokio::net::TcpStream::connect(routes::upstream(&route.target)?),
        )
        .await??;
    } else {
        let name = &route.host;
        let mut client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(4))
            .resolve(name, SocketAddr::from((Ipv4Addr::LOCALHOST, https)));
        if name.ends_with(".test") {
            client = client.add_root_certificate(reqwest::Certificate::from_pem(
                tls::authority(root)?.as_bytes(),
            )?);
        } else if std::env::var_os("ARIVO_TRAEFIK_CA_SERVER").is_some()
            && let Some(file) = std::env::var_os("ARIVO_PROXY_CA_CERT")
        {
            client = client.add_root_certificate(reqwest::Certificate::from_pem(&fs::read(file)?)?);
        }
        let panel = route.instance == "@panel" && route.redirect_to.is_none();
        let path = if panel { "healthz" } else { "" };
        let res = client
            .build()?
            .head(format!("https://{name}:{https}/{path}"))
            .header("Host", name)
            .header("x-arivo-probe", "1")
            .send()
            .await
            .map_err(|e| {
                crate::language::Text {
                    key: "server.network.probe",
                    args: serde_json::json!({"name":name}),
                }
                .because(e)
            })?;
        ensure!(
            !res.status().is_server_error(),
            crate::language::Text {
                key: "server.checks.proxy",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
        if panel {
            ensure!(
                res.status().as_u16() == 200 && res.headers().contains_key("x-arivo-instance"),
                crate::language::Text {
                    key: "server.checks.panel",
                    args: serde_json::json!({"name": name.to_string()})
                }
            );
        }
        if route.redirect_to.is_some() {
            ensure!(
                res.status().as_u16() == 307,
                crate::language::Text {
                    key: "server.checks.redirect",
                    args: serde_json::json!({"name": name.to_string()})
                }
            );
        }
    }
    Ok(())
}

fn port_conflicts(all: &Table) -> Result<Vec<Text>> {
    if routes::managed_listener(all)? {
        return Ok(vec![]);
    }
    let (a, b) = routes::listener_ports()?;
    let mut listeners = vec![];
    for port in [a, b] {
        let owner = std::process::Command::new("/usr/bin/ss")
            .env_clear()
            .args(["-H", "-ltnp", "sport", "=", &format!(":{port}")])
            .output()
            .ok()
            .and_then(|v| {
                String::from_utf8_lossy(&v.stdout)
                    .split_once("((\"")
                    .and_then(|(_, v)| v.split('"').next())
                    .map(str::to_string)
            })
            .filter(|s| {
                s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            });
        if let Some(name) = owner {
            listeners.push(Text::literal(format!("TCP {port} · {name}")))
        }
    }
    if listeners.is_empty() {
        listeners.push(crate::language::Text {
            key: "server.network.foreign",
            args: serde_json::json!({"http":a.to_string(),"https":b.to_string()}),
        });
    }
    Ok(listeners)
}

fn plan(root: &Path, from: Engine, to: Engine, all: &Table) -> Result<Value> {
    routes::guard_start(root)?;
    let mut blockers: Vec<Text> = Vec::new();
    if from == to {
        blockers.push(Msg("server.network.selected").into());
    }
    if to != Engine::Traefik
        && (!crate::route_guard::load(root)?.is_empty()
            || all
                .values()
                .any(|r| r.editor.as_deref().is_some_and(|entry| entry.spec.enabled)))
    {
        blockers.push(Msg("server.node_routes.switch").into());
    }
    let mut sites = Vec::new();
    if from == Engine::None && to != Engine::None {
        for r in crate::runtime::reservations(root)? {
            if r.direct_public {
                blockers.push(crate::language::Text {
                    key: "server.network.direct",
                    args: serde_json::json!({"port":r.published.to_string(),"owner":r.owner}),
                });
            }
        }
    }
    for (key, r) in all {
        if key != &r.host {
            continue;
        } // disabled additional rules may remain stored
        let host = &r.host;
        if r.tcp && to != Engine::Traefik {
            blockers.push(crate::language::Text {
                key: "server.network.sni",
                args: serde_json::json!({"host":host}),
            })
        }
        if to == Engine::None || r.external {
            blockers.push(crate::language::Text {
                key: "server.network.address",
                args: serde_json::json!({"host":host,"instance":r.instance}),
            });
        }
        sites.push(host);
    }
    if !matches!(std::env::consts::ARCH, "aarch64" | "x86_64") {
        blockers.push(Msg("server.network.architecture").into());
    }
    if active(all) {
        if !running(from) {
            blockers.push(Msg("server.network.restore").into());
        }
        if !routes::managed_listener(all)? {
            blockers.extend(port_conflicts(all)?);
        }
        if crate::metrics::space(root)?.2 < 512 * 1024 * 1024 {
            blockers.push(Msg("server.network.space").into())
        }
        if all
            .values()
            .any(|r| r.enabled && !r.tcp && r.host.ends_with(".test"))
            && tls::authority(root).is_err()
        {
            blockers.push(Msg("server.network.authority").into())
        }
    }
    let certificates = if to != Engine::None {
        tls::preview(root, to, all, &mut blockers)
    } else {
        Vec::new()
    };
    let key = digest(serde_json::to_vec(&(
        &certificates,
        from,
        to,
        all,
        blockers
            .iter()
            .map(netchange::approval::bytes)
            .collect::<Result<Vec<_>>>()?,
        env!("CARGO_PKG_VERSION"),
    ))?);
    Ok(
        json!({"key":key,"engine":to,"from":from,"blockers":blockers.iter().map(Text::to_string).collect::<Vec<_>>(),"blockers_labels":blockers,"routes":sites,"certificates":certificates,
              "running":running(from),"local_ca":tls::authority(root).is_ok(),"restart":active(all)}),
    )
}

async fn switch(root: &Path, all: &Table, from: Engine, to: Engine, data: &Value) -> Result<Value> {
    ensure!(
        data["acknowledged"] == true,
        crate::language::Msg("server.gateway.confirm_switch")
    );
    let preview = plan(root, from, to, all)?;
    ensure!(
        preview["key"] == text(data, "key")?,
        crate::language::Msg("server.gateway.server_changed")
    );
    if !preview["blockers"].as_array().is_some_and(Vec::is_empty) {
        bail!(
            Text::from_server(&preview["blockers_labels"][0])
                .unwrap_or_else(|| Msg("server.gateway.server_changed").presentation())
        )
    }
    if active(all) {
        let certs = tls::select_certificates(root, to, all, true)?;
        match to {
            Engine::Caddy => {
                routes::provision(root).await?;
                crate::caddy_probe::candidate(root, all).await?;
            }
            Engine::Traefik => traefik::candidate(root, all, &certs).await?,
            Engine::None => bail!(crate::language::Msg("server.gateway.routes_active")),
        }
        verify(root, from, all, true)
            .await
            .map_err(|e| crate::language::Msg("server.gateway.site_failed").because(e))?;
    }
    let summary = crate::language::Text {
        key: "server.network.proxy",
        args: serde_json::json!({"before":from.as_str(),"after":to.as_str()}),
    };
    routes::guard_start(root)?;
    let mut pending = netchange::begin(root, "proxy", &summary).await?;
    write_atomic(&root.join("pending-network/desired"), to.as_str(), 0o600)?;
    let start = Instant::now();
    if active(all) {
        stop(root, from, Some(&root.join(netchange::STATE))).await?;
        apply(root, to, all).await?;
        verify(root, to, all, true).await?;
        netchange::check_deadline(root)?;
    }
    // A later request from a stale tab can fail for the same engine. Tie the
    // successful checks to the trial under the deployment lock, not to the
    // last request seen by the web process. Keep the original deadline.
    if let Some(id) = data["request_id"].as_str()
        && uuid::Uuid::try_parse(id).is_ok()
    {
        pending["verified_request"] = json!(id);
        write_atomic(
            &root.join(netchange::STATE).join("state.json"),
            serde_json::to_vec(&pending)?,
            0o600,
        )?;
    }
    Ok(
        json!({"pending":pending,"engine":to,"summary":summary.to_string(),"labels":{"summary":summary},"activation_ms":start.elapsed().as_millis() as u64}),
    )
}

pub async fn dispatch(root: &Path, op: &str, data: Value) -> Result<Value> {
    let selected_engine = engine(root)?;
    if op == "proxy-ca" {
        let ca = tls::authority(root)?;
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        let raw = CertificateDer::from_pem_slice(ca.as_bytes())
            .map_err(|e| crate::language::Msg("server.gateway.test_cert").because(e))?;
        return Ok(json!({"pem":ca,"sha256":digest(raw.as_ref()).to_ascii_uppercase()}));
    }
    if matches!(op, "route-save" | "route-check" | "route-delete") {
        return bindings::dispatch(root, op, &data).await;
    }
    if op.starts_with("traefik-") {
        ensure!(
            selected_engine == Engine::Traefik,
            Msg("server.node_routes.engine")
        );
        if matches!(op, "traefik-dashboard" | "traefik-dashboard-set") {
            return Box::pin(crate::dashboard::dispatch(root, op, &data)).await;
        }
        return Box::pin(crate::node_routes::dispatch(root, op, &data)).await;
    }
    let all = routes::list(root)?;
    match op {
        "proxy" => {
            let pending = netchange::pending(root)?;
            let trial = fs::read_to_string(root.join("pending-network/desired"))
                .ok()
                .and_then(|s| selected(&s).ok());
            let mode = trial.unwrap_or(selected_engine);
            let pinned = match mode {
                Engine::Caddy => Some(routes::CADDY_VERSION),
                Engine::Traefik => Some(traefik::VERSION),
                Engine::None => None,
            };
            let live = running(mode);
            let conflicts = if mode == Engine::None {
                vec![]
            } else {
                port_conflicts(&all)?
            };
            let regular=all.values().filter(|r|!bindings::custom(r) && r.editor.is_none()).map(|r| json!({"host":r.host,"owner":r.instance,"external":r.external,"running":r.enabled})).collect::<Vec<_>>();
            let warning = if active(&all) && !live {
                Some(Msg("server.network.stopped"))
            } else {
                None
            };
            Ok(
                json!({"engine":selected_engine,"trial":trial,"running":live,"version":version(mode).await,"pinned_version":pinned,
                "traefik_routes":selected_engine==Engine::Traefik,"dashboard":selected_engine==Engine::Traefik && crate::dashboard::enabled(root)?,
                "route_domains":bindings::route_domains(&all),
                "routes":bindings::describe(&all),"sites":regular,"conflicts":conflicts.iter().map(Text::to_string).collect::<Vec<_>>(),"conflicts_labels":conflicts,
                "local_ca":tls::authority(root).is_ok(),"warning":warning,"labels":{"warning":warning.map(Msg::presentation)},"pending":pending,"time":crate::now()}),
            )
        }
        "proxy-preview" | "proxy-apply" => {
            let next = selected(text(&data, "engine")?)?;
            if op == "proxy-preview" {
                plan(root, selected_engine, next, &all)
            } else {
                switch(root, &all, selected_engine, next, &data).await
            }
        }
        _ => bail!(crate::language::Msg("server.gateway.unknown_setting")),
    }
}

#[cfg(test)]
#[path = "../tests/cases/backup.rs"]
mod backup_tests;

#[cfg(test)]
mod language_tests {
    use super::*;
    #[tokio::test]
    async fn a_first_start_blocks_switches_even_while_the_saved_table_is_empty() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let table = Table::new();
        let marker = root.join(routes::REFRESH);
        let original = format!("start:{}\nbackup", "d".repeat(64));
        write_atomic(&marker, &original, 0o600)?;
        for to in [Engine::None, Engine::Caddy] {
            let failure = plan(root, Engine::Traefik, to, &table).unwrap_err();
            assert_eq!(
                crate::problem::detail(&failure).key,
                routes::START_PENDING.0
            );
            let request = json!({"acknowledged":true,"key":"stale"});
            let failure = switch(root, &table, Engine::Traefik, to, &request)
                .await
                .unwrap_err();
            assert_eq!(
                crate::problem::detail(&failure).key,
                routes::START_PENDING.0
            );
            assert!(!root.join(netchange::STATE).exists());
            assert_eq!(fs::read_to_string(&marker)?, original);
        }
        Ok(())
    }

    #[tokio::test]
    async fn proxy_mode_blockers_keep_the_original_review_token() -> Result<()> {
        let home = tempfile::tempdir()?;
        let routes = Table::new();
        let mut original = vec!["Этот режим уже выбран"];
        if !matches!(std::env::consts::ARCH, "aarch64" | "x86_64") {
            original.push("Узлу нужен Linux x86_64 или ARM64");
        }
        let key = digest(serde_json::to_vec(&(
            Vec::<Value>::new(),
            Engine::None,
            Engine::None,
            &routes,
            original,
            env!("CARGO_PKG_VERSION"),
        ))?);
        for (tag, expected) in [
            ("en", "already selected"),
            ("ru", "уже выбран"),
            ("de", "bereits ausgewählt"),
        ] {
            let language = crate::language::resolve("panel", tag);
            let plan = language
                .scope(async { plan(home.path(), Engine::None, Engine::None, &routes) })
                .await?;
            assert_eq!(plan["key"], key);
            assert!(plan["blockers"][0].as_str().unwrap().contains(expected));
            let result = language
                .scope(switch(
                    home.path(),
                    &routes,
                    Engine::None,
                    Engine::None,
                    &json!({"key":key,"acknowledged":true}),
                ))
                .await
                .unwrap_err();
            assert_eq!(
                crate::problem::presentation(&result).unwrap().key,
                "server.network.selected"
            );
            assert!(!home.path().join(netchange::STATE).exists());
        }
        Ok(())
    }
}
