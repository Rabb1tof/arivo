//! Optional private IPv4 listener. Localhost keeps its original port and can
//! always recover the panel, including after a DHCP change or a failed bind.
use crate::{
    install,
    store::Store,
    util::{digest, print_line, write_atomic},
};
use anyhow::{Result, ensure};
use axum_server::tls_rustls::RustlsConfig;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
    time::Duration,
};

#[derive(Clone, Serialize)]
pub struct Info {
    pub address: SocketAddr,
    pub alias: Option<SocketAddr>,
    pub fingerprint: String,
    #[serde(skip)]
    pub certificate: String,
    #[serde(skip)]
    pub authority: String,
    pub authority_fingerprint: String,
}

impl Info {
    pub fn matches(&self, host: &str) -> bool {
        host == self.address.to_string()
            || self.alias.is_some_and(|alias| host == alias.to_string())
    }
    pub fn links(&self) -> String {
        let mut lines = crate::language::Text {
            key: "server.cli.lan_panel",
            args: serde_json::json!({"address":self.address.to_string()}),
        }
        .to_string();
        if let Some(alias) = self.alias {
            lines.push_str(
                &crate::language::Text {
                    key: "server.cli.lan_alias",
                    args: serde_json::json!({"address":alias.to_string()}),
                }
                .to_string(),
            );
        }
        lines.push_str(
            &crate::language::Text {
                key: "server.cli.lan_cert",
                args: serde_json::json!({"fingerprint":self.fingerprint}),
            }
            .to_string(),
        );
        if !self.authority_fingerprint.is_empty() {
            lines.push_str(
                &crate::language::Text {
                    key: "server.cli.lan_ca",
                    args: serde_json::json!({"fingerprint":self.authority_fingerprint}),
                }
                .to_string(),
            );
        }
        lines
    }
}
#[derive(Serialize, Deserialize)]
struct Identity {
    names: Vec<String>,
    issued: i64,
    cert: String,
    key: String,
    fingerprint: String,
    #[serde(default)]
    authority: String,
    #[serde(default)]
    authority_fingerprint: String,
}
impl Identity {
    fn issue(names: Vec<String>) -> Result<Self> {
        let mut p = CertificateParams::new(names.clone())?;
        p.distinguished_name.push(DnType::CommonName, "Arivo LAN");
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let today = time::OffsetDateTime::now_utc()
            .date()
            .midnight()
            .assume_utc();
        p.not_before = today - time::Duration::days(1);
        p.not_after = today + time::Duration::days(365);
        let key = KeyPair::generate()?;
        // The issuing key is ephemeral. Only the server key is stored.
        let mut ca = CertificateParams::default();
        ca.distinguished_name.push(
            DnType::CommonName,
            format!("Arivo LAN {}", crate::util::random_token(6)),
        );
        ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        ca.not_before = p.not_before;
        ca.not_after = p.not_after;
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let issuer = CertifiedIssuer::self_signed(ca, KeyPair::generate()?)?;
        let cert = p.signed_by(&key, &issuer)?;
        Ok(Self {
            names,
            issued: crate::now(),
            cert: cert.pem(),
            key: key.serialize_pem(),
            fingerprint: digest(cert.der()).to_ascii_uppercase(),
            authority: issuer.pem(),
            authority_fingerprint: digest(issuer.der()).to_ascii_uppercase(),
        })
    }
}

pub struct Endpoint {
    pub info: Info,
    pub listener: Option<TcpListener>,
    pub tls: RustlsConfig,
}
pub fn private_address() -> Option<Ipv4Addr> {
    server_address().filter(Ipv4Addr::is_private)
}

/// Resolve the application server, including isolated LANs without a default
/// route. The panel itself is still restricted to private addresses.
pub fn server_address() -> Option<Ipv4Addr> {
    if let Some(IpAddr::V4(ip)) = install::local_ip() {
        return Some(ip);
    }
    // The minimal container does not ship the host's 'ip' command.
    if let Ok(value) = std::env::var("ARIVO_FALLBACK_IPV4") {
        return value.parse::<Ipv4Addr>().ok().filter(Ipv4Addr::is_private);
    }
    // A LAN without a default route may still have a reachable Ethernet or Wi-Fi address.
    // Avoid guessing when more than one such interface is configured.
    let output = std::process::Command::new("/usr/sbin/ip")
        .args(["-j", "-4", "address", "show", "up", "scope", "global"])
        .env_clear()
        .output()
        .ok()?;
    let devices: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).ok()?;
    interface_address(&devices)
}
fn interface_address(devices: &[serde_json::Value]) -> Option<Ipv4Addr> {
    let mut candidates = devices
        .iter()
        .filter(|d| {
            d["ifname"].as_str().is_some_and(|s| {
                ["en", "eth", "wl"]
                    .iter()
                    .any(|prefix| s.starts_with(prefix))
            })
        })
        .filter_map(|d| d["addr_info"].as_array())
        .flatten()
        .filter_map(|v| v["local"].as_str()?.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private);
    let ip = candidates.next()?;
    candidates.next().is_none().then_some(ip)
}
fn validate(alias: Option<Ipv4Addr>) -> Result<Ipv4Addr> {
    ensure!(
        alias.is_none_or(|ip| ip.is_private()),
        crate::language::Msg("server.gateway.private_address")
    );
    private_address()
        .ok_or_else(|| anyhow::Error::from(crate::language::Msg("server.gateway.lan_missing")))
}

pub async fn prepare(
    db: &Store,
    port: u16,
    host: &str,
    current: Option<SocketAddr>,
) -> Result<Endpoint> {
    let alias = (host != "auto")
        .then(|| host.parse::<Ipv4Addr>())
        .transpose()?;
    let ip = validate(alias)?;
    let address = SocketAddr::from((ip, port));
    let listener = if current == Some(address) {
        None
    } else {
        let listener = TcpListener::bind(address)
            .map_err(|error| crate::language::Msg("server.gateway.lan_port").because(error))?;
        listener.set_nonblocking(true)?;
        Some(listener)
    };
    let alias = alias.filter(|v| *v != ip);
    let mut names = vec![ip.to_string()];
    if let Some(alt) = alias {
        names.push(alt.to_string());
    }
    let identity = match db.load::<Identity>("lan-identity").await? {
        Some(id)
            if id.names == names
                && (0..335 * 86400).contains(&(crate::now() - id.issued))
                && (current.is_none() || !id.authority.is_empty()) =>
        {
            id
        }
        _ => {
            let id = Identity::issue(names)?;
            db.save("lan-identity", &id).await?;
            id
        }
    };
    let tls = RustlsConfig::from_pem(identity.cert.as_bytes().to_vec(), identity.key.into_bytes())
        .await?;
    let info = Info {
        address,
        alias: alias.map(|ip| SocketAddr::from((ip, port))),
        certificate: identity.cert,
        fingerprint: identity.fingerprint,
        authority: identity.authority,
        authority_fingerprint: identity.authority_fingerprint,
    };
    Ok(Endpoint {
        info,
        listener,
        tls,
    })
}

pub struct Running {
    handle: axum_server::Handle<SocketAddr>,
    tls: RustlsConfig,
}
pub fn replace(
    live: &mut Option<Running>,
    next: Option<Endpoint>,
    app: axum::Router,
) -> Result<()> {
    if let Some(ep) = next {
        let Some(listener) = ep.listener else {
            let previous = live
                .as_ref()
                .ok_or(crate::language::Msg("server.gateway.https_missing"))?;
            previous.tls.reload_from_config(ep.tls.get_inner());
            return Ok(());
        };
        let handle = axum_server::Handle::new();
        let server = axum_server::from_tcp_rustls(listener, ep.tls.clone())?.handle(handle.clone());
        let lan_app = app.layer(axum::Extension(crate::api::TlsListener));
        tokio::spawn(async move {
            if let Err(e) = server
                .serve(lan_app.into_make_service_with_connect_info::<SocketAddr>())
                .await
            {
                eprintln!("{}: {e}", crate::language::Msg("server.cli.lan_failed"));
            }
        });
        if let Some(old) = live.replace(Running {
            handle,
            tls: ep.tls,
        }) {
            old.handle.shutdown();
        }
    } else if let Some(old) = live.take() {
        old.handle.shutdown();
    }
    Ok(())
}

const CONFIG: &str = "/etc/arivo/panel.env";
fn config_text(original: &str, enabled: bool, host: Option<Ipv4Addr>) -> Result<String> {
    local_port(original)?;
    let mut updated = String::new();
    for line in original
        .lines()
        .filter(|s| !s.starts_with("ARIVO_LAN=") && !s.starts_with("ARIVO_LAN_WITH_DOMAINS="))
    {
        updated.push_str(line);
        updated.push('\n');
    }
    if enabled {
        validate(host)?;
        let option = host.map(|ip| ip.to_string()).unwrap_or("auto".into());
        updated.push_str(&format!("ARIVO_LAN={option}\n"));
    }
    Ok(updated)
}

pub fn persist(root: &Path, enabled: bool, host: Option<Ipv4Addr>) -> Result<serde_json::Value> {
    let _lock = crate::runtime::lock(root)?;
    let config = Path::new(CONFIG);
    let source = fs::read_to_string(config)?;
    let updated = config_text(&source, enabled, host)?;
    if source != updated {
        write_atomic(config, updated, 0o600)?;
    }
    Ok(serde_json::json!({"ok":true}))
}

fn local_port(source: &str) -> Result<u16> {
    let addr: SocketAddr = source
        .lines()
        .find_map(|s| s.strip_prefix("ARIVO_LISTEN="))
        .ok_or(crate::language::Msg("server.gateway.service_address"))?
        .parse()?;
    ensure!(
        addr.ip() == Ipv4Addr::LOCALHOST
            && !source
                .lines()
                .any(|s| s.starts_with("ARIVO_CERT=") || s.starts_with("ARIVO_ORIGIN=")),
        crate::language::Msg("server.gateway.external_settings")
    );
    Ok(addr.port())
}
async fn restart(config: &Path) -> Result<()> {
    crate::broker::output(
        crate::broker::program("/usr/bin/systemctl").args(["restart", "arivo.service"]),
        40,
        8192,
    )
    .await?;
    for _ in 0..30 {
        if install::health(config).await.is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    anyhow::bail!(crate::language::Msg("server.gateway.no_response"))
}

pub async fn configure(host: Option<Ipv4Addr>, off: bool, status: bool) -> Result<()> {
    ensure!(
        install::root(),
        crate::language::Msg("server.gateway.lan_command")
    );
    let config = Path::new(CONFIG);
    let original = fs::read_to_string(config)
        .map_err(|error| crate::language::Msg("server.gateway.lan_absent").because(error))?;
    let port = local_port(&original)?;
    if !status {
        let _lock = crate::runtime::lock(Path::new("/var/lib/arivo-executor"))?;
        let mut updated = config_text(&original, !off, host)?;
        if !off {
            // Older versions kept ARIVO_LAN in panel.env even after an
            // exclusive switch to a domain. Only an explicit CLI request
            // can re-enable that listener on an existing domain installation.
            updated.push_str("ARIVO_LAN_WITH_DOMAINS=1\n");
        }
        if updated != original {
            write_atomic(config, &updated, 0o600)?;
            if let Err(e) = restart(config).await {
                write_atomic(config, &original, 0o600)?;
                restart(config).await?;
                return Err(e);
            }
        }
    }
    let local = format!("http://127.0.0.1:{port}");
    print_line(crate::language::Text {
        key: "server.cli.lan_local",
        args: serde_json::json!({"port":port.to_string()}),
    })?;
    let result = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()?
        .get(format!("{local}/lan.txt"))
        .header("X-Arivo-Language", crate::language::current().tag())
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    ensure!(
        result.len() < 2048 && result.chars().all(|c| c == '\n' || !c.is_control()),
        crate::language::Msg("server.gateway.panel_response")
    );
    print_line(result.trim_end())?;
    if !off && !status {
        ensure!(
            result.contains("https://"),
            crate::language::Msg("server.gateway.ip_not_active")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_lan_ignores_docker_and_ambiguous_networks() {
        let nic =
            |name: &str, ip: &str| serde_json::json!({"ifname":name,"addr_info":[{"local":ip}]});
        let mut dev = vec![
            nic("docker0", "172.17.0.1"),
            nic("br-1234", "10.3.0.10"),
            nic("ens2", "10.0.2.15"),
        ];
        assert_eq!(interface_address(&dev), Some(Ipv4Addr::new(10, 0, 2, 15)));
        dev.push(nic("wlan0", "192.168.10.1"));
        assert!(interface_address(&dev).is_none());
    }
    #[test]
    fn only_a_loopback_panel_can_add_a_private_listener() -> Result<()> {
        assert_eq!(local_port("ARIVO_LISTEN=127.0.0.1:8787")?, 8787);
        assert!(local_port("ARIVO_LISTEN=0.0.0.0:8731").is_err());
        assert!(
            local_port("ARIVO_LISTEN=127.0.0.1:8731\nARIVO_ORIGIN=https://panel.example.test")
                .is_err()
        );
        for v in [
            "0.0.0.0",
            "127.0.0.1",
            "203.0.113.8",
            "169.254.0.1",
            "8.8.8.8",
        ] {
            assert!(validate(Some(v.parse()?)).is_err());
        }
        Ok(())
    }
    #[test]
    fn private_alias_is_exact_and_public_metadata_contains_no_key() -> Result<()> {
        let id = Identity::issue(vec!["10.1.1.4".into(), "192.168.1.10".into()])?;
        let info = Info {
            address: "10.1.1.4:8731".parse()?,
            alias: Some("192.168.1.10:8731".parse()?),
            certificate: id.cert,
            fingerprint: id.fingerprint,
            authority: id.authority,
            authority_fingerprint: id.authority_fingerprint,
        };
        for host in ["10.1.1.4:8731", "192.168.1.10:8731"] {
            assert!(info.matches(host));
            assert!(info.links().contains(host));
        }
        for host in [
            "10.1.1.4:8732",
            "localhost:8731",
            "192.168.1.10:8731.example.org",
        ] {
            assert!(!info.matches(host));
        }
        assert!(!serde_json::to_string(&info)?.contains("BEGIN"));
        assert!(!info.links().contains(&id.key));
        Ok(())
    }
}
