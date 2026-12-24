use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::Path;
use std::time::Duration;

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
pub fn install(
    port: u16,
    local: bool,
    public_ip: Option<IpAddr>,
    agent: bool,
    accept_acme: bool,
    lan_host: Option<Ipv4Addr>,
) -> Result<()> {
    ensure!(root(), "Для установки нужен sudo");
    ensure!(port >= 1024, "Укажите порт от 1024 до 65535");
    let mut lan =
        if !local && !agent && public_ip.is_none() && crate::lan::private_address().is_some() {
            lan_host.map(|ip| ip.to_string()).unwrap_or("auto".into())
        } else {
            String::new()
        };
    ensure!(
        lan_host.is_none_or(|ip| ip.is_private() && !lan.is_empty()),
        "Для --lan-host нужны частные IPv4 хоста и Ubuntu"
    );
    if lan == "auto" && !Path::new("/etc/arivo/panel.env").exists() {
        use std::io::{IsTerminal, Write};
        if std::io::stdin().is_terminal() {
            let ip = crate::lan::private_address().context("Адрес локальной сети изменился")?;
            writeln!(
                std::io::stdout(),
                "\nКак открывать Arivo?\n  1. На этом ПК и по HTTPS в частной сети ({ip})\n  2. Только localhost или SSH-туннель"
            )?;
            loop {
                write!(std::io::stdout(), "Ваш выбор [1]: ")?;
                std::io::stdout().flush()?;
                let mut reply = String::new();
                std::io::stdin().read_line(&mut reply)?;
                match reply.trim() {
                    "" | "1" => break,
                    "2" => {
                        lan.clear();
                        break;
                    }
                    _ => writeln!(std::io::stdout(), "Укажите 1 или 2.")?,
                }
            }
        }
    }
    let ip = if !local && !agent {
        public_ip.or_else(local_ip).filter(|ip| candidate(*ip))
    } else {
        None
    };
    let ip = if ip.is_some() && !accept_acme {
        use std::io::{IsTerminal, Write};
        if std::io::stdin().is_terminal() {
            write!(
                std::io::stdout(),
                "Принять условия Let’s Encrypt (https://letsencrypt.org/repository/) для HTTPS по IP? [y/N] "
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
            .context("Нет свободного порта")?
    };
    let internal = (8733..8860)
        .find(|p| *p != available && TcpListener::bind((Ipv4Addr::LOCALHOST, *p)).is_ok())
        .unwrap_or_default();
    ensure!(internal != 0, "Нет локального порта для SSH");
    let status = std::process::Command::new("/bin/sh")
        .args(["-ec", include_str!("../packaging/install.sh"), "install"])
        .arg(std::env::current_exe()?)
        .arg(available.to_string())
        .arg(ip.map(|i| i.to_string()).unwrap_or_default())
        .arg(if agent { "agent" } else { "panel" })
        .arg(internal.to_string())
        .arg(lan)
        .status()?;
    ensure!(status.success(), "Не удалось завершить установку Arivo");
    Ok(())
}
pub async fn health(config: &Path) -> Result<()> {
    let source = fs::read_to_string(config)?;
    let get = |key: &str| source.lines().find_map(|s| s.strip_prefix(key));
    let listen = get("ARIVO_LISTEN=")
        .context("Не найден адрес службы")?
        .parse::<std::net::SocketAddr>()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let addr = if get("ARIVO_CERT=").is_some() {
        get("ARIVO_ORIGIN=").context("Требуется HTTPS")?.into()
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
        bail!("Служба не отвечает")
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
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
