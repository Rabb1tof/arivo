//! Network-specific capabilities of two pinned templates. Published DNS never
//! goes through generic ports. Only CoreDNS owns the host mappings, and its
//! allow-list is independent of changes in the local AdGuard administration UI.
use crate::{
    deploy::{Config, Deployment},
    runtime::{self, Reservation},
    util::{field, hostname},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket},
    path::Path,
    time::Duration,
};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Access {
    pub interface: String,
    pub address: Ipv4Addr,
    pub clients: Vec<String>,
    pub confirm: bool,
}

fn private(ip: Ipv4Addr) -> bool {
    ip.is_private() || matches!(ip.octets(), [100, 64..=127, _, _])
}
fn device(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name != "lo"
        && !name.starts_with('-')
        && !["docker", "veth", "br-", "cni", "podman"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn client_net(value: &str) -> Result<(u32, u32)> {
    let (network, length) = value.split_once('/').unwrap_or((value, "32"));
    let ip = network
        .parse::<Ipv4Addr>()
        .map_err(|e| crate::language::Msg("server.apps.ipv4").because(e))?;
    let bits = length
        .parse::<u32>()
        .map_err(|e| crate::language::Msg("server.apps.prefix").because(e))?;
    ensure!(
        (1..=32).contains(&bits) && bits.to_string() == length,
        crate::language::Msg("server.apps.subnet")
    );
    let mask = u32::MAX << (32 - bits);
    let first = u32::from(ip);
    let last = first | !mask;
    ensure!(
        first & mask == first && private(ip) && private(Ipv4Addr::from(last)),
        crate::language::Msg("server.apps.range")
    );
    Ok((first, last))
}

impl Access {
    fn corefile(&self) -> String {
        let clients = self.clients.join(" ");
        format!(
            ".:1053 {{\n  acl {{\n    allow net {clients}\n    drop net *\n  }}\n  forward . 127.0.0.1:5353 {{\n    max_concurrent 256\n  }}\n}}\n"
        )
    }

    pub(crate) fn check(&self) -> Result<()> {
        ensure!(
            self.confirm,
            crate::language::Msg("server.apps.dns_confirm")
        );
        ensure!(
            device(&self.interface) && private(self.address),
            crate::language::Msg("server.apps.interface")
        );
        ensure!(
            (1..=16).contains(&self.clients.len()),
            crate::language::Msg("server.apps.networks")
        );
        let mut ranges = BTreeSet::new();
        for entry in &self.clients {
            let (start, end) = client_net(entry)?;
            ensure!(
                ranges
                    .iter()
                    .all(|(left, right)| end < *left || start > *right),
                crate::language::Msg("server.apps.overlap")
            );
            ranges.insert((start, end));
        }
        Ok(())
    }
}

pub(crate) fn validate(cfg: &Config) -> Result<()> {
    match cfg.template.as_str() {
        "headscale" => {
            ensure!(
                cfg.domains.len() == 1
                    && cfg.publish == 0
                    && cfg.bind == 0
                    && cfg.ports.is_empty()
                    && !cfg.redirect_aliases
                    && !cfg.direct
                    && !cfg.direct_public
                    && cfg.dns.is_none(),
                crate::language::Msg("server.apps.headscale")
            );
            hostname(&cfg.domains[0])?;
        }
        "adguard-home" => {
            ensure!(
                cfg.bind >= 1024
                    && cfg.domains.is_empty()
                    && cfg.publish == 0
                    && !cfg.direct_public
                    && cfg.ports.is_empty(),
                crate::language::Msg("server.apps.adguard")
            );
            cfg.dns
                .as_ref()
                .ok_or(crate::language::Msg("server.apps.allowed_networks"))?
                .check()?;
        }
        _ => ensure!(
            cfg.dns.is_none(),
            crate::language::Msg("server.apps.adguard_only")
        ),
    }
    Ok(())
}

/// The executor owns the file and mount. Compose copies inline configs
/// into a writable layer, which cannot prove a read-only mount to clients.
pub(crate) fn headscale_config(cfg: &Config) -> Result<String> {
    ensure!(
        cfg.template == "headscale",
        crate::language::Msg("server.apps.headscale_template")
    );
    validate(cfg)?;
    Ok(include_str!("../templates/headscale/config.yaml")
        .replace("${ARIVO_DOMAIN}", &cfg.domains[0]))
}

pub(crate) fn write_config(dir: &Path, cfg: &Config) -> Result<()> {
    let (name, body) = match cfg.template.as_str() {
        "adguard-home" => {
            let access = cfg
                .dns
                .as_ref()
                .ok_or(crate::language::Msg("server.apps.dns"))?;
            access.check()?;
            ("Corefile", access.corefile())
        }
        "headscale" => ("headscale.yaml", headscale_config(cfg)?),
        _ => return Ok(()),
    };
    // Only the executor can traverse the release directory. The bind mount
    // must also be readable by the image's non-root UID.
    crate::util::write_atomic(&dir.join(name), body, 0o444)
}

pub(crate) fn render(model: &mut Value, cfg: &Config) -> Result<()> {
    validate(cfg)?;
    match cfg.template.as_str() {
        "headscale" => {
            let source = format!(
                "headscale-{}",
                &crate::util::digest(headscale_config(cfg)?)[..16]
            );
            model["services"]["app"]
                .as_object_mut()
                .ok_or(crate::language::Msg("server.apps.missing_headscale"))?
                .remove("ports");
            model["services"]["app"]["configs"] =
                json!([{"source":source,"target":"/etc/headscale/config.yaml"}]);
            model["configs"] = json!({ (source): {"file":"./headscale.yaml"} });
        }
        "adguard-home" => {
            let access = cfg
                .dns
                .as_ref()
                .ok_or(crate::language::Msg("server.apps.dns"))?;
            // Change the service's config reference as well as the file, so
            // Compose recreates the gate on allow-list changes.
            let acl = format!("acl-{}", &crate::util::digest(access.corefile())[..16]);
            let mut bindings = cfg.mappings();
            for protocol in ["tcp", "udp"] {
                bindings.push(format!("{}:53:1053/{protocol}", access.address));
            }
            let app = model["services"]["app"]
                .as_object_mut()
                .ok_or(crate::language::Msg("server.apps.missing_adguard"))?;
            app.remove("ports");
            app.remove("environment");
            app.insert("network_mode".into(), json!("service:dns"));
            ensure!(
                model["services"]["dns"].is_object()
                    && model["services"]["dns"].get("network_mode").is_none(),
                crate::language::Msg("server.apps.missing_acl")
            );
            model["services"]["dns"]["ports"] = json!(bindings);
            model["services"]["dns"]["configs"] =
                json!([{"source":acl,"target":"/etc/coredns/Corefile"}]);
            model["configs"] = json!({ (acl): {"file":"./Corefile"} });
        }
        _ => {}
    }
    Ok(())
}

fn devices(rows: &[Value]) -> BTreeSet<(String, Ipv4Addr)> {
    let mut result = BTreeSet::new();
    for row in rows {
        let name = field(row, "ifname");
        if !device(name) {
            continue;
        }
        for entry in row["addr_info"].as_array().into_iter().flatten() {
            if let Ok(ip) = field(entry, "local").parse::<Ipv4Addr>()
                && private(ip)
            {
                result.insert((name.to_owned(), ip));
            }
        }
    }
    // Docker binds a specific local IP. An address shared between multiple
    // interfaces would be an ambiguous choice for the administrator.
    let mut seen = BTreeSet::new();
    let repeated = result
        .iter()
        .filter_map(|(_, a)| (!seen.insert(*a)).then_some(*a))
        .collect::<BTreeSet<_>>();
    result.retain(|(_, addr)| !repeated.contains(addr));
    result
}
fn interfaces() -> Result<BTreeSet<(String, Ipv4Addr)>> {
    let result = std::process::Command::new("/usr/sbin/ip")
        .args(["-j", "-4", "address", "show", "up", "scope", "global"])
        .env_clear()
        .output()
        .map_err(|e| crate::language::Msg("server.apps.iproute").because(e))?;
    ensure!(
        result.status.success() && result.stdout.len() <= 1024 * 1024,
        crate::language::Msg("server.apps.interface_check")
    );
    Ok(devices(&serde_json::from_slice::<Vec<Value>>(
        &result.stdout,
    )?))
}

fn occupancy(addr: Ipv4Addr, port: u16, owner: &str, reservations: &[Reservation]) -> (bool, bool) {
    if let Some(record) = reservations
        .iter()
        .find(|r| r.dns.as_ref().is_some_and(|dns| dns.address == addr))
    {
        if record.owner != owner {
            return (true, true);
        }
        if record.running {
            return (false, false);
        }
    }
    let tcp = TcpListener::bind((addr, port)).is_err();
    let udp = UdpSocket::bind((addr, port)).is_err();
    (tcp, udp)
}
pub(crate) async fn options(root: &Path, owner: &str) -> Result<Value> {
    let reserved = runtime::reservations(root)?;
    let listeners = crate::ports::dns_listeners(root).await;
    let choices = interfaces()?
        .into_iter()
        .map(|(interface, address)| {
            let (mut tcp,mut udp)=occupancy(address,53,owner,&reserved);
            let held=reserved.iter().find(|r|r.dns.as_ref().is_some_and(|rule|rule.address==address));
            let mut owners=std::collections::BTreeMap::new();
            if let Some(record)=held.filter(|r|r.owner!=owner){
                owners.insert(record.owner.clone(),crate::language::Text::literal(&record.owner));
            }
            if !held.is_some_and(|r|r.owner==owner && r.running){
                for (host,protocol,label) in &listeners{
                    if host.is_unspecified() || *host==address {
                        tcp|=protocol=="tcp";
                        udp|=protocol=="udp";
                        owners.insert(label.english(),label.clone());
                    }
                }
            }
            json!({"interface":interface,"address":address,"tcp_busy":tcp,"udp_busy":udp,"owners":owners.keys().collect::<Vec<_>>(),"owners_labels":owners.values().collect::<Vec<_>>() })
        })
        .collect::<Vec<_>>();
    Ok(json!({"interfaces":choices}))
}

pub(crate) fn check_binding(cfg: &Config, reservations: &[Reservation]) -> Result<()> {
    if cfg.template != "adguard-home" {
        return Ok(());
    }
    validate(cfg)?;
    let dns = cfg
        .dns
        .as_ref()
        .ok_or(crate::language::Msg("server.apps.dns_binding"))?;
    ensure!(
        interfaces()?.contains(&(dns.interface.clone(), dns.address)),
        crate::language::Msg("server.apps.address_changed")
    );
    let (tcp, udp) = occupancy(dns.address, 53, &cfg.id(), reservations);
    let used = match (tcp, udp) {
        (false, false) => return Ok(()),
        (true, true) => bail!(crate::language::Text {
            key: "server.network.dns_both",
            args: serde_json::json!({"address":dns.address.to_string()})
        }),
        (true, false) => "TCP",
        (false, true) => "UDP",
    };
    bail!(crate::language::Text {
        key: "server.checks.dns_port",
        args: serde_json::json!({"used": used.to_string(),"address": dns.address.to_string()})
    })
}

pub(crate) fn existing_settings(bytes: &[u8]) -> Result<()> {
    let config: Value = serde_saphyr::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.apps.adguard_config")))?;
    ensure!(
        config["http"]["address"] == "0.0.0.0:3000"
            && config["dns"]["port"] == 5353
            && config["dns"]["bind_hosts"] == json!(["127.0.0.1"])
            && config["users"].as_array().is_some_and(|a| !a.is_empty()
                && a.iter().all(|u| !field(u, "name").is_empty()
                    && field(u, "password").parse::<bcrypt::HashParts>().is_ok())),
        crate::language::Msg("server.apps.restore_bindings")
    );
    Ok(())
}

// The installer never listens. Seed the verified, local Compose volume before
// starting either service, and never replace settings from a prior release.
pub(crate) fn seed(directory: &Path, password: &str) -> Result<()> {
    let path = directory.join("AdGuardHome.yaml");
    if path.try_exists()? {
        let bytes = runtime::read_limited(&path, 4 * 1024 * 1024)?;
        return existing_settings(&bytes);
    }
    ensure!(
        (16..=72).contains(&password.len()),
        crate::language::Msg("server.apps.admin_password")
    );
    let hash = bcrypt::hash(password, bcrypt::DEFAULT_COST)
        .map_err(|e| crate::language::Msg("server.apps.adguard_login").because(e))?;
    let config = json!({
        "schema_version":35,
        "http":{"address":"0.0.0.0:3000"},
        "users":[{"name":"admin","password":hash}],
        "dns":{"bind_hosts":["127.0.0.1"],"port":5353,"use_private_ptr_resolvers":false},
        "log":{"enabled":false}
    });
    let mut tmp = tempfile::NamedTempFile::new_in(directory)?;
    tmp.write_all(&serde_json::to_vec_pretty(&config)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .map_err(|e| crate::language::Msg("server.apps.adguard_changed").because(e))?;
    Ok(())
}

pub(crate) async fn initialize(root: &Path, item: &Deployment) -> Result<()> {
    validate(&item.config)?;
    crate::broker::output(
        crate::containers::compose_cmd(root, item).args([
            "create",
            "--no-build",
            "--pull",
            "never",
        ]),
        60,
        1024 * 1024,
    )
    .await
    .map_err(|e| crate::language::Msg("server.apps.adguard_containers").because(e))?;
    let key = item.config.runtime();
    let (_, path) = crate::uninstall::volume_stamp(&key, &format!("{key}_settings")).await?;
    let password = item
        .config
        .env
        .get("ADMIN_PASSWORD")
        .ok_or(crate::language::Msg("server.apps.set_password"))?;
    seed(&path, password)
}

pub(crate) async fn https(root: &Path, cfg: &Config) -> Result<()> {
    validate(cfg)?;
    let host = cfg
        .domains
        .first()
        .ok_or(crate::language::Msg("server.apps.headscale_domain"))?;
    let (_, https) = crate::routes::listener_ports()?;
    let mut client = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .resolve(host, SocketAddr::from((Ipv4Addr::LOCALHOST, https)));
    if host.ends_with(".test") {
        client = client.add_root_certificate(reqwest::Certificate::from_pem(
            crate::gateway_tls::authority(root)?.as_bytes(),
        )?);
    } else if std::env::var_os("ARIVO_TRAEFIK_CA_SERVER").is_some()
        && let Some(file) = std::env::var_os("ARIVO_PROXY_CA_CERT")
    {
        client = client.add_root_certificate(reqwest::Certificate::from_pem(&fs::read(file)?)?);
    }
    let result = client
        .build()?
        .get(format!("https://{host}:{https}/health"))
        .header("Host", host)
        .header("x-arivo-probe", "1")
        .send()
        .await
        .map_err(|e| crate::language::Msg("server.apps.headscale_https").because(e))?;
    ensure!(
        result.status().is_success(),
        crate::language::Msg("server.apps.headscale_ready")
    );
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/network_templates.rs"]
mod tests;
