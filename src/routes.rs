//! Caddy is provisioned on demand. Existing listeners and proxy configuration
//! are never overwritten. Only server-derived socket addresses reach Caddy.
use crate::{
    broker::{output, program},
    deploy::Deployment,
    util::{hostname, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
};

#[path = "firewall.rs"]
pub(crate) mod firewall;
pub(crate) const REFRESH: &str = "refresh-traefik-routes";
// rc.2 checks only presence. Current discovery can distinguish a binary
// change from an interrupted route edit, which requires full publication.
const DASHBOARD_MARKER: &[u8] = b"dashboard";
const START_MARKER: &[u8] = b"start:";
const START_HEADER: usize = START_MARKER.len() + 64;
const START_LIMIT: u64 = 48 * 1024 * 1024;
pub(crate) const START_PENDING: crate::language::Msg =
    crate::language::Msg("server.node_routes.recover_start");

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Route {
    pub host: String,
    pub instance: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_to: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub paths: BTreeMap<String, String>,
    pub external: bool,
    pub enabled: bool,
    #[serde(default)]
    pub tcp: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) editor: Option<Box<crate::node_routes::Rule>>,
}
pub async fn panel(
    root: &Path,
    active: &[String],
    pending: &str,
    redirect_aliases: bool,
) -> Result<Value> {
    ensure!(
        active.len() + usize::from(!pending.is_empty()) <= crate::catalog::MAX_DOMAINS,
        crate::language::Msg("server.gateway.panel_domains")
    );
    let _guard = crate::runtime::lock(root)?;
    if !active.is_empty() || !pending.is_empty() {
        crate::gateway::required(root)?;
    }
    let mut all = list(root)?;
    let config = fs::read_to_string("/etc/arivo/panel.env")?;
    let port = config
        .lines()
        .find_map(|s| s.strip_prefix("ARIVO_INTERNAL_PORT="))
        .or_else(|| {
            config
                .lines()
                .find_map(|s| s.strip_prefix("ARIVO_LISTEN=127.0.0.1:"))
        })
        .ok_or(crate::language::Msg("server.gateway.local_address"))?
        .parse::<u16>()?;
    let occupied = !managed_listener(&all)?;
    all.retain(|_, r| r.instance != "@panel");
    crate::node_routes::panel_changed(&mut all, active.first());
    ensure!(
        !redirect_aliases || (!occupied && active.len() > 1),
        crate::language::Msg("server.gateway.external_redirect")
    );
    for name in active
        .iter()
        .map(String::as_str)
        .chain((!pending.is_empty()).then_some(pending))
    {
        hostname(name)?;
        crate::bindings::conflicts(&all, name, "@panel")?;
        all.insert(
            name.to_string(),
            Route {
                host: name.to_string(),
                instance: "@panel".into(),
                target: format!("127.0.0.1:{port}"),
                redirect_to: active
                    .first()
                    .filter(|first| redirect_aliases && name != pending && name != first.as_str())
                    .cloned(),
                paths: BTreeMap::new(),
                tcp: false,
                binding_port: None,
                editor: None,
                enabled: true,
                external: occupied,
            },
        );
    }
    apply(root, &all).await?;
    write_atomic(&root.join("routes.json"), serde_json::to_vec(&all)?, 0o600)?;
    firewall::prune(Path::new("/etc/arivo"), &all).await;
    Ok(json!({"external":occupied}))
}
pub(crate) fn list(root: &Path) -> Result<BTreeMap<String, Route>> {
    let p = root.join("routes.json");
    if p.exists() {
        Ok(serde_json::from_slice(&fs::read(p)?)?)
    } else {
        Ok(BTreeMap::new())
    }
}
pub fn routes(root: &Path) -> Result<Value> {
    Ok(json!(
        list(root)?
            .into_values()
            .filter(|r| !r.instance.starts_with('@') && !r.host.starts_with(':'))
            .collect::<Vec<_>>()
    ))
}
pub(crate) fn upstream(target: &str) -> Result<SocketAddr> {
    let addr = target.parse::<SocketAddr>()?;
    ensure!(
        addr.port() != 0
            && (addr.ip().is_loopback()
                || matches!(addr.ip(),std::net::IpAddr::V4(v) if v.is_private())),
        crate::language::Msg("server.gateway.project_address")
    );
    Ok(addr)
}
pub(crate) fn has_sites(all: &BTreeMap<String, Route>) -> bool {
    all.values()
        .any(|r| r.enabled && !r.external && !r.host.starts_with(':'))
}
pub(crate) fn check_port(port: u16) -> Result<()> {
    let (http, https) = listener_ports()?;
    ensure!(
        port >= 1024 && port != http && port != https && !matches!(port, 28731 | 28732),
        crate::language::Text {
            key: "server.checks.reserved",
            args: serde_json::json!({"port": port.to_string()})
        }
    );
    Ok(())
}
/// Check before stopping the old workload. Disabled routes reserve their port
/// for the next start, just like domains on stopped instances.
pub fn check_publication(root: &Path, id: &str, port: u16) -> Result<()> {
    if port == 0 {
        return Ok(());
    }
    check_port(port)?;
    let table = list(root)?;
    crate::node_routes::check_port(&table, port, "tcp")?;
    if let Some(route) = table.get(&format!(":{port}")) {
        ensure!(
            route.instance == id,
            crate::language::Text {
                key: "server.checks.assigned",
                args: serde_json::json!({"port": port.to_string()})
            }
        );
        if route.enabled && crate::gateway::running(crate::gateway::engine(root)?) {
            return Ok(());
        }
    }
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).map_err(|e| {
        crate::language::Text {
            key: "server.checks.public_busy",
            args: json!({"port":port.to_string()}),
        }
        .because(e)
    })?;
    Ok(())
}
fn check_direct(
    all: &[crate::runtime::Reservation],
    id: &str,
    local: u16,
    public: u16,
) -> Result<()> {
    let bindings = [
        (local, Ipv4Addr::LOCALHOST),
        (public, Ipv4Addr::UNSPECIFIED),
    ];
    for (port, addr) in bindings {
        if port == 0 || (addr.is_loopback() && port == public) {
            continue;
        }
        check_port(port)?;
        ensure!(
            !matches!(port, 8731..=8733),
            crate::language::Text {
                key: "server.checks.arivo",
                args: serde_json::json!({"port": port.to_string()})
            }
        );
        let mut own = false;
        for r in all {
            if r.host == port
                || r.published == port
                || r.ports
                    .iter()
                    .any(|p| p.protocol == crate::deploy::Protocol::Tcp && p.host == port)
            {
                ensure!(
                    r.owner == id,
                    crate::language::Text {
                        key: "server.checks.used",
                        args: serde_json::json!({"port": port.to_string(),"instance": r.owner.to_string()})
                    }
                );
                own = r.running;
            }
        }
        if !own {
            TcpListener::bind((addr, port)).map_err(|e| {
                crate::language::Text {
                    key: "server.checks.busy",
                    args: json!({"port":port.to_string()}),
                }
                .because(e)
            })?;
        }
    }
    Ok(())
}
fn check_container_ports(
    reservations: &[crate::runtime::Reservation],
    config: &crate::deploy::Config,
) -> Result<()> {
    use crate::deploy::Protocol;
    let id = config.id();
    for r in reservations {
        if r.owner != id {
            ensure!(
                !r.ports.iter().any(|p| p.protocol == Protocol::Tcp
                    && (config.publish == p.host || config.host_port() == p.host)),
                crate::language::Text {
                    key: "server.checks.tcp",
                    args: serde_json::json!({"instance": r.owner.to_string()})
                }
            );
        }
    }
    for port in &config.ports {
        let host = port.host;
        if port.protocol == Protocol::Tcp {
            check_port(host)?;
        }
        let mut own = false;
        for r in reservations {
            let bound = r
                .ports
                .iter()
                .any(|p| p.host == host && p.protocol == port.protocol)
                || (port.protocol == Protocol::Tcp && (r.host == host || r.published == host));
            if bound {
                ensure!(
                    r.owner == id,
                    crate::language::Text {
                        key: "server.checks.used",
                        args: serde_json::json!({"port": host.to_string(),"instance": r.owner.to_string()})
                    }
                );
                own = r.running;
            }
        }
        if !own {
            let addr = (port.address(), host);
            match port.protocol {
                Protocol::Tcp => TcpListener::bind(addr).map(drop),
                Protocol::Udp => std::net::UdpSocket::bind(addr).map(drop),
            }
            .map_err(|e| {
                crate::language::Text {
                    key: "server.checks.busy",
                    args: json!({"port":host.to_string()}),
                }
                .because(e)
            })?;
        }
    }
    Ok(())
}
/// Reserve names for stopped apps and pending panel sign-ins before touching
/// the current release. A failed edit must not interrupt the old workload.
pub fn check_addresses(root: &Path, config: &crate::deploy::Config) -> Result<()> {
    check_reservations(root, config, false)
}

pub(crate) async fn check_recovered(
    root: &Path,
    item: &Deployment,
    observed: &crate::containers::recovery::Observation,
) -> Result<()> {
    ensure!(
        observed.complete,
        crate::language::Msg("server.gateway.containers")
    );
    observed.verify_ports(item).await?;
    check_reservations(root, &item.config, true)
}

fn check_reservations(root: &Path, config: &crate::deploy::Config, recovered: bool) -> Result<()> {
    let id = config.id();
    let mut reservations =
        if config.ports.is_empty() && config.publish == 0 && config.host_port() == 0 {
            vec![]
        } else {
            crate::runtime::reservations(root)?
        };
    if recovered && let Some(own) = reservations.iter_mut().find(|r| r.owner == id) {
        // active.json still records a pending launch, so the persisted
        // running flag may be false. Do not edit it until the final inspect.
        ensure!(
            own.method == config.method
                && own.host == config.host_port()
                && own.published == config.publish
                && own.direct_public == config.direct_public
                && own.ports == config.ports
                && own.dns == config.dns,
            crate::language::Msg("server.gateway.instance_bindings")
        );
        own.running = true;
    }
    check_container_ports(&reservations, config)?;
    if !config.ports.is_empty() || config.host_port() != 0 {
        let table = list(root)?;
        for p in &config.ports {
            crate::node_routes::check_port(
                &table,
                p.host,
                if p.protocol == crate::deploy::Protocol::Tcp {
                    "tcp"
                } else {
                    "udp"
                },
            )?;
        }
        crate::node_routes::check_port(&table, config.host_port(), "tcp")?;
    }
    crate::network_templates::check_binding(config, &reservations)?;
    if crate::gateway::engine(root)? == crate::gateway::Engine::None {
        ensure!(
            config.domains.is_empty() && (config.publish == 0 || config.direct_public),
            crate::language::Msg("server.gateway.domain_engine")
        );
        if config.host_port() == 0 && config.publish == 0 {
            return Ok(());
        }
        return check_direct(&reservations, &id, config.host_port(), config.publish);
    }
    if config.bind != 0 && !config.template.is_empty() {
        check_direct(&reservations, &id, config.bind, 0)?;
    }
    ensure!(
        !config.direct_public,
        crate::language::Msg("server.gateway.stop_direct")
    );
    check_publication(root, &id, config.publish)?;
    if !config.domains.is_empty() {
        crate::gateway::required(root)?;
        let routes = list(root)?;
        for host in &config.domains {
            crate::bindings::conflicts(&routes, host, &id)?;
        }
        ensure!(
            !config.redirect_aliases || managed_listener(&routes)?,
            crate::language::Msg("server.gateway.external_redirect")
        );
        check_app_matches(config, routes)?;
    }
    Ok(())
}

// Use the proposed paths and redirects during preview and again under
// deployment.lock before stopping the old release. Only matches are known
// here. Backend addresses are resolved after startup.
pub(crate) fn check_app_matches(
    config: &crate::deploy::Config,
    mut routes: BTreeMap<String, Route>,
) -> Result<()> {
    if !routes.values().any(|r| {
        r.editor.as_deref().is_some_and(|rule| rule.spec.enabled)
            && config.domains.contains(&r.host)
    }) {
        return Ok(());
    }
    for host in &config.domains {
        routes.insert(host.clone(), app_route(config, host, false));
    }
    crate::node_routes::validate(&routes)
}

pub fn port_status(
    root: &Path,
    id: &str,
    port: u16,
    preferred: u16,
    reserved: &[u16],
) -> Result<Value> {
    let all = crate::runtime::reservations(root)?;
    let direct = (crate::gateway::engine(root)? == crate::gateway::Engine::None).then_some(&all);
    // A stored config may predate the mode switch. Only a separate proxy
    // needs a different socket than the instance's own loopback listener.
    let own_local = if direct.is_none() && !id.is_empty() {
        crate::runtime::active(root, id)
            .ok()
            .map(|d| d.config.host_port())
    } else {
        None
    };
    let probe = |candidate: u16| -> Result<()> {
        ensure!(
            candidate >= 1024,
            crate::language::Msg("server.gateway.external_port")
        );
        ensure!(
            !reserved.contains(&candidate)
                && own_local != Some(candidate)
                && !all.iter().any(|r| r
                    .ports
                    .iter()
                    .any(|p| p.protocol == crate::deploy::Protocol::Tcp && p.host == candidate)),
            crate::language::Text {
                key: "server.checks.configured",
                args: serde_json::json!({"port": candidate.to_string()})
            }
        );
        match &direct {
            Some(reserved) => check_direct(reserved, id, 0, candidate),
            None => check_publication(root, id, candidate),
        }
    };
    match probe(port) {
        Ok(()) => Ok(json!({"available":true,"port":port})),
        Err(error) => {
            let suggestion = [preferred, 8080, 8081, 8082, 8888, 18080, 18081, 18888]
                .into_iter()
                .find(|&p| p != port && !matches!(p, 8731 | 8732) && probe(p).is_ok());
            Ok(
                json!({"available":false,"port":port,"message":error.to_string(),"presentation":crate::problem::presentation(&error),"suggestion":suggestion}),
            )
        }
    }
}

pub(crate) fn render(all: &BTreeMap<String, Route>) -> Result<String> {
    let (http, https) = listener_ports()?;
    let mut body = format!(
        "{{\n  admin unix//run/arivo-caddy/admin.sock\n  persist_config off\n  http_port {http}\n  https_port {https}\n}}\n"
    );
    for r in all.values().filter(|r| !r.external && r.enabled) {
        ensure!(
            !r.tcp,
            crate::language::Text {
                key: "server.checks.sni",
                args: serde_json::json!({"host": r.host.to_string()})
            }
        );
        let addr = upstream(&r.target)?;
        if let Some(number) = r.host.strip_prefix(':') {
            let port = number.parse::<u16>()?;
            check_port(port)?;
            ensure!(
                r.instance != "@panel" && port.to_string() == number,
                crate::language::Msg("server.gateway.http_address")
            );
            body.push_str(&format!("\nhttp://:{port} {{\n"));
        } else {
            hostname(&r.host)?;
            body.push_str(&format!("\n{} {{\n", r.host));
            if r.host.ends_with(".test") {
                body.push_str("  tls internal\n");
            }
        }
        if let Some(primary) = &r.redirect_to {
            hostname(primary)?;
            ensure!(
                !r.host.starts_with(':')
                    && primary != &r.host
                    && all.get(primary).is_some_and(|p| p.instance == r.instance
                        && p.enabled
                        && !p.external
                        && p.redirect_to.is_none()),
                crate::language::Msg("server.gateway.primary")
            );
            // Do not forward authentication requests made by a stale panel tab.
            if r.instance == "@panel" {
                body.push_str("  @navigation method GET HEAD\n");
                body.push_str(&format!(
                    "  redir @navigation https://{primary}{{uri}} 307\n  respond 405\n"
                ));
            } else {
                body.push_str(&format!("  redir https://{primary}{{uri}} 307\n"));
            }
            body.push_str("}\n");
            continue;
        }
        // Browsers scope cookies by host, not port. Never pass the panel's
        // session cookie to an app sharing the same IP or hostname.
        if r.instance != "@panel" {
            body.push_str("  request_header Cookie \"(^|; *)arivo_[0-9a-f]+=[^;]*\" \"\"\n");
        }
        if r.paths.is_empty() {
            body.push_str(&format!("  reverse_proxy {addr}\n"));
        } else {
            // A segment match protects /apix and preserves the original URI.
            // Longer prefixes take precedence over their parents.
            let mut paths = r.paths.iter().collect::<Vec<_>>();
            paths.sort_by_key(|(prefix, _)| std::cmp::Reverse(prefix.len()));
            body.push_str("  route {\n");
            for (i, (prefix, target)) in paths.into_iter().enumerate() {
                crate::deploy::validate_prefix(prefix)?;
                let target = upstream(target)?;
                body.push_str(&format!(
                    "    @path{i} path {prefix} {prefix}/*\n    reverse_proxy @path{i} {target}\n"
                ));
            }
            body.push_str(&format!("    reverse_proxy {addr}\n  }}\n"));
        }
        body.push_str("}\n");
    }
    Ok(body)
}
pub(crate) const PROXY: &str = "/usr/local/lib/arivo/caddy";
pub(crate) const CADDY_VERSION: &str = "2.11.9";
pub(crate) const FILE: &str = "/etc/arivo-caddy/Caddyfile";
pub(crate) const UNIT: &str = "/etc/systemd/system/arivo-caddy.service";
const UNIT_TEXT:&str="[Unit]
Description=Arivo managed HTTPS gateway
Wants=network-online.target
After=network-online.target docker.service
[Service]
Type=notify
ExecStart=/usr/local/lib/arivo/caddy run --config /etc/arivo-caddy/Caddyfile --adapter caddyfile
ExecReload=/usr/local/lib/arivo/caddy reload --config /etc/arivo-caddy/Caddyfile --adapter caddyfile --address unix//run/arivo-caddy/admin.sock
DynamicUser=yes
BindReadOnlyPaths=-/var/lib/arivo-executor/served:/run/arivo-shared-tls
StateDirectory=arivo-caddy
RuntimeDirectory=arivo-caddy
RuntimeDirectoryMode=0700
Environment=HOME=/var/lib/arivo-caddy
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
Restart=on-failure
UMask=0077
[Install]
WantedBy=multi-user.target
";

fn known_caddy_unit(s: &str) -> bool {
    // Managed 0.2 installations predate the read-only certificate mount.
    s == UNIT_TEXT
        || s == UNIT_TEXT.replace(
            "BindReadOnlyPaths=-/var/lib/arivo-executor/served:/run/arivo-shared-tls\n",
            "",
        )
}

pub(crate) fn exact_caddy_unit() -> bool {
    trusted_file(Path::new(UNIT)).unwrap_or_default()
        && fs::read_to_string(UNIT).is_ok_and(|s| known_caddy_unit(&s))
}

pub(crate) fn file_hash(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut sha = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(data_encoding::HEXLOWER.encode(&sha.finalize()))
}

// Configurations and binaries live in fixed, privileged directories. Reject
// redirected parents and dangling links even when the expected file is absent.
pub(crate) fn trusted_file(path: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let parent = path
        .parent()
        .ok_or(crate::language::Msg("server.request.proxy_dir"))?;
    let dir = parent.symlink_metadata()?;
    // SAFETY: geteuid has no arguments. The installing executor runs as root.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        dir.is_dir()
            && dir.uid() == uid
            && dir.mode() & 0o022 == 0
            && parent.canonicalize()? == parent,
        crate::language::Text {
            key: "server.checks.folder",
            args: serde_json::json!({"path": (parent.display()).to_string()})
        }
    );
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.uid() == uid && meta.mode() & 0o022 == 0,
        crate::language::Text {
            key: "server.checks.untrusted",
            args: serde_json::json!({"path": (path.display()).to_string()})
        }
    );
    Ok(true)
}

fn binary_stamp(path: &Path) -> Result<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file(),
        crate::language::Msg("server.gateway.check_file")
    );
    Ok(serde_json::to_vec(&(
        meta.dev(),
        meta.ino(),
        file_hash(path)?,
    ))?)
}

// A candidate may never get as far as creating a unit. Record precisely the
// inode we publish, before linking it into place without replacing another file.
pub(crate) fn publish_binary(root: &Path, source: &Path, path: &Path) -> Result<()> {
    ensure!(
        trusted_file(source)? && !trusted_file(path)?,
        crate::language::Msg("server.gateway.proxy_file")
    );
    let receipt = root.join(format!(
        "{}.installed",
        path.file_name()
            .ok_or(crate::language::Msg("server.network.name"))?
            .to_string_lossy()
    ));
    write_atomic(&receipt, binary_stamp(source)?, 0o600)?;
    fs::hard_link(source, path)?;
    fs::File::open(
        path.parent()
            .ok_or(crate::language::Msg("server.request.proxy_dir"))?,
    )?
    .sync_all()?;
    Ok(())
}

pub(crate) fn recorded_binary(root: &Path, path: &Path) -> Result<bool> {
    let receipt = root.join(format!(
        "{}.installed",
        path.file_name()
            .ok_or(crate::language::Msg("server.network.name"))?
            .to_string_lossy()
    ));
    Ok(trusted_file(&receipt)?
        && trusted_file(path)?
        && crate::runtime::read_limited(&receipt, 256)? == binary_stamp(path)?)
}

pub(crate) async fn provision(root: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dest = Path::new(PROXY);
    if dest.try_exists()? || dest.is_symlink() {
        ensure!(
            trusted_file(dest)? && (exact_caddy_unit() || recorded_binary(root, dest)?),
            crate::language::Msg("server.gateway.foreign_caddy")
        );
        return Ok(());
    }
    let (arch, checksum) = match std::env::consts::ARCH {
        "x86_64" => (
            "amd64",
            "5b8cb7faf8726a2028ad96a66e54e6e81e8f361bc6175e5d22bbd997cc5177fb",
        ),
        "aarch64" => (
            "arm64",
            "5e377cff994fc9362a6fcf695c53f226cfca3a3ef85bd3a3687cf252d6310165",
        ),
        _ => bail!(crate::language::Msg("server.gateway.caddy_arch")),
    };
    let archive = root.join("caddy.tar.gz");
    if !archive.exists() {
        let url = format!(
            "https://github.com/caddyserver/caddy/releases/download/v{CADDY_VERSION}/caddy_{CADDY_VERSION}_linux_{arch}.tar.gz"
        );
        let tmp = root.join("caddy.part");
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
                    "67108864",
                    "-o",
                ])
                .arg(&tmp)
                .arg(url),
            120,
            1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.gateway.caddy_fetch").because(e))?;
        fs::rename(tmp, &archive)?;
    }
    if file_hash(&archive)? != checksum {
        fs::remove_file(&archive)?;
        bail!(crate::language::Msg("server.gateway.caddy_checksum"))
    }
    let dir = Path::new(PROXY).parent().unwrap();
    if !dir.try_exists()? {
        fs::create_dir(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    }
    ensure!(
        !trusted_file(dest)?,
        crate::language::Msg("server.gateway.caddy_exists")
    );
    let tmp = tempfile::Builder::new().prefix("proxy-").tempdir_in(dir)?;
    output(
        program("/usr/bin/tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(tmp.path())
            .args(["--no-same-owner", "--", "caddy"]),
        40,
        1024,
    )
    .await?;
    let binary = tmp.path().join("caddy");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    publish_binary(root, &binary, dest)?;
    fs::remove_file(archive)?;
    Ok(())
}
// Local listen ports can differ from public ports behind a forwarding device.
// Only the administrator of the socket-activated service can override them.
pub(crate) fn listener_ports() -> Result<(u16, u16)> {
    // Recovery, timer and removal commands do not run in the broker's
    // environment. Reuse the validated listener pair on this installation.
    if std::env::var_os("ARIVO_PROXY_HTTP_PORT").is_none()
        && std::env::var_os("ARIVO_PROXY_HTTPS_PORT").is_none()
    {
        let state = Path::new(crate::gateway::ROOT);
        if let Ok(raw) = fs::read(state.join("pending-network/ports"))
            && let Ok((http, https)) = serde_json::from_slice::<(u16, u16)>(&raw)
            && http > 0
            && https > 0
            && http != https
        {
            return Ok((http, https));
        }
        if owned_unit()
            && let Ok(config) = fs::read_to_string(FILE)
            && let Some((head, _)) = config.split_once("\n}\n")
        {
            let value = |key: &str| {
                head.lines()
                    .find_map(|s| s.trim().strip_prefix(key)?.parse::<u16>().ok())
            };
            if let (Some(http), Some(https)) = (value("http_port "), value("https_port "))
                && http > 0
                && https > 0
                && http != https
            {
                return Ok((http, https));
            }
        }
    }
    let read = |name: &str, default: u16| -> Result<u16> {
        Ok(match std::env::var(name) {
            Ok(s) => s.parse()?,
            Err(_) => default,
        })
    };
    let http = read("ARIVO_PROXY_HTTP_PORT", 80)?;
    let https = read("ARIVO_PROXY_HTTPS_PORT", 443)?;
    ensure!(
        http > 0 && https > 0 && http != https,
        crate::language::Msg("server.gateway.proxy_ports")
    );
    Ok((http, https))
}
pub fn owned_unit() -> bool {
    fs::read_to_string(UNIT).is_ok_and(|s| s.starts_with("[Unit]\nDescription=Arivo managed"))
}
pub(crate) fn managed_listener(all: &BTreeMap<String, Route>) -> Result<bool> {
    if all.values().any(|r| r.external && !r.host.starts_with(':')) {
        return Ok(false);
    }
    if has_sites(all)
        && (crate::gateway::running(crate::gateway::Engine::Caddy)
            || crate::gateway::running(crate::gateway::Engine::Traefik))
    {
        return Ok(true);
    }
    let (http, https) = listener_ports()?;
    for port in [http, https] {
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
            Ok(listener) => drop(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Ok(false),
            Err(e) => return Err(crate::language::Msg("server.gateway.proxy_port").because(e)),
        }
    }
    Ok(true)
}
/// Keep app-only proxy routes alive after the panel is gone. Preserve the
/// existing listener configuration even if the CLI has no broker overrides.
pub async fn preserve_apps(root: &Path) -> Result<bool> {
    let mut routes = list(root)?;
    let original_count = routes.len();
    // The local guard and authenticated dashboard are removed with Arivo.
    // Retain ordinary app routes, never leave a route to an unguarded socket.
    routes.retain(|_, r| {
        r.instance != "@panel" && r.editor.as_deref().is_none_or(|rule| rule.app_only())
    });
    let save = || {
        write_atomic(
            &root.join("routes.json"),
            serde_json::to_vec(&routes)?,
            0o600,
        )
    };
    if !routes.values().any(|r| !r.external && r.enabled) {
        // Stopped or private apps still retain routes.json across reinstall.
        // Forget panel and relay destinations before their units are removed.
        if routes.len() != original_count {
            save()?;
        }
        return Ok(false);
    }
    let engine = crate::gateway::engine(root)?;
    if engine == crate::gateway::Engine::Traefik {
        if crate::dashboard::enabled(root)? {
            write_atomic(&root.join("traefik-dashboard"), b"0", 0o600)?;
        }
        crate::gateway::apply(root, engine, &routes).await?;
        save()?;
        return Ok(true);
    }
    let path = Path::new(FILE);
    let old = fs::read_to_string(path)?;
    let (header, _) = old
        .split_once("\n}\n")
        .ok_or(crate::language::Msg("server.gateway.caddy_config"))?;
    ensure!(
        header.contains("admin unix//run/arivo-caddy/admin.sock"),
        crate::language::Msg("server.gateway.foreign_caddy")
    );
    let rendered = rendered(
        &routes,
        &crate::gateway_tls::certificates(root, engine, &routes)?,
    )?;
    let (_, sites) = rendered
        .split_once("\n}\n")
        .ok_or(crate::language::Msg("server.gateway.site_config"))?;
    let conf = format!("{header}\n}}\n{sites}");
    if conf != old {
        write_atomic(path, &conf, 0o644)?;
        if let Err(e) = output(
            program("/usr/bin/systemctl").args(["reload", "arivo-caddy.service"]),
            25,
            8192,
        )
        .await
        {
            write_atomic(path, old, 0o644)?;
            return Err(crate::language::Msg("server.gateway.save_routes").because(e));
        }
    }
    save()?;
    Ok(true)
}

pub(crate) async fn apply(root: &Path, all: &BTreeMap<String, Route>) -> Result<()> {
    #[cfg(test)]
    if let Ok(result) = crate::runtime::lifecycle_tests::SANDBOX.try_with(|dir| {
        assert_eq!(dir, root);
        crate::runtime::lifecycle_tests::publish(root, all)
    }) {
        return result;
    }
    crate::gateway::apply(root, crate::gateway::engine(root)?, all).await
}

fn rendered(all: &BTreeMap<String, Route>, certs: &crate::traefik::Certificates) -> Result<String> {
    let mut conf = render(all)?;
    for (name, (cert, key)) in certs {
        let crt = cert.file_name().unwrap().to_string_lossy();
        let private = key.file_name().unwrap().to_string_lossy();
        let heading = format!("\n{name} {{\n");
        let from = if name.ends_with(".test") {
            format!("{heading}  tls internal\n")
        } else {
            heading.clone()
        };
        ensure!(
            conf.contains(&from),
            crate::language::Msg("server.gateway.cert_route")
        );
        conf = conf.replacen(
            &from,
            &format!(
                "{heading}  tls /run/arivo-shared-tls/{crt} /run/arivo-shared-tls/{private}\n"
            ),
            1,
        );
        if !name.ends_with(".test") {
            let root = crate::gateway_tls::TRANSFER_WEBROOT;
            conf.push_str(&format!("\nhttp://{name} {{\n  handle_path /.well-known/acme-challenge/* {{\n    root * {root}\n    file_server\n  }}\n  handle {{\n    redir https://{name}{{uri}} 308\n  }}\n}}\n"));
        }
    }
    Ok(conf)
}

pub(crate) async fn apply_caddy(
    root: &Path,
    all: &BTreeMap<String, Route>,
    certs: &crate::traefik::Certificates,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !all.values().any(|r| r.enabled && !r.external) {
        if owned_unit() {
            crate::gateway::units::stop_caddy().await?;
        }
        return Ok(());
    }
    let mut conf = rendered(all, certs)?;
    if crate::requests::proxy::enabled(root) && !root.join("kept-apps").exists() {
        crate::requests::proxy::caddy(
            &mut conf,
            all,
            crate::requests::proxy::agents(root),
            crate::requests::proxy::headers(root),
        );
    }
    if has_sites(all)
        && let Ok(env) = fs::read_to_string("/etc/arivo/panel.env")
        && let Some(s) = env
            .lines()
            .find_map(|line| line.strip_prefix("ARIVO_ORIGIN="))
        && let Ok(url) = url::Url::parse(s)
        && let Some(name) = url.host_str()
        && name
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok()
    {
        conf.push_str(&format!("\nhttp://{name} {{\n  handle_path /.well-known/acme-challenge/* {{\n    root * /run/arivo-challenges\n    file_server\n  }}\n  respond 404\n}}\n"));
    }
    provision(root).await?;
    let path = Path::new(FILE);
    fs::create_dir_all(path.parent().unwrap())?;
    trusted_file(path)?;
    fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o755))?;
    let previous = list(root)?;
    replace_caddy(
        path,
        Path::new(UNIT),
        &conf,
        !certs.is_empty(),
        async |restoring| crate::caddy_probe::verify(if restoring { &previous } else { all }).await,
    )
    .await
}

async fn replace_caddy(
    path: &Path,
    unit: &Path,
    conf: &str,
    certificates: bool,
    verify: impl AsyncFn(bool) -> Result<()>,
) -> Result<()> {
    use crate::gateway::{CADDY, units};
    let old = trusted_file(path)?.then(|| fs::read(path)).transpose()?;
    let previous = trusted_file(unit)?
        .then(|| fs::read_to_string(unit))
        .transpose()?;
    ensure!(
        previous.as_deref().is_none_or(known_caddy_unit) && (old.is_none() || previous.is_some()),
        crate::language::Msg("server.gateway.foreign_caddyfile")
    );
    let before = if previous.is_some() {
        units::caddy()
            .await
            .map_err(|e| crate::language::Msg("server.gateway.caddy_current").because(e))?
    } else {
        units::State::default()
    };
    ensure!(
        !before.active || old.is_some(),
        crate::language::Msg("server.gateway.running_config")
    );
    let update_unit = certificates
        && previous
            .as_ref()
            .is_some_and(|s| !s.contains("BindReadOnlyPaths="));
    if old.as_deref() == Some(conf.as_bytes()) && before.ready() && !update_unit {
        return verify(false).await;
    }

    let result = async {
        write_atomic(path, conf, 0o644)?;
        if previous.is_none() || update_unit {
            write_atomic(unit, UNIT_TEXT, 0o644)?;
        }
        if previous.is_none() || update_unit || before.stale {
            units::control(&["daemon-reload"]).await?;
        }
        units::control(&["enable", CADDY]).await?;
        units::control(&[
            if update_unit {
                "restart"
            } else {
                "reload-or-restart"
            },
            CADDY,
        ])
        .await
        .map_err(|e| crate::language::Msg("server.gateway.apply_caddy").because(e))?;
        ensure!(
            units::caddy().await?.ready(),
            crate::language::Msg("server.gateway.caddy_boot")
        );
        verify(false).await
    }
    .await;
    let Err(failure) = result else { return Ok(()) };
    let rollback = async {
        // The last unpublished site's file can still exist after disable.
        // Never start it just because a replacement failed its probe.
        let installed = trusted_file(unit)?;
        if !before.active && installed {
            ensure!(
                known_caddy_unit(&fs::read_to_string(unit)?),
                crate::language::Msg("server.gateway.caddy_service")
            );
            units::stop_caddy().await?;
        }
        if let Some(data) = old {
            write_atomic(path, data, 0o644)?;
        } else if trusted_file(path)? {
            fs::remove_file(path)?;
        }
        let Some(prior) = previous else {
            if installed {
                fs::remove_file(unit)?;
                units::control(&["daemon-reload"]).await?;
            }
            return Ok(());
        };
        if update_unit {
            write_atomic(unit, prior, 0o644)?;
            units::control(&["daemon-reload"]).await?;
        }
        units::control(&[if before.enabled { "enable" } else { "disable" }, CADDY]).await?;
        if before.active {
            units::control(&[
                if update_unit {
                    "restart"
                } else {
                    "reload-or-restart"
                },
                CADDY,
            ])
            .await?;
            verify(true).await?;
        }
        let restored = units::caddy().await?;
        ensure!(
            restored.enabled == before.enabled
                && restored.active == before.active
                && !restored.stale,
            crate::language::Msg("server.gateway.prior_caddy")
        );
        Ok::<(), anyhow::Error>(())
    }
    .await;
    rollback.map_err(|e| {
        crate::language::Msg("server.network.caddy_restore").because(e.context(failure.to_string()))
    })?;
    Err(failure)
}
// Also forget parked and temporarily unreachable bindings. A future
// deployment with the same id must not inherit the deleted site's SNI.
fn detach_instance(table: &mut BTreeMap<String, Route>, id: &str) {
    table.retain(|_, r| !crate::bindings::belongs_to(r, id));
}

// Docker can recycle an address as soon as the old container stops.
// Keep the names reserved, but make rollback safe even if restart fails.
pub(crate) async fn suspend_for_removal(
    root: &Path,
    id: &str,
    publish: impl AsyncFn(&Path, &BTreeMap<String, Route>) -> Result<()>,
) -> Result<()> {
    let before = list(root)?;
    let mut paused = before.clone();
    for route in paused
        .values_mut()
        .filter(|r| crate::bindings::belongs_to(r, id))
    {
        route.enabled = false;
    }
    if paused != before {
        commit_table(root, &before, &paused, || Ok(()), publish).await?;
    }
    Ok(())
}

// A backup temporarily withdrew these routes under deployment.lock. Preserve
// the exact set of enabled listeners, parked bindings and unrelated rules.
// On failure commit_table restores the suspended table, never a recycled IP.
pub(crate) async fn resume_after_copy(
    root: &Path,
    item: &Deployment,
    mut before: BTreeMap<String, Route>,
) -> Result<()> {
    let id = item.config.id();
    let mut resume = BTreeMap::new();
    for (key, route) in &mut before {
        if route.enabled && crate::bindings::belongs_to(route, &id) {
            resume.insert(key.clone(), route.clone());
            route.enabled = false;
        }
    }
    ensure!(
        list(root)? == before,
        crate::language::Msg("server.gateway.copy_changed")
    );
    if resume.is_empty() {
        return crate::runtime::save(root, item);
    }
    let mut next = before.clone();
    crate::bindings::refresh(root, &mut resume, Some(item)).await;
    for (key, mut route) in resume {
        if route.instance == id {
            route.target = item
                .runtime
                .endpoint
                .clone()
                .ok_or(crate::language::Msg("server.gateway.address_missing"))?;
            route.paths.clone_from(&item.runtime.path_targets);
        }
        // A REALITY rule also needs a second, independently running service.
        // Keep its match reserved but offline if that service is unavailable.
        // Discovery can restore it after rechecking both endpoints.
        let ready = match route.editor.as_deref() {
            Some(rule) => route.enabled || rule.spec.kind == crate::node_routes::Kind::Reality,
            None => route.enabled && key == route.host,
        };
        ensure!(ready, crate::language::Msg("server.gateway.copy_address"));
        next.insert(key, route);
    }
    commit_table(
        root,
        &before,
        &next,
        || crate::runtime::save(root, item),
        apply,
    )
    .await
}

pub(crate) async fn remove_routes(
    root: &Path,
    id: &str,
    commit: impl FnOnce() -> Result<()>,
) -> Result<Option<BTreeMap<String, Route>>> {
    let before = list(root)?;
    let mut next = before.clone();
    detach_instance(&mut next, id);
    if next.len() == before.len() {
        commit()?;
        return Ok(None);
    }
    // A suspended REALITY rule still hides the landing's normal domain.
    // An unavailable HTTP backend still claims its path. Final removal must
    // release those matches, including when a failed commit requires rollback.
    let publish = before.iter().any(|(key, route)| {
        !next.contains_key(key)
            && (route.enabled
                || route.editor.as_deref().is_some_and(|r| r.spec.enabled)
                || (!route.paths.is_empty()
                    && key == &route.host
                    && next.values().any(|other| {
                        other.enabled && other.host == route.host && other.editor.is_some()
                    })))
    });
    commit_table(root, &before, &next, commit, async |root, table| {
        if publish {
            apply(root, table).await?;
        }
        Ok(())
    })
    .await?;
    Ok(Some(next))
}

pub(crate) async fn remove_instance(
    root: &Path,
    id: &str,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let changed = remove_routes(root, id, commit).await?;
    if matches!(
        crate::gateway::engine(root),
        Ok(crate::gateway::Engine::None)
    ) {
        firewall::after_direct_change(root).await;
    } else if let Some(next) = changed {
        firewall::prune(Path::new("/etc/arivo"), &next).await;
    }
    Ok(())
}

fn app_route(config: &crate::deploy::Config, host: &str, external: bool) -> Route {
    Route {
        host: host.to_owned(),
        instance: config.id(),
        target: String::new(),
        // A stopped or interrupted replacement has no usable Docker leases.
        // Preserve the matches from the reviewed configuration nevertheless.
        paths: config
            .paths
            .iter()
            .map(|p| (p.prefix.clone(), String::new()))
            .collect(),
        redirect_to: config
            .domains
            .first()
            .filter(|first| {
                config.redirect_aliases && first.as_str() != host && !host.starts_with(':')
            })
            .cloned(),
        external,
        tcp: false,
        binding_port: None,
        editor: None,
        enabled: false,
    }
}

// In 0.19 a stopped replacement could save an empty lease map even though
// its committed Compose manifest still reserved child paths. Only repair an
// exact match for that old row. A pending launch may still own the old table.
pub(crate) fn restore_stopped_paths(
    root: &Path,
    table: &mut BTreeMap<String, Route>,
    host: &str,
    observed: Option<&Deployment>,
) -> Result<()> {
    let Some(route) = table.get_mut(host).filter(|r| {
        r.host == host
            && !r.enabled
            && r.paths.is_empty()
            && r.target.is_empty()
            && !r.instance.starts_with('@')
    }) else {
        return Ok(());
    };
    let saved;
    let item = if let Some(item) = observed {
        item
    } else {
        saved = crate::runtime::active(root, &route.instance)?;
        &saved
    };
    let config = &item.config;
    if !item.runtime.running
        && !item.runtime.publication_pending
        && config.method == crate::deploy::Method::Compose
        && !config.paths.is_empty()
        && config.domains.contains(&route.host)
    {
        let mut expected = app_route(config, host, false);
        let paths = std::mem::take(&mut expected.paths);
        if *route == expected {
            route.paths = paths;
        }
    }
    Ok(())
}

pub async fn update(
    root: &Path,
    item: &Deployment,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let before = list(root)?;
    let id = item.config.id();
    let had = before.values().any(|r| crate::bindings::belongs_to(r, &id));
    let port = if item.config.direct_public {
        0
    } else {
        item.config.publish
    };
    if !had && item.config.domains.is_empty() && port == 0 {
        return commit();
    }
    let mut all = before.clone();
    let managed = item.config.domains.is_empty() || managed_listener(&all)?;
    ensure!(
        managed || !item.config.redirect_aliases,
        crate::language::Msg("server.gateway.external_redirect")
    );
    all.retain(|_, r| r.instance != id);
    crate::bindings::refresh(root, &mut all, Some(item)).await;
    let listener = (port != 0).then(|| format!(":{port}"));
    for host in item.config.domains.iter().chain(listener.iter()) {
        let external = if Some(host) == listener.as_ref() {
            check_port(port)?;
            ensure!(
                !all.contains_key(host),
                crate::language::Text {
                    key: "server.checks.port",
                    args: serde_json::json!({"port": port.to_string()})
                }
            );
            false
        } else {
            hostname(host)?;
            ensure!(
                !all.contains_key(host),
                crate::language::Msg("server.gateway.instance_name")
            );
            !managed
        };
        // A stopped replacement reserves the name without inheriting the
        // previous container's address. Only a fresh start can enable it.
        let mut route = app_route(&item.config, host, external);
        if item.runtime.running {
            route.paths.clone_from(&item.runtime.path_targets);
            route.target = item
                .runtime
                .endpoint
                .clone()
                .ok_or(crate::language::Msg("server.gateway.project_http"))?;
            route.enabled = true;
        }
        all.insert(host.clone(), route);
    }
    commit_table(root, &before, &all, commit, apply).await?;
    #[cfg(test)]
    if crate::runtime::lifecycle_tests::SANDBOX
        .try_with(|_| ())
        .is_ok()
    {
        return Ok(());
    }
    firewall::prune(Path::new("/etc/arivo"), &all).await;
    Ok(())
}

// The deployment lock covers both the routing table and the active manifest.
// In particular a failed first deploy has no previous process to start again.
pub(crate) async fn commit_table(
    root: &Path,
    before: &BTreeMap<String, Route>,
    next: &BTreeMap<String, Route>,
    commit: impl FnOnce() -> Result<()>,
    publish: impl AsyncFn(&Path, &BTreeMap<String, Route>) -> Result<()>,
) -> Result<()> {
    let path = root.join("routes.json");
    let data = serde_json::to_vec(next)?;
    publish(root, next).await?;
    if let Err(error) = write_atomic(&path, data, 0o600).and_then(|_| commit()) {
        let live = publish(root, before).await;
        if list(root).as_ref().ok() != Some(before) {
            write_atomic(&path, serde_json::to_vec(before)?, 0o600)
                .map_err(|e| crate::language::Msg("server.gateway.route_revert").because(e))?;
        }
        live.map_err(|e| crate::language::Msg("server.gateway.proxy_revert").because(e))?;
        return Err(error);
    }
    Ok(())
}

/// Docker IPs are leases. Reconcile all affected sites in a single Caddy
/// reload after a reboot or a container restart. Never start a stopped app.
pub async fn refresh(root: &Path) -> Result<Value> {
    let before = list(root)?;
    let pending = refresh_marker(root)?;
    if let Some(marker) = pending.as_deref().filter(|v| v.starts_with(START_MARKER)) {
        recover_start(root, &before, marker, async || {
            crate::traefik::restore_start(root).await
        })
        .await?;
        return Ok(json!({}));
    }
    let mut all = before.clone();
    let ids = all
        .values()
        .filter(|r| !r.instance.starts_with('@'))
        .map(|r| r.instance.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut updates = Vec::new();
    let mut observed = BTreeMap::new();
    let mut runtimes = BTreeMap::new();
    // Private apps may have no ordinary domains of their own. Include
    // these manifests in the optimistic validation before committing a
    // passive discovery, even when only a REALITY rule refers to them.
    for editor in all
        .values()
        .filter_map(|r| r.editor.as_deref())
        .filter(|r| r.spec.enabled)
    {
        let spec = &editor.spec;
        for id in [
            spec.target.strip_prefix("app:"),
            (!spec.landing.is_empty()).then_some(spec.landing.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            if !observed.contains_key(id)
                && let Ok(item) = crate::runtime::active(root, id)
            {
                observed.insert(id.to_owned(), item.fingerprint()?);
            }
        }
    }
    for id in ids {
        let mut item = crate::runtime::active(root, &id)?;
        observed.insert(id.clone(), item.fingerprint()?);
        if !item.runtime.running || item.runtime.publication_pending {
            for host in &item.config.domains {
                restore_stopped_paths(root, &mut all, host, Some(&item))?;
            }
            for route in all.values_mut().filter(|r| r.instance == id) {
                route.enabled = false;
            }
            runtimes.insert(id, item.runtime);
            continue;
        }
        if item.config.method == crate::deploy::Method::Systemd {
            continue;
        }
        let previous = item.runtime.clone();
        let ready = crate::containers::resolve_endpoints(&mut item)
            .await
            .is_ok();
        for route in all.values_mut().filter(|r| r.instance == id) {
            // Do not forward to a recycled address while a stack is unavailable.
            route.enabled = ready;
            if ready
                && let Some(target) = &item.runtime.endpoint
                && (route.target != *target || route.paths != item.runtime.path_targets)
            {
                route.target.clone_from(target);
                route.paths.clone_from(&item.runtime.path_targets);
            }
        }
        if ready {
            runtimes.insert(id, item.runtime.clone());
            if item.runtime != previous {
                updates.push(item);
            }
        }
    }
    crate::bindings::refresh(root, &mut all, None).await;
    // The usual read-only discovery must not block a deploy while inspecting
    // Docker. Only commit if the route table and releases are still current.
    let recover = root.join(REFRESH);
    let interrupted = pending.is_some();
    // The first rc.2 -> rc.3 switch runs the old updater. A matching
    // redirect-only generation therefore needs discovery without a marker.
    let migrate =
        !interrupted && all == before && crate::traefik::dashboard_pending(root, &before)?;
    if all != before || !updates.is_empty() || interrupted || migrate {
        let _lock = crate::runtime::lock(root)?;
        ensure!(
            list(root)? == before,
            crate::language::Msg("server.gateway.routes_changed")
        );
        // Saving refreshed endpoints writes both copies of the full manifest.
        // An approved tag may have changed without replacing the container.
        for (id, previous) in observed {
            ensure!(
                crate::runtime::active(root, &id)?.fingerprint()? == previous,
                crate::language::Msg("server.gateway.release_changed")
            );
        }
        // The flag observed before acquiring the lock may already have
        // been cleared by another successful publication.
        let marker = refresh_marker(root)?;
        ensure!(
            !marker
                .as_deref()
                .is_some_and(|v| v.starts_with(START_MARKER)),
            crate::language::Msg("server.gateway.routes_changed")
        );
        if all != before || marker.as_deref() == Some(b"1") {
            if marker.as_deref() == Some(DASHBOARD_MARKER) {
                ensure!(
                    crate::traefik::running_verified().await?,
                    crate::traefik::DASHBOARD_REFRESH
                );
            }
            apply(root, &all).await?;
            write_atomic(&root.join("routes.json"), serde_json::to_vec(&all)?, 0o600)?;
            if marker.is_some() && refresh_marker(root)? == marker {
                fs::remove_file(recover)?;
            }
        } else if marker.as_deref() == Some(DASHBOARD_MARKER)
            || migrate && crate::traefik::dashboard_pending(root, &before)?
        {
            mark_dashboard(root)?;
            Box::pin(crate::traefik::refresh_dashboard(root, &before))
                .await
                .map_err(|error| crate::traefik::DASHBOARD_REFRESH.because(error))?;
            ensure!(
                list(root)? == before && refresh_marker(root)?.as_deref() == Some(DASHBOARD_MARKER),
                crate::traefik::DASHBOARD_REFRESH
            );
            fs::remove_file(recover)?;
        }
        for item in updates {
            crate::runtime::save(root, &item)?;
        }
    }
    Ok(json!(runtimes))
}

fn table_digest(table: &BTreeMap<String, Route>) -> Result<String> {
    Ok(crate::util::digest(serde_json::to_vec(table)?))
}

// A first publication can be interrupted with new routes live and the old
// table still on disk. That table belonged to a stopped proxy. Never bring
// its sites online as compensation. A commit already verified its provider.
async fn recover_start(
    root: &Path,
    before: &BTreeMap<String, Route>,
    marker: &[u8],
    stop: impl AsyncFnOnce() -> Result<()>,
) -> Result<()> {
    let _lock = crate::runtime::lock(root)?;
    ensure!(
        list(root)? == *before && refresh_marker(root)?.as_deref() == Some(marker),
        crate::language::Msg("server.gateway.routes_changed")
    );
    if marker.strip_prefix(START_MARKER) == Some(table_digest(before)?.as_bytes()) {
        ensure!(
            crate::gateway::engine(root)? == crate::gateway::Engine::Traefik,
            crate::language::Msg("server.gateway.rules_services")
        );
        stop().await?;
    }
    fs::remove_file(root.join(REFRESH))?;
    Ok(())
}

// Called under deployment.lock, with the same systemd result that decides
// whether publication will start Traefik. A stale plan never arms recovery.
pub(crate) fn begin_edit(
    root: &Path,
    next: &BTreeMap<String, Route>,
    expected: bool,
    running: bool,
    backup: Option<Vec<u8>>,
) -> Result<()> {
    let marker = refresh_marker(root)?;
    ensure!(
        expected == running
            && marker
                .as_deref()
                .is_none_or(|v| running && !v.starts_with(START_MARKER)),
        crate::language::Msg("server.gateway.rules_services")
    );
    if running {
        write_atomic(&root.join(REFRESH), b"1", 0o600)?;
    } else if crate::gateway::active(next) {
        let mut bytes = backup.ok_or(START_PENDING)?;
        ensure!(
            !bytes.is_empty() && bytes.len() as u64 + (START_HEADER as u64) < START_LIMIT,
            START_PENDING
        );
        let mut header = START_MARKER.to_vec();
        header.extend_from_slice(table_digest(&list(root)?)?.as_bytes());
        header.push(b'\n');
        bytes.splice(..0, header);
        write_atomic(&root.join(REFRESH), bytes, 0o600)?;
    }
    Ok(())
}

pub(crate) fn refresh_marker(root: &Path) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    let path = root.join(REFRESH);
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(None);
    }
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() <= START_LIMIT, START_PENDING);
    // Status reads never load the provider backup. The root-only record
    // is published and retired atomically with its reconciliation marker.
    let mut bytes = Vec::new();
    fs::File::open(&path)?
        .take(START_HEADER as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.starts_with(START_MARKER) {
        ensure!(
            bytes.len() == START_HEADER + 1
                && bytes.pop() == Some(b'\n')
                && meta.len() > START_HEADER as u64 + 1
                && meta.permissions().mode() & 0o777 == 0o600
                && trusted_file(&path)?,
            START_PENDING
        );
    }
    ensure!(
        bytes == b"1"
            || bytes == DASHBOARD_MARKER
            || bytes.strip_prefix(START_MARKER).is_some_and(|s| {
                s.len() == 64
                    && s.iter()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            }),
        crate::traefik::DASHBOARD_REFRESH
    );
    Ok(Some(bytes))
}

pub(crate) fn guard_start(root: &Path) -> Result<()> {
    ensure!(
        refresh_marker(root)?
            .as_deref()
            .is_none_or(|v| !v.starts_with(START_MARKER)),
        START_PENDING
    );
    Ok(())
}

// write_atomic can report a failed directory sync after the rename. Return
// the decision to the prior table before stopping the verified provider.
// On interruption, discovery then knows which side of the commit survived.
pub(crate) fn restore_start_table(
    root: &Path,
    before: &BTreeMap<String, Route>,
    proposed: &BTreeMap<String, Route>,
) -> Result<()> {
    let marker = refresh_marker(root)?.ok_or(START_PENDING)?;
    ensure!(
        marker.strip_prefix(START_MARKER) == Some(table_digest(before)?.as_bytes()),
        START_PENDING
    );
    let current = list(root)?;
    if &current == proposed {
        write_atomic(
            &root.join("routes.json"),
            serde_json::to_vec(before)?,
            0o600,
        )?;
    } else {
        ensure!(&current == before, START_PENDING);
    }
    ensure!(&list(root)? == before, START_PENDING);
    Ok(())
}

// A synchronous refusal can retire its own marker only after restoring
// the provider, under deployment.lock, before committing any new table.
pub(crate) fn finish_restored_start(root: &Path) -> Result<()> {
    let marker = refresh_marker(root)?.ok_or(START_PENDING)?;
    ensure!(
        marker.strip_prefix(START_MARKER) == Some(table_digest(&list(root)?)?.as_bytes()),
        START_PENDING
    );
    fs::remove_file(root.join(REFRESH))?;
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

pub(crate) fn start_backup(root: &Path) -> Result<Vec<u8>> {
    let marker = refresh_marker(root)?.ok_or(START_PENDING)?;
    ensure!(marker.starts_with(START_MARKER), START_PENDING);
    let mut bytes = crate::runtime::read_limited(&root.join(REFRESH), START_LIMIT)?;
    ensure!(
        bytes.starts_with(&marker) && bytes.get(START_HEADER) == Some(&b'\n'),
        START_PENDING
    );
    bytes.drain(..=START_HEADER);
    Ok(bytes)
}

fn mark_dashboard(root: &Path) -> Result<()> {
    if refresh_marker(root)?.is_none() {
        write_atomic(&root.join(REFRESH), DASHBOARD_MARKER, 0o600)?;
    }
    Ok(())
}

pub(crate) const DASHBOARD_ROLLBACK: crate::language::Msg =
    crate::language::Msg("server.dashboard.rollback");

fn dashboard_bindings(root: &Path) -> Result<Option<BTreeMap<String, Route>>> {
    if crate::gateway::engine(root)? != crate::gateway::Engine::Traefik
        || !crate::dashboard::enabled(root)?
        || root.join("kept-apps").try_exists()?
    {
        return Ok(None);
    }
    let table = list(root)?;
    Ok(table
        .values()
        .any(|r| crate::dashboard::Site::active(&table, r).is_some())
        .then_some(table))
}

pub(crate) fn dashboard_rollback(root: &Path) -> Result<()> {
    if dashboard_bindings(root)?.is_some() {
        ensure!(
            refresh_marker(root)?.is_none()
                && crate::gateway::running(crate::gateway::Engine::Traefik),
            DASHBOARD_ROLLBACK
        );
    }
    Ok(())
}

// Called only under deployment.lock, before switching a panel binary.
// The outgoing version may be the last one that understands the newer
// provider. Leave the existing marker untouched if a route edit needs it.
pub(crate) async fn dashboard_switch(root: &Path, legacy: bool) -> Result<()> {
    prepare_dashboard_switch(root, legacy, async |table| {
        if !crate::gateway::running(crate::gateway::Engine::Traefik)
            || !crate::traefik::running_verified().await?
        {
            return Ok(false);
        }
        crate::traefik::dashboard_pending(root, table)?;
        Ok(true)
    })
    .await
}

async fn prepare_dashboard_switch(
    root: &Path,
    legacy: bool,
    check: impl AsyncFnOnce(&BTreeMap<String, Route>) -> Result<bool>,
) -> Result<()> {
    let Some(table) = dashboard_bindings(root)? else {
        return Ok(());
    };
    let operative = refresh_marker(root)?.is_none() && check(&table).await?;
    ensure!(!legacy || operative, DASHBOARD_ROLLBACK);
    if operative {
        mark_dashboard(root)?;
    }
    Ok(())
}

/// Only a managed .test route may reach the local Caddy listener. The client
/// connects to loopback with the real hostname for SNI and never follows a redirect.
pub async fn diagnose_local(root: &Path, domain: &str) -> Result<Value> {
    hostname(domain)?;
    ensure!(
        domain.ends_with(".test"),
        crate::language::Msg("server.gateway.test_domain")
    );
    let all = list(root)?;
    let route = all
        .get(domain)
        .ok_or(crate::language::Msg("server.gateway.not_here"))?;
    ensure!(
        route.enabled,
        crate::language::Msg("server.gateway.route_disabled")
    );
    ensure!(
        !route.external && !route.tcp && crate::gateway::running(crate::gateway::engine(root)?),
        crate::language::Msg("server.gateway.external_tls")
    );
    let cert = crate::gateway_tls::authority(root)?.into_bytes();
    let (_, port) = listener_ports()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .add_root_certificate(reqwest::Certificate::from_pem(&cert)?)
        .resolve(domain, SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .build()?;
    let response = client
        .head(format!("https://{domain}:{port}/"))
        .header(reqwest::header::HOST, domain)
        .send()
        .await
        .map_err(|e| crate::language::Msg("server.gateway.local_cert").because(e))?;
    let code = response.status().as_u16();
    ensure!(
        code < 500,
        crate::language::Msg("server.gateway.cert_valid")
    );
    Ok(json!({"local":true,"addresses":[],"http_status":code,"tls":true}))
}

// A public, process-local marker for HEAD /healthz. A valid certificate and
// even a 200 response could be served by an old panel on an unrelated VPS.
pub(crate) static PROBE: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| uuid::Uuid::new_v4().to_string());

/// Reprovision Caddy after DNS or firewall propagation. A successful reload
/// only queues issuance. Never claim that a certificate has been issued here.
pub async fn retry_https(root: &Path, domain: &str) -> Result<Value> {
    hostname(domain)?;
    let _guard = crate::runtime::lock(root)?;
    guard_start(root)?;
    let all = list(root)?;
    let engine = crate::gateway::engine(root)?;
    ensure!(
        !domain.ends_with(".test")
            && all
                .get(domain)
                .is_some_and(|r| r.enabled && !r.external && !r.host.starts_with(':'))
            && crate::gateway::running(engine)
            && !all[domain].tcp
            && listener_ports()? == (80, 443),
        crate::language::Msg("server.gateway.retry")
    );
    let ip = crate::install::local_ip()
        .filter(|ip| crate::install::candidate(*ip))
        .ok_or(crate::language::Msg("server.gateway.gateway_dns"))?;
    let records = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((domain, 443)),
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.dns_timeout").because(e))?
    .map_err(|e| crate::language::Msg("server.gateway.dns_reply").because(e))?
    .map(|s| s.ip())
    .collect::<std::collections::BTreeSet<_>>();
    ensure!(
        records.len() == 1 && records.contains(&ip),
        crate::language::Text {
            key: "server.checks.dns",
            args: serde_json::json!({"ip": ip.to_string()})
        }
    );
    // Contact only the local listener, with the original SNI and normal trust.
    let validated = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(4))
        .redirect(reqwest::redirect::Policy::none())
        .resolve(domain, SocketAddr::from((Ipv4Addr::LOCALHOST, 443)))
        .build()?
        .head(format!("https://{domain}/"))
        .send()
        .await;
    if validated.is_ok() {
        return Ok(json!({"ready":true}));
    }
    let marker = root.join("last-https-retry");
    if let Ok(then) = fs::read_to_string(&marker) {
        ensure!(
            crate::now().saturating_sub(then.trim().parse::<i64>()?) >= 300,
            crate::language::Msg("server.gateway.retry_rate")
        );
    }
    write_atomic(&marker, crate::now().to_string(), 0o600)?;
    if engine == crate::gateway::Engine::Traefik {
        crate::traefik::retry().await?;
        return Ok(json!({"ready":false}));
    }
    output(
        program(PROXY).args([
            "reload",
            "--address",
            "unix//run/arivo-caddy/admin.sock",
            "--config",
            FILE,
            "--adapter",
            "caddyfile",
            "--force",
        ]),
        25,
        8192,
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.caddy_apply").because(e))?;
    Ok(json!({"ready":false}))
}

// DNS observation is deliberately separate from both HTTPS and issuance.
// A DNS error does not erase the state of the configured route.
pub(crate) async fn dns_observation(
    item: &Deployment,
    domain: &str,
    routes: Option<&Value>,
) -> Result<Value> {
    use std::{collections::BTreeSet, net::IpAddr};
    let route = routes.and_then(Value::as_array).and_then(|list| {
        list.iter()
            .find(|r| r["host"] == domain && r["instance"] == item.config.id())
    });
    let external = route.and_then(|r| r["external"].as_bool());
    let enabled = route.and_then(|r| r["enabled"].as_bool());
    let expected = crate::install::local_ip().filter(|ip| {
        crate::observation::public(*ip) && external == Some(false) && !domain.ends_with(".test")
    });
    let records = if domain.ends_with(".invalid") {
        None
    } else {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::net::lookup_host((domain, 443)),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(|rows| {
            rows.map(|s| s.ip().to_canonical())
                .take(33)
                .collect::<BTreeSet<_>>()
        })
    };
    let mut records = records.unwrap_or_default();
    let truncated = records.len() > 32;
    if truncated {
        records.pop_last();
    }
    let (a, aaaa): (Vec<IpAddr>, Vec<IpAddr>) = records.into_iter().partition(IpAddr::is_ipv4);
    let status = if truncated {
        "partial"
    } else if a.is_empty() && aaaa.is_empty() {
        "unknown"
    } else {
        "observed"
    };
    Ok(
        json!({"domain":domain,"id":item.config.id(),"release":item.runtime.release,
        "resolver":crate::language::Msg("server.network.resolver"),"labels":{"resolver":crate::language::Msg("server.network.resolver").presentation()},"observed":crate::now(),
        "a":a,"aaaa":aaaa,"status":status,"external":external,"enabled":enabled,
        "pending":item.runtime.publication_pending,"expected":expected}),
    )
}

pub async fn diagnose(domain: &str, panel: bool) -> Result<Value> {
    https_report(domain, panel, false).await
}

pub(crate) async fn https_report(domain: &str, panel: bool, report: bool) -> Result<Value> {
    hostname(domain)?;
    let resolved = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::lookup_host((domain, 443)),
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.dns_slow").because(e))?
    .map_err(|e| crate::language::Msg("server.gateway.dns_failed").because(e))?;
    let addresses = resolved.map(|a| a.ip()).take(10).collect::<Vec<_>>();
    ensure!(
        !addresses.is_empty(),
        crate::language::Msg("server.gateway.dns_missing")
    );
    // A public certificate check must not become an HTTP client for internal services.
    let target = addresses
        .iter()
        .find(|ip| crate::install::candidate(**ip))
        .ok_or(crate::language::Msg("server.gateway.dns_private"))?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .resolve(domain, SocketAddr::new(*target, 443))
        .build()?;
    let path = if panel { "healthz" } else { "" };
    let response = client
        .head(format!("https://{domain}/{path}"))
        .header("x-arivo-probe", "1")
        .send()
        .await
        .map_err(|_| {
            crate::problem::HTTPS_PENDING.localized(crate::language::Text {
                key: "server.network.https",
                args: json!({"target":target.to_string()}),
            })
        })?;
    let code = response.status().as_u16();
    if panel {
        verify_probe(
            *target,
            code,
            response
                .headers()
                .get("x-arivo-instance")
                .and_then(|v| v.to_str().ok()),
        )?;
    }
    ensure!(
        report || code < 500,
        crate::language::Msg("server.gateway.cert_valid")
    );
    Ok(
        json!({"addresses":addresses,"connected":target,"http_status":code,"tls":true,"panel":panel}),
    )
}
fn verify_probe(target: std::net::IpAddr, status: u16, marker: Option<&str>) -> Result<()> {
    ensure!(
        status == 200 && marker == Some(PROBE.as_str()),
        crate::language::Text {
            key: "server.checks.http",
            args: serde_json::json!({"target": target.to_string(),"status": status.to_string()})
        }
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_first_commit_restores_the_decision_before_stopping_the_provider() -> Result<()>
    {
        use crate::node_routes::{Kind, tests::example};
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let site = example(Kind::Http, "shop.test", "/", 8731, 0);
        let before = BTreeMap::new();
        let next = BTreeMap::from([(site.instance.clone(), site)]);
        let marker = root.join(REFRESH);
        let publish = async |root: &Path, table: &BTreeMap<String, Route>| -> Result<()> {
            if table == &next {
                begin_edit(root, table, false, false, Some(b"backup".to_vec()))?;
                fs::write(root.join("provider"), b"running")?;
            } else {
                assert_eq!(list(root)?, next);
                restore_start_table(root, &before, &next)?;
                assert_eq!(list(root)?, before);
                assert_eq!(fs::read(root.join("provider"))?, b"running");
                assert!(marker.exists());
                fs::write(root.join("provider"), b"stopped")?;
                finish_restored_start(root)?;
            }
            Ok(())
        };
        let failed = || -> Result<()> {
            assert_eq!(list(root)?, next);
            bail!("failure after rename")
        };
        let error = commit_table(root, &before, &next, failed, publish)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "failure after rename");
        assert_eq!(list(root)?, before);
        assert_eq!(fs::read(root.join("provider"))?, b"stopped");
        assert!(!marker.exists());
        begin_edit(root, &next, false, false, Some(b"backup".to_vec()))?;
        restore_start_table(root, &before, &next)?;
        assert!(restore_start_table(root, &next, &before).is_err());
        assert!(marker.exists());
        Ok(())
    }

    #[tokio::test]
    async fn stale_proxy_reviews_and_uncommitted_starts_never_activate_the_old_table() -> Result<()>
    {
        use crate::node_routes::{Kind, tests::example};
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(root.join("gateway"), "traefik")?;
        let site = example(Kind::Http, "shop.test", "/", 8731, 0);
        let before = BTreeMap::from([(site.instance.clone(), site)]);
        let mut next = before.clone();
        let alias = example(Kind::Dashboard, "dash.example.org", "", 0, 0);
        next.insert(alias.instance.clone(), alias);
        let table = root.join("routes.json");
        fs::write(&table, serde_json::to_vec(&before)?)?;
        for expected in [true, false] {
            assert!(begin_edit(root, &next, expected, !expected, None).is_err());
            assert!(refresh_marker(root)?.is_none());
        }
        begin_edit(root, &BTreeMap::new(), false, false, None)?;
        assert!(refresh_marker(root)?.is_none());
        let backup = b"private provider backup".to_vec();
        begin_edit(root, &next, false, false, Some(backup.clone()))?;
        let marker = refresh_marker(root)?.unwrap();
        assert!(marker.starts_with(START_MARKER));
        assert_eq!(marker.len(), START_HEADER);
        assert_eq!(start_backup(root)?, backup);
        assert!(guard_start(root).is_err());
        let retry = retry_https(root, "shop.example.org").await.unwrap_err();
        assert_eq!(crate::problem::detail(&retry).key, START_PENDING.0);
        assert!(!root.join("last-https-retry").exists());
        assert_eq!(start_backup(root)?, backup);
        assert!(begin_edit(root, &next, true, true, None).is_err());
        assert!(
            recover_start(root, &before, &marker, async || bail!("stop failed"))
                .await
                .is_err()
        );
        assert_eq!(refresh_marker(root)?.as_deref(), Some(marker.as_slice()));
        let mut stopped = false;
        recover_start(root, &before, &marker, async || {
            stopped = true;
            Ok(())
        })
        .await?;
        assert!(stopped && refresh_marker(root)?.is_none());
        assert_eq!(list(root)?, before);
        guard_start(root)?;
        begin_edit(root, &next, false, false, Some(backup.clone()))?;
        finish_restored_start(root)?;
        assert!(refresh_marker(root)?.is_none());
        begin_edit(root, &next, false, false, Some(backup))?;
        fs::write(&table, serde_json::to_vec(&next)?)?;
        assert!(finish_restored_start(root).is_err());
        let never = async || panic!("must not stop a committed site");
        assert!(recover_start(root, &before, &marker, never).await.is_err());
        recover_start(root, &next, &marker, never).await?;
        assert!(refresh_marker(root)?.is_none());
        begin_edit(root, &before, true, true, None)?;
        assert_eq!(refresh_marker(root)?.as_deref(), Some(b"1".as_slice()));
        Ok(())
    }

    #[tokio::test]
    async fn dashboard_switch_preserves_pending_edits_and_reconciles_only_a_live_local_binding()
    -> Result<()> {
        use crate::node_routes::{Kind, tests::example};
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let marker = root.join(REFRESH);
        let mut panel = example(Kind::Http, "panel.example.org", "/", 8731, 0);
        panel.target = "127.0.0.1:8731".into();
        panel.instance = "@panel".into();
        panel.editor = None;
        let alias = example(Kind::Dashboard, "dash.example.org", "", 0, 0);
        let mut table = BTreeMap::from([
            (panel.host.clone(), panel),
            (alias.instance.clone(), alias.clone()),
        ]);
        let save = |table: &BTreeMap<String, Route>| {
            write_atomic(&root.join("routes.json"), serde_json::to_vec(table)?, 0o600)
        };
        save(&table)?;
        // A stored rule alone cannot activate Caddy, Traefik or a disabled Dashboard.
        let never = async |_: &BTreeMap<String, Route>| panic!("must not inspect or start a proxy");
        prepare_dashboard_switch(root, true, never).await?;
        fs::write(root.join("gateway"), "traefik")?;
        prepare_dashboard_switch(root, true, never).await?;
        fs::write(root.join("traefik-dashboard"), "1")?;
        for case in ["off", "external", "stale"] {
            let mut changed = table.clone();
            match case {
                "off" => changed.get_mut(&alias.instance).unwrap().enabled = false,
                "external" => changed.get_mut("panel.example.org").unwrap().external = true,
                _ => {
                    changed.remove("panel.example.org");
                }
            }
            save(&changed)?;
            prepare_dashboard_switch(root, true, never).await?;
            assert!(!marker.exists());
        }
        save(&table)?;
        let stopped = async |_: &BTreeMap<String, Route>| Ok(false);
        prepare_dashboard_switch(root, false, stopped).await?;
        let denied = prepare_dashboard_switch(root, true, stopped)
            .await
            .unwrap_err();
        assert_eq!(crate::problem::detail(&denied).key, DASHBOARD_ROLLBACK.0);
        assert!(!marker.exists());
        fs::write(&marker, b"1")?;
        prepare_dashboard_switch(root, false, never).await?;
        assert_eq!(fs::read(&marker)?, b"1");
        assert!(dashboard_rollback(root).is_err());
        fs::remove_file(&marker)?;
        let running = async |_: &BTreeMap<String, Route>| Ok(true);
        for rollback in [false, true] {
            let hold = crate::runtime::lock(root)?;
            prepare_dashboard_switch(root, rollback, running).await?;
            assert_eq!(fs::read(&marker)?, DASHBOARD_MARKER);
            assert!(refresh(root).await.is_err());
            assert_eq!(fs::read(&marker)?, DASHBOARD_MARKER);
            assert_eq!(list(root)?, table);
            drop(hold);
            fs::remove_file(&marker)?;
        }
        // A later withdrawal supersedes the request to reconcile this rule.
        mark_dashboard(root)?;
        table.remove(&alias.instance);
        save(&table)?;
        refresh(root).await?;
        assert!(!marker.exists());
        assert_eq!(list(root)?, table);
        dashboard_switch(root, true).await?;
        assert!(!marker.exists());
        Ok(())
    }
    #[test]
    fn public_network_diagnostic_for_missing_proxy_name() -> Result<()> {
        let home = tempfile::tempdir()?;
        let error = recorded_binary(home.path(), Path::new("/")).unwrap_err();
        let response = crate::problem::executor_reply(&error);
        assert_eq!(response["presentation"]["key"], "server.network.name");
        assert!(fs::read_dir(home.path())?.next().is_none());
        Ok(())
    }

    #[tokio::test]
    async fn failed_caddy_probe_does_not_republish_a_previous_site_or_change_boot_policy()
    -> Result<()> {
        use crate::gateway::{CADDY, units};
        for (running, enabled) in [(false, false), (true, true), (true, false), (false, true)] {
            let temp = tempfile::tempdir()?;
            let root = temp.path();
            let path = root.join("Caddyfile");
            let unit = root.join(CADDY);
            fs::write(root.join("systemctl.sh"), units::SCRIPT)?;
            units::FIXTURE
                .scope(root.into(), async {
                    replace_caddy(&path, &unit, "old.example.test", false, async |_| Ok(()))
                        .await?;
                    assert!(units::caddy().await?.ready());
                    if !running {
                        units::stop_caddy().await?;
                    }
                    units::control(&[if enabled { "enable" } else { "disable" }, CADDY]).await?;
                    let before = units::caddy().await?;
                    assert_eq!((before.active, before.enabled), (running, enabled));
                    if !running {
                        fs::write(root.join("fail-disable"), "")?;
                    }
                    let restored_probe = std::cell::Cell::new(false);
                    let failure =
                        replace_caddy(&path, &unit, "new.example.test", false, async |restore| {
                            let live = fs::read_to_string(root.join("published"))?;
                            if !restore {
                                assert_eq!(live, "new.example.test");
                                anyhow::bail!("probe failed");
                            }
                            assert_eq!(live, "old.example.test");
                            restored_probe.set(true);
                            Ok(())
                        })
                        .await;
                    assert_eq!(failure.unwrap_err().to_string(), "probe failed");
                    assert_eq!(restored_probe.get(), running);
                    assert_eq!(units::caddy().await?, before);
                    assert_eq!(fs::read_to_string(&path)?, "old.example.test");
                    assert_eq!(root.join("published").exists(), running);
                    assert_eq!(root.join("admin.sock").exists(), running);
                    Ok::<_, anyhow::Error>(())
                })
                .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn caddy_first_activation_failure_disables_and_removes_only_the_trial_files() -> Result<()>
    {
        use crate::gateway::{CADDY, units};
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let config = root.join("Caddyfile");
        let unit = root.join(CADDY);
        fs::write(root.join("systemctl.sh"), units::SCRIPT)?;
        fs::write(root.join("fail-start"), "")?;
        units::FIXTURE
            .scope(root.into(), async {
                assert!(
                    replace_caddy(&config, &unit, "new.example.test", false, async |_| Ok(()))
                        .await
                        .is_err()
                );
                assert!(!config.exists() && !unit.exists());
                assert!(!root.join("published").exists());
                assert!(!root.join("arivo-caddy.service.enabled").exists());
                fs::write(&unit, "unmanaged")?;
                assert!(
                    replace_caddy(
                        &config,
                        &unit,
                        "other.example.test",
                        false,
                        async |_| Ok(())
                    )
                    .await
                    .is_err()
                );
                assert_eq!(fs::read_to_string(&unit)?, "unmanaged");
                Ok(())
            })
            .await
    }

    #[test]
    fn removal_detaches_only_exact_instance_and_all_of_its_parked_bindings() {
        let mut table: BTreeMap<String, Route> = [
            ("app.test", "site:prod"),
            (":19001", "site:prod"),
            ("app-tcp.test", "@tcp:site:prod"),
            ("~old.test", "@http:site:prod"),
            ("site.test", "site:preview"),
            ("~other.test", "@tcp:other:prod"),
            ("similar.test", "@tcp:site:prod2"),
            ("panel.test", "@panel"),
            ("project.test", "docker:api"),
            ("~external.test", "@http:docker:api"),
            ("external.test", "@tcp:systemd:web"),
        ]
        .into_iter()
        .map(|(key, instance)| {
            (
                key.to_owned(),
                Route {
                    host: key.trim_start_matches('~').into(),
                    instance: instance.into(),
                    target: "127.0.0.1:8080".into(),
                    paths: Default::default(),
                    redirect_to: None,
                    external: false,
                    tcp: instance.starts_with("@tcp:"),
                    binding_port: None,
                    editor: None,
                    enabled: !key.starts_with('~'),
                },
            )
        })
        .collect();
        detach_instance(&mut table, "site:prod");
        detach_instance(&mut table, "docker:api");
        detach_instance(&mut table, "systemd:web");
        assert_eq!(
            table.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "external.test",
                "panel.test",
                "similar.test",
                "site.test",
                "~external.test",
                "~other.test"
            ]
        );
    }
    #[test]
    fn port_routes_have_no_domain_or_tls_side_effects_and_reserve_stopped_ports() -> Result<()> {
        let root = tempfile::tempdir()?;
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let host = format!(":{port}");
        let mut r = Route {
            instance: "demo:prod".into(),
            host: host.clone(),
            target: "172.19.0.2:8080".into(),
            redirect_to: None,
            paths: BTreeMap::from([("/api".into(), "172.19.0.3:5000".into())]),
            external: false,
            tcp: false,
            binding_port: None,
            editor: None,
            enabled: true,
        };
        let build = |r: &Route| BTreeMap::from([(r.host.clone(), r.clone())]);
        let active = build(&r);
        assert!(!has_sites(&active));
        let out = render(&active)?;
        assert!(out.contains(&format!("http://:{port} {{")));
        assert!(out.contains("reverse_proxy 172.19.0.2:8080"));
        assert!(out.contains("reverse_proxy @path0 172.19.0.3:5000"));
        assert!(!out.contains("tls internal"));
        r.enabled = false;
        let stopped = build(&r);
        assert!(!render(&stopped)?.contains("reverse_proxy"));
        fs::write(
            root.path().join("routes.json"),
            serde_json::to_vec(&stopped)?,
        )?;
        assert_eq!(routes(root.path())?, json!([]));
        assert!(check_publication(root.path(), "demo:dev", port).is_err());
        r.enabled = true;
        for bad in [":0", ":80", ":0443", ":65536", ":8080\n}", ":+8080"] {
            r.host = bad.into();
            assert!(render(&build(&r)).is_err());
        }
        r.host = host;
        r.instance = "@panel".into();
        assert!(render(&build(&r)).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn failed_manifest_commit_restores_live_and_saved_routes_even_without_a_running_predecessor()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let mut route = Route {
            host: "app.example.test".into(),
            instance: "api:dev".into(),
            target: "127.0.0.1:8080".into(),
            paths: Default::default(),
            redirect_to: None,
            external: false,
            enabled: true,
            tcp: false,
            binding_port: None,
            editor: None,
        };
        let next = BTreeMap::from([(route.host.clone(), route.clone())]);
        route.enabled = false;
        for before in [
            BTreeMap::new(),
            BTreeMap::from([(route.host.clone(), route.clone())]),
        ] {
            let live = std::cell::RefCell::new(Vec::new());
            let failure = commit_table(
                root,
                &before,
                &next,
                || {
                    assert_eq!(list(root)?, next);
                    bail!("simulated manifest failure")
                },
                async |_, table| {
                    live.borrow_mut().push(table.clone());
                    Ok(())
                },
            )
            .await
            .unwrap_err();
            assert_eq!(failure.to_string(), "simulated manifest failure");
            assert_eq!(list(root)?, before);
            assert_eq!(live.into_inner(), vec![next.clone(), before]);
        }
        Ok(())
    }
    #[tokio::test]
    async fn domain_checks_reject_non_dns_names_and_unconfigured_local_targets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for name in [
            "localhost",
            "127.1",
            "127.0.0.1",
            "0x7f.1",
            "2130706433",
            "https://app.test",
            "foo/path.test",
            "a:443.test",
            "a.test\n}",
        ] {
            assert!(diagnose(name, false).await.is_err(), "{name}");
            assert!(diagnose_local(dir.path(), name).await.is_err(), "{name}");
        }
        assert!(
            diagnose_local(dir.path(), "unknown.test")
                .await
                .unwrap_err()
                .to_string()
                .contains("not connected")
        );
        assert!(diagnose_local(dir.path(), "example.org").await.is_err());
        for name in ["example.org", "demo.test", "../other"] {
            assert!(retry_https(dir.path(), name).await.is_err());
        }
        let ip = "192.0.2.3".parse()?;
        assert!(verify_probe(ip, 404, None).is_err());
        assert!(verify_probe(ip, 200, Some("another-panel")).is_err());
        assert!(verify_probe(ip, 301, Some(&PROBE)).is_err());
        verify_probe(ip, 200, Some(&PROBE))?;
        Ok(())
    }

    #[test]
    fn redirect_targets_must_be_direct_routes_of_the_same_instance() -> Result<()> {
        let primary = Route {
            host: "site.example.org".into(),
            instance: "site:prod".into(),
            target: "127.0.0.1:8080".into(),
            paths: Default::default(),
            redirect_to: None,
            tcp: false,
            binding_port: None,
            editor: None,
            enabled: true,
            external: false,
        };
        let alias = Route {
            host: "www.example.org".into(),
            redirect_to: Some(primary.host.clone()),
            ..primary.clone()
        };
        let mut routes = BTreeMap::from([
            (primary.host.clone(), primary.clone()),
            (alias.host.clone(), alias.clone()),
        ]);
        assert!(render(&routes)?.contains("redir https://site.example.org{uri} 307"));
        for invalid in [
            Route {
                instance: "@panel".into(),
                ..primary.clone()
            },
            Route {
                redirect_to: Some(alias.host.clone()),
                ..primary.clone()
            },
            Route {
                external: true,
                ..primary.clone()
            },
            Route {
                enabled: false,
                ..primary.clone()
            },
        ] {
            routes.insert(primary.host.clone(), invalid);
            assert!(render(&routes).is_err());
        }
        routes.remove(&primary.host);
        assert!(render(&routes).is_err());
        Ok(())
    }

    #[test]
    fn caddy_only_routes_valid_known_targets() {
        let mut r = Route {
            instance: "api:prod".into(),
            host: "api.example.org".into(),
            target: "127.0.0.1:19000".into(),
            redirect_to: None,
            paths: BTreeMap::new(),
            external: false,
            tcp: false,
            binding_port: None,
            editor: None,
            enabled: true,
        };
        let build = |r: Route| render(&BTreeMap::from([(r.host.clone(), r)]));
        assert!(
            build(r.clone())
                .unwrap()
                .contains("reverse_proxy 127.0.0.1:19000")
        );
        r.paths.insert("/api".into(), "172.20.2.3:5000".into());
        r.paths.insert("/api/v2".into(), "172.20.2.4:6000".into());
        let proxy = build(r.clone()).unwrap();
        assert!(proxy.contains("@path0 path /api/v2 /api/v2/*"));
        assert!(proxy.contains("@path1 path /api /api/*"));
        assert!(proxy.contains("reverse_proxy @path1 172.20.2.3:5000"));
        assert!(proxy.find("172.20.2.3:5000").unwrap() < proxy.find("127.0.0.1:19000").unwrap());
        for (prefix, addr) in [
            ("/api\n}", "10.0.0.1:80"),
            ("/api", "203.0.113.1:80"),
            ("/", "127.0.0.1:80"),
            ("/api/*", "10.0.0.4:8000"),
        ] {
            let mut bad = r.clone();
            bad.paths.insert(prefix.into(), addr.into());
            assert!(build(bad).is_err());
        }
        r.external = true;
        assert!(!build(r.clone()).unwrap().contains("api.example.org"));
        r.external = false;
        r.host = "bad.example.org\n}".into();
        assert!(build(r).is_err());
    }
}
