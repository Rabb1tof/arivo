use anyhow::{Result, bail, ensure};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::Path;
use std::time::Duration;

#[path = "installer_tools.rs"]
pub(crate) mod tools;

pub fn root() -> bool {
    // SAFETY: no arguments or preconditions.
    unsafe { libc::geteuid() == 0 }
}
pub fn candidate(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            v.octets()[0] != 0
                && v.octets()[0] < 224
                && !v.is_private()
                && !(v.octets()[0] == 198 && matches!(v.octets()[1], 18 | 19))
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_unspecified()
                && !v.is_documentation()
                && !v.is_multicast()
                && !v.is_broadcast()
                && !(v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]))
        }
        IpAddr::V6(v) => {
            v.segments()[0] & 0xe000 == 0x2000
                && v.segments()[..2] != [0x2001, 0xdb8]
                && !v.is_loopback()
        }
    }
}
pub(crate) fn local_ip() -> Option<IpAddr> {
    // UDP connect selects a source address without sending a datagram.
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect(("192.0.2.1", 443)).ok()?;
    Some(s.local_addr().ok()?.ip())
}
pub(crate) fn installed_mode() -> Result<String> {
    let path = Path::new("/etc/arivo/panel-mode");
    if !path.try_exists()? {
        return Ok("native".into());
    }
    let mode = fs::read_to_string(path)?;
    ensure!(
        matches!(mode.trim(), "native" | "docker"),
        crate::language::Msg("server.installer.mode")
    );
    Ok(mode.trim().into())
}
fn install_mode(requested: Option<&str>, agent: bool) -> Result<String> {
    use std::io::{IsTerminal, Write};
    if agent {
        return Ok("native".into());
    }
    if let Some(mode) = requested {
        return Ok(mode.into());
    }
    if Path::new("/etc/arivo/panel.env").is_file() {
        return installed_mode();
    }
    if !std::io::stdin().is_terminal() {
        return Ok("native".into());
    }
    writeln!(
        std::io::stdout(),
        "{}",
        crate::language::Msg("cli.install.mode")
    )?;
    loop {
        write!(
            std::io::stdout(),
            "{}",
            crate::language::Msg("cli.install.mode_prompt")
        )?;
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        match line.trim().to_ascii_lowercase().as_str() {
            "" | "1" | "native" => return Ok("native".into()),
            "2" | "docker" => return Ok("docker".into()),
            _ => writeln!(
                std::io::stdout(),
                "{}",
                crate::language::Msg("cli.install.choose_two")
            )?,
        }
    }
}

// Keep custom configurations and intentional localhost-only installs intact.
// An earlier failed IP setup leaves a managed unit and a single loopback entry.
fn retry_port(env: &str, unit: &str, ip: IpAddr, explicit: bool) -> Option<u16> {
    let port = env
        .trim()
        .strip_prefix("ARIVO_LISTEN=127.0.0.1:")?
        .parse::<u16>()
        .ok()?;
    let managed = unit.starts_with("[Unit]\nDescription=Renew Arivo IP certificate\n")
        && unit
            .lines()
            .any(|l| l == format!("ExecStart=/usr/local/bin/arivo certificate {ip}"));
    (port >= 1024 && (explicit || managed)).then_some(port)
}

fn ssh_endpoint(hint: &str) -> Option<(IpAddr, u16)> {
    let mut fields = hint.split_whitespace().rev();
    let port = fields.next()?.parse::<u16>().ok()?;
    let host = fields.next()?.parse().ok()?;
    (port > 0).then_some((host, port))
}

fn challenge_port(ip: IpAddr) -> u16 {
    let bind = if ip.is_ipv4() { "0.0.0.0" } else { "::" };
    [80, 443]
        .into_iter()
        .find(|p| TcpListener::bind((bind, *p)).is_ok())
        .unwrap_or_else(|| {
            if crate::cert::managed_webroot().is_some() {
                80
            } else {
                0
            }
        })
}

use crate::gateway::Engine;
pub struct Options {
    pub permissions: crate::local_policy::Choice,
    pub with_tools: bool,
    pub port: u16,
    pub local: bool,
    pub public_ip: Option<IpAddr>,
    pub agent: bool,
    pub accept_acme: bool,
    pub lan_host: Option<Ipv4Addr>,
    pub requested: Option<&'static str>,
    pub proxy: Option<Engine>,
    pub http_ip: Option<Ipv4Addr>,
}

pub fn plain_address(ip: Ipv4Addr) -> Result<()> {
    ensure!(
        !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !ip.is_broadcast()
            && !ip.is_link_local()
            && ip.octets()[0] != 0
            && ip.octets()[0] < 224,
        crate::language::Msg("server.installer.ip")
    );
    Ok(())
}
fn select_engine(
    preset: Option<Engine>,
    interactive: bool,
    existing: Option<Engine>,
) -> Result<Engine> {
    use std::io::{IsTerminal, Write};
    if let Some(engine) = existing {
        ensure!(
            preset.is_none_or(|value| value == engine),
            crate::language::Msg("server.installer.proxy")
        );
        return Ok(engine);
    }
    if let Some(engine) = preset {
        return Ok(engine);
    }
    if !interactive || !std::io::stdin().is_terminal() {
        return Ok(Engine::Caddy);
    }
    println!("{}", crate::language::Msg("cli.install.proxy"));
    loop {
        print!("{}", crate::language::Msg("cli.install.proxy_prompt"));
        std::io::stdout().flush()?;
        let mut reply = String::new();
        std::io::stdin().read_line(&mut reply)?;
        match reply.trim() {
            "" | "1" => return Ok(Engine::Caddy),
            "2" => return Ok(Engine::Traefik),
            "3" => return Ok(Engine::None),
            _ => println!("{}", crate::language::Msg("cli.install.choose_three")),
        }
    }
}

fn plain_choice(explicit: Option<Ipv4Addr>, interactive: bool) -> Result<Option<Ipv4Addr>> {
    use std::io::{IsTerminal, Write};
    let warn = crate::language::Msg("cli.install.http_warning");
    if let Some(ip) = explicit {
        plain_address(ip)?;
        eprintln!("{warn}");
        return Ok(Some(ip));
    }
    if !interactive || !std::io::stdin().is_terminal() {
        return Ok(None);
    }
    let Some(ip) = crate::lan::server_address() else {
        return Ok(None);
    };
    plain_address(ip)?;
    println!("\n{warn}\n{}", crate::language::Msg("cli.install.keep_ssh"));
    print!(
        "{}",
        crate::language::Text {
            key: "cli.install.http_prompt",
            args: serde_json::json!({"ip":ip.to_string()})
        }
    );
    std::io::stdout().flush()?;
    let mut reply = String::new();
    std::io::stdin().read_line(&mut reply)?;
    Ok(matches!(
        reply.trim().to_ascii_lowercase().as_str(),
        "y" | "yes" | "да"
    )
    .then_some(ip))
}

pub async fn install(opts: Options) -> Result<()> {
    let Options {
        permissions,
        with_tools,
        port,
        local,
        public_ip,
        agent,
        accept_acme,
        lan_host,
        requested,
        proxy,
        http_ip,
    } = opts;
    ensure!(root(), crate::language::Msg("server.installer.sudo"));
    ensure!(port >= 1024, crate::language::Msg("server.installer.port"));
    let mode = install_mode(requested, agent)?;
    let executor = Path::new(crate::gateway::ROOT);
    crate::netchange::guard(executor)?;
    crate::ssh_config::guard(executor)?;
    let retained = crate::uninstall::retained_lock()?;
    let existing = Path::new("/etc/arivo/role").exists() || retained.is_some();
    let engine = select_engine(
        proxy,
        requested.is_none() && !agent,
        if existing {
            Some(crate::gateway::engine(executor)?)
        } else {
            None
        },
    )?;
    let mut dashboard = false;
    if !existing && engine == Engine::Traefik && std::io::IsTerminal::is_terminal(&std::io::stdin())
    {
        use std::io::Write;
        print!("{}", crate::language::Msg("cli.install.dashboard_prompt"));
        std::io::stdout().flush()?;
        let mut reply = String::new();
        std::io::stdin().read_line(&mut reply)?;
        dashboard = matches!(
            reply.trim().to_lowercase().as_str(),
            "y" | "yes" | "да" | "д" | "j" | "ja"
        );
    }
    let plain = engine == Engine::None;
    ensure!(
        http_ip.is_none() || plain,
        crate::language::Msg("server.installer.http")
    );
    ensure!(
        !plain || (lan_host.is_none() && public_ip.is_none() && !accept_acme),
        crate::language::Msg("server.installer.direct")
    );
    let cleartext = if plain && !local && !agent && !existing {
        plain_choice(http_ip, proxy.is_none() || requested.is_none())?
    } else {
        None
    };
    if existing && let Some(ip) = http_ip {
        ensure!(
            fs::read_to_string("/etc/arivo/panel.env")?
                .lines()
                .any(|l| l == format!("ARIVO_HTTP_IP={ip}")),
            crate::language::Msg("server.installer.keep_address")
        );
    }
    if let Some(ip) = public_ip {
        ensure!(
            candidate(ip),
            crate::language::Msg("server.installer.public_ip")
        );
    }
    let mut lan = if !plain
        && !local
        && !agent
        && public_ip.is_none()
        && crate::lan::private_address().is_some()
    {
        lan_host.map(|ip| ip.to_string()).unwrap_or("auto".into())
    } else {
        String::new()
    };
    ensure!(
        lan_host.is_none_or(|ip| ip.is_private() && !lan.is_empty()),
        crate::language::Msg("server.installer.lan")
    );
    if lan == "auto" && !Path::new("/etc/arivo/panel.env").exists() {
        use std::io::{IsTerminal, Write};
        if std::io::stdin().is_terminal() {
            let ip = crate::lan::private_address()
                .ok_or(crate::language::Msg("server.installer.lan_changed"))?;
            writeln!(
                std::io::stdout(),
                "{}",
                crate::language::Text {
                    key: "cli.install.access",
                    args: serde_json::json!({"ip":ip.to_string()})
                }
            )?;
            loop {
                write!(
                    std::io::stdout(),
                    "{}",
                    crate::language::Msg("cli.install.choice")
                )?;
                std::io::stdout().flush()?;
                let mut reply = String::new();
                std::io::stdin().read_line(&mut reply)?;
                match reply.trim() {
                    "" | "1" => break,
                    "2" => {
                        lan.clear();
                        break;
                    }
                    _ => writeln!(
                        std::io::stdout(),
                        "{}",
                        crate::language::Msg("cli.install.choose_two")
                    )?,
                }
            }
        }
    }
    let mut ip = if !plain && !local && !agent && lan.is_empty() {
        public_ip.or_else(local_ip).filter(|ip| candidate(*ip))
    } else {
        None
    };
    let mut port = port;
    let config = Path::new("/etc/arivo/panel.env");
    if let Some(address) = ip
        && config.try_exists()?
    {
        let unit = fs::read_to_string("/etc/systemd/system/arivo-cert.service").unwrap_or_default();
        if let Some(existing) = retry_port(
            &fs::read_to_string(config)?,
            &unit,
            address,
            public_ip.is_some(),
        ) {
            port = existing;
            crate::util::print_line(crate::language::Text {
                key: "cli.install.retry",
                args: serde_json::json!({"address":address.to_string(),"port":port.to_string()}),
            })?;
        } else {
            ip = None;
        }
    }
    let ip = if ip.is_some() && !accept_acme {
        use std::io::{IsTerminal, Write};
        if std::io::stdin().is_terminal() {
            write!(
                std::io::stdout(),
                "{}",
                crate::language::Msg("cli.install.terms")
            )?;
            std::io::stdout().flush()?;
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer)?;
            if matches!(
                answer.trim().to_ascii_lowercase().as_str(),
                "y" | "yes" | "да"
            ) {
                ip
            } else {
                None
            }
        } else {
            None
        }
    } else {
        ip
    };
    let available = if agent || Path::new("/etc/arivo/panel.env").exists() {
        port
    } else {
        (port..=port.saturating_add(100))
            .find(|p| TcpListener::bind((Ipv4Addr::UNSPECIFIED, *p)).is_ok())
            .ok_or(crate::language::Msg("server.deploy.no_port"))?
    };
    let internal = (8733..8860)
        .find(|p| *p != available && TcpListener::bind((Ipv4Addr::LOCALHOST, *p)).is_ok())
        .unwrap_or_default();
    ensure!(
        internal != 0,
        crate::language::Msg("server.installer.ssh_port")
    );
    if let Some(ip) = cleartext {
        TcpListener::bind((ip, available))
            .map_err(|e| crate::language::Msg("server.installer.bind").because(e))?;
    }
    let endpoint = std::env::var("ARIVO_SSH_HINT")
        .ok()
        .and_then(|s| ssh_endpoint(&s))
        .or_else(|| {
            std::env::var("SSH_CONNECTION")
                .ok()
                .and_then(|s| ssh_endpoint(&s))
        });
    let rights = crate::local_policy::installation(permissions, existing, agent)?;
    let mut command = tokio::process::Command::new("/bin/sh");
    command.env("ARIVO_LANGUAGE", crate::language::current().tag());
    command.env("ARIVO_INITIAL_DASHBOARD", if dashboard { "1" } else { "0" });
    command
        .args([
            "-ec",
            concat!(
                include_str!(concat!(env!("OUT_DIR"), "/ufw.sh")),
                "\n",
                include_str!(concat!(env!("OUT_DIR"), "/install.sh"))
            ),
            "install",
        ])
        .arg(std::env::current_exe()?)
        .arg(available.to_string())
        .arg(ip.map(|i| i.to_string()).unwrap_or_default())
        .arg(if agent { "agent" } else { "panel" })
        .arg(internal.to_string())
        .arg(lan)
        .arg(&mode)
        .arg(include_str!(concat!(
            env!("OUT_DIR"),
            "/panel-container.sh"
        )))
        .arg(include_str!(concat!(env!("OUT_DIR"), "/docker-install.sh")))
        .arg(ip.map(challenge_port).unwrap_or_default().to_string())
        .arg(endpoint.map(|v| v.0.to_string()).unwrap_or_default())
        .arg(endpoint.map(|v| v.1).unwrap_or(22).to_string())
        .arg(engine.as_str())
        .arg(cleartext.map(|ip| ip.to_string()).unwrap_or_default())
        .arg(&rights);
    crate::update::reinstall::execute(&mut command, &mode, agent, &rights, with_tools).await?;
    crate::util::print_line(crate::language::Msg("cli.install.permissions"))?;
    if retained.is_some() {
        crate::uninstall::finish_reinstall().await?;
    }
    Ok(())
}
pub async fn health(config: &Path) -> Result<()> {
    let source = fs::read_to_string(config)?;
    let get = |key: &str| source.lines().find_map(|s| s.strip_prefix(key));
    let listen = get("ARIVO_LISTEN=")
        .ok_or(crate::language::Msg("server.gateway.service_address"))?
        .parse::<std::net::SocketAddr>()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let addr = if get("ARIVO_CERT=").is_some() {
        get("ARIVO_ORIGIN=")
            .ok_or(crate::language::Msg("server.installer.https"))?
            .into()
    } else {
        format!("http://{listen}")
    };
    if client
        .get(format!("{addr}/healthz"))
        .send()
        .await?
        .text()
        .await?
        != "ok"
    {
        bail!(crate::language::Msg("server.installer.offline"))
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_retry_preserves_custom_port_and_does_not_replace_lan_or_domain() {
        let plain = "ARIVO_LISTEN=127.0.0.1:18881\n";
        let unit = "[Unit]\nDescription=Renew Arivo IP certificate\n[Service]\nExecStart=/usr/local/bin/arivo certificate 192.0.2.9\n";
        let ip = "192.0.2.9".parse().unwrap();
        assert_eq!(retry_port(plain, unit, ip, false), Some(18881));
        assert_eq!(retry_port(plain, "", ip, false), None);
        assert_eq!(
            retry_port(plain, unit, "192.0.2.10".parse().unwrap(), false),
            None
        );
        assert_eq!(retry_port(plain, "", ip, true), Some(18881));
        for extra in [
            "ARIVO_LAN=auto",
            "ARIVO_ORIGIN=https://panel.example.org",
            "EXTRA=custom",
        ] {
            assert_eq!(retry_port(&format!("{plain}{extra}"), unit, ip, true), None);
        }
        assert_eq!(
            retry_port("ARIVO_LISTEN=127.0.0.1:80", unit, ip, true),
            None
        );
        assert!([0, 80, 443].contains(&challenge_port(ip)));
    }
    #[test]
    fn installer_uses_ssh_server_port_and_rejects_malformed_hints() {
        let want = Some(("192.0.2.5".parse().unwrap(), 22441));
        assert_eq!(ssh_endpoint("192.0.2.2 56789 192.0.2.5 22441"), want);
        assert_eq!(ssh_endpoint("192.0.2.5 22441"), want);
        assert_eq!(
            ssh_endpoint("2001:db8::1 22"),
            Some(("2001:db8::1".parse().unwrap(), 22))
        );
        for raw in ["192.0.2.5 0", "host 22", "192.0.2.5 99999", "-p -x", ""] {
            assert!(ssh_endpoint(raw).is_none());
        }
    }
    #[test]
    fn proxy_selection_is_per_installation_and_http_requires_a_concrete_ipv4() -> Result<()> {
        assert_eq!(select_engine(None, false, None)?, Engine::Caddy);
        assert_eq!(
            select_engine(None, false, Some(Engine::Traefik))?,
            Engine::Traefik
        );
        assert!(select_engine(Some(Engine::None), false, Some(Engine::Caddy)).is_err());
        assert!(plain_choice(None, false)?.is_none());
        assert!(plain_choice(Some("192.0.2.1".parse()?), false)?.is_some());
        for bad in [
            "0.0.0.0",
            "127.0.0.1",
            "224.0.0.1",
            "169.254.169.254",
            "255.255.255.255",
        ] {
            assert!(plain_address(bad.parse()?).is_err())
        }
        Ok(())
    }
    #[test]
    fn local_reserved_and_documentation_ips_never_trigger_public_ca() {
        for value in [
            "127.0.0.1",
            "0.1.1.1",
            "0.0.0.0",
            "255.255.255.255",
            "169.254.1.1",
            "198.18.1.1",
            "198.19.1.1",
            "10.1.0.1",
            "172.20.100.5",
            "192.168.1.2",
            "100.64.0.1",
            "100.127.255.255",
            "224.100.1.1",
            "240.0.0.1",
            "192.0.2.1",
            "::1",
            "fc00::1",
            "fe80::a",
            "2001:db8::1",
        ] {
            assert!(!candidate(value.parse().unwrap()), "{value}")
        }
        for value in ["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(candidate(value.parse().unwrap()), "{value}")
        }
    }
}
