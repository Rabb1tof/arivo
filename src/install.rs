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
fn install_mode(requested: Option<&str>, agent: bool) -> Result<String> {
    use std::io::{IsTerminal, Write};
    if agent {
        return Ok("native".into());
    }
    if let Some(mode) = requested {
        return Ok(mode.into());
    }
    if Path::new("/etc/arivo/panel.env").is_file() {
        let path = Path::new("/etc/arivo/panel-mode");
        if !path.exists() {
            return Ok("native".into());
        }
        let mode = fs::read_to_string(path)?;
        ensure!(
            matches!(mode.trim(), "native" | "docker"),
            "Проверьте режим установки панели в /etc/arivo/panel-mode"
        );
        return Ok(mode.trim().into());
    }
    if !std::io::stdin().is_terminal() {
        return Ok("native".into());
    }
    writeln!(
        std::io::stdout(),
        "\nКак установить панель Arivo?\n  1. Нативно · служба systemd, Docker для панели не нужен\n  2. В Docker · недостающие Docker Engine, Compose и Buildx будут установлены\nВ обоих режимах исполнитель Arivo запускает приложения на сервере."
    )?;
    loop {
        write!(std::io::stdout(), "Способ установки [1]: ")?;
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        match line.trim().to_ascii_lowercase().as_str() {
            "" | "1" | "native" => return Ok("native".into()),
            "2" | "docker" => return Ok("docker".into()),
            _ => writeln!(std::io::stdout(), "Укажите 1 или 2.")?,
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

pub fn install(
    port: u16,
    local: bool,
    public_ip: Option<IpAddr>,
    agent: bool,
    accept_acme: bool,
    lan_host: Option<Ipv4Addr>,
    requested: Option<&str>,
) -> Result<()> {
    ensure!(root(), "Для установки нужен sudo");
    ensure!(port >= 1024, "Укажите порт от 1024 до 65535");
    let mode = install_mode(requested, agent)?;
    if let Some(ip) = public_ip {
        ensure!(candidate(ip), "Укажите публичный IP сервера");
    }
    let mut lan =
        if !local && !agent && public_ip.is_none() && crate::lan::private_address().is_some() {
            lan_host.map(|ip| ip.to_string()).unwrap_or("auto".into())
        } else {
            String::new()
        };
    ensure!(
        lan_host.is_none_or(|ip| ip.is_private() && !lan.is_empty()),
        "Для --lan-host нужны частные IPv4 хоста и сервера"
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
    let mut ip = if !local && !agent && lan.is_empty() {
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
            crate::util::print_line(format!(
                "Повторная настройка HTTPS · {address}, порт {port}. Проекты и владелец сохранятся."
            ))?;
        } else {
            ip = None;
        }
    }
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
    let endpoint = std::env::var("ARIVO_SSH_HINT")
        .ok()
        .and_then(|s| ssh_endpoint(&s))
        .or_else(|| {
            std::env::var("SSH_CONNECTION")
                .ok()
                .and_then(|s| ssh_endpoint(&s))
        });
    let status = std::process::Command::new("/bin/sh")
        .args([
            "-ec",
            concat!(
                include_str!("../packaging/ufw.sh"),
                "\n",
                include_str!("../packaging/install.sh")
            ),
            "install",
        ])
        .arg(std::env::current_exe()?)
        .arg(available.to_string())
        .arg(ip.map(|i| i.to_string()).unwrap_or_default())
        .arg(if agent { "agent" } else { "panel" })
        .arg(internal.to_string())
        .arg(lan)
        .arg(mode)
        .arg(include_str!("../packaging/panel-container.sh"))
        .arg(include_str!("../packaging/docker-install.sh"))
        .arg(ip.map(challenge_port).unwrap_or_default().to_string())
        .arg(endpoint.map(|v| v.0.to_string()).unwrap_or_default())
        .arg(endpoint.map(|v| v.1).unwrap_or(22).to_string())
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
