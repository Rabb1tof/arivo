//! Only the broker knows which listeners belong to this node. A caller names
//! the panel or an instance, never an address, port, or firewall command.
use super::{Route, check_port, list, listener_ports};
use crate::{
    broker::{output, program},
    install, runtime,
    util::digest,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::IpAddr,
    path::Path,
};

const RULES: &str = concat!(
    include_str!(concat!(env!("OUT_DIR"), "/ufw.sh")),
    "\narivo_ufw_routes \"$@\""
);
const PRUNE: &str = concat!(
    include_str!(concat!(env!("OUT_DIR"), "/ufw.sh")),
    "\narivo_firewall_dir=$1\nshift\narivo_ufw_prune \"$@\""
);

fn listeners<'a>(routes: impl Iterator<Item = &'a Route>) -> Result<BTreeSet<u16>> {
    let mut ports = BTreeSet::new();
    for route in routes.filter(|r| !r.external) {
        if let Some(raw) = route.host.strip_prefix(':') {
            let port = raw.parse()?;
            check_port(port)?;
            ports.insert(port);
        } else if route.tcp && listener_ports()? == (80, 443) {
            ports.insert(443);
        } else if !route.host.ends_with(".test") && listener_ports()? == (80, 443) {
            ports.extend([80, 443]);
        }
    }
    Ok(ports)
}

pub(crate) fn has_receipts(config: &Path) -> bool {
    fs::read_dir(config).is_ok_and(|mut dir| {
        dir.any(|entry| {
            entry.is_ok_and(|e| e.file_name().to_string_lossy().starts_with("ufw-route-"))
        })
    })
}

/// Dropping an address must not leave the next service on this port exposed.
/// Stopped instances retain their reservations until explicitly unpublished.
/// Failure here must not roll back an already committed proxy configuration.
pub(crate) async fn prune(config: &Path, all: &BTreeMap<String, Route>) {
    if !has_receipts(config) {
        return;
    }
    let Ok(keep) = listeners(all.iter().filter(|(k, r)| *k == &r.host).map(|(_, r)| r)) else {
        return;
    };
    prune_except(config, &keep).await;
}

async fn prune_except(config: &Path, keep: &BTreeSet<u16>) {
    if output(
        program("/bin/sh")
            .args(["-ec", PRUNE, "arivo-prune"])
            .arg(config)
            .args(keep.iter().map(u16::to_string)),
        30,
        128 * 1024,
    )
    .await
    .is_err()
    {
        eprintln!(
            "Arivo: {}",
            crate::language::Msg("server.network.remaining")
        );
    }
}
/// Direct bindings never go into the gateway's routing table. Keep an
/// explicitly opened rule while the native service is stopped.
pub(crate) async fn after_direct_change(root: &Path) {
    if has_receipts(Path::new("/etc/arivo"))
        && matches!(
            crate::gateway::engine(root),
            Ok(crate::gateway::Engine::None)
        )
        && let Ok(all) = runtime::reservations(root)
    {
        let keep = all
            .iter()
            .filter(|r| r.direct_public && r.method == crate::deploy::Method::Systemd)
            .map(|r| r.published)
            .collect();
        prune_except(Path::new("/etc/arivo"), &keep).await;
    }
}

fn plan(
    ip: IpAddr,
    routes: &[&Route],
    ports: &BTreeSet<u16>,
    raw: &str,
    confirmation: Option<&str>,
) -> Result<Value> {
    let mut missing = Vec::new();
    let mut manual = Vec::new();
    if matches!(raw.trim(), "inactive" | "permissive") {
        ensure!(
            confirmation.is_none(),
            crate::language::Msg("server.gateway.ufw_changed")
        );
        return Ok(json!({"state":raw.trim()}));
    }
    let mut seen = BTreeSet::new();
    for line in raw.lines() {
        let (p, state) = line
            .split_once(' ')
            .ok_or(crate::language::Msg("server.gateway.ufw_empty"))?;
        let port = p.parse::<u16>()?;
        ensure!(
            ports.contains(&port) && seen.insert(port),
            crate::language::Msg("server.gateway.ufw_port")
        );
        match state {
            "missing" => missing.push(port),
            "restricted" | "custom" => manual.push(port),
            "existing" => (),
            _ => anyhow::bail!(crate::language::Msg("server.gateway.ufw_state")),
        }
    }
    ensure!(
        &seen == ports,
        crate::language::Msg("server.gateway.ufw_incomplete")
    );
    let key = digest(serde_json::to_vec(&(ip, routes, &missing, &manual))?);
    if let Some(value) = confirmation {
        ensure!(
            value == key && !missing.is_empty(),
            crate::language::Msg("server.gateway.ufw_address")
        );
    }
    Ok(json!({"state":"active","key":key,"ip":ip,"ports":missing,"manual":manual}))
}

pub(crate) async fn review(root: &Path, target: &str, confirmation: Option<&str>) -> Result<Value> {
    let _guard = runtime::lock(root)?;
    let table = list(root)?;
    let routes: Vec<_> = table
        .values()
        .filter(|r| r.instance == target && r.enabled && !r.external)
        .collect();
    let mut ports = listeners(routes.iter().copied())?;
    let engine = crate::gateway::engine(root)?;
    let direct = engine == crate::gateway::Engine::None;
    if direct {
        ports.clear();
        if let Ok(item) = runtime::active(root, target)
            && item.config.method == crate::deploy::Method::Systemd
            && item.config.direct_public
            && item.config.direct
            && item.runtime.running
            && item.config.publish == item.config.port
        {
            check_port(item.config.publish)?;
            // Docker's own NAT rules can bypass UFW. Only offer a direct
            // host rule for a verified native listener.
            runtime::verify_running(&item).await?;
            ports.insert(item.config.publish);
        }
    }
    if ports.is_empty() || (!direct && !crate::gateway::running(engine)) {
        ensure!(
            confirmation.is_none(),
            crate::language::Msg("server.gateway.address_changed")
        );
        return Ok(json!({"state":"unmanaged"}));
    }
    let Some(ip) = install::local_ip().filter(|ip| ip.is_ipv4() && install::candidate(*ip)) else {
        ensure!(
            confirmation.is_none(),
            crate::language::Msg("server.gateway.public_changed")
        );
        return Ok(json!({"state":"private"}));
    };
    let address = ip.to_string();
    let raw = output(
        program("/bin/sh")
            .args(["-ec", RULES, "arivo-ufw", &address, "inspect"])
            .args(ports.iter().map(u16::to_string)),
        10,
        4096,
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.ufw_read").because(e))?;
    let identity = |key: &str| digest(format!("{target}\n{key}"));
    let mut result = plan(
        ip,
        &routes,
        &ports,
        std::str::from_utf8(&raw)?,
        if direct { None } else { confirmation },
    )?;
    if direct {
        if let Some(key) = result["key"].as_str() {
            result["key"] = json!(identity(key));
        }
        ensure!(
            confirmation.is_none_or(|key| result["key"] == key
                && result["ports"].as_array().is_some_and(|p| !p.is_empty())),
            crate::language::Msg("server.gateway.ufw_address")
        );
    }
    if confirmation.is_some() {
        let selected: Vec<u16> = serde_json::from_value(result["ports"].clone())?;
        let added = output(
            program("/bin/sh")
                .args(["-ec", RULES, "arivo-ufw", &address, "apply"])
                .args(selected.iter().map(u16::to_string)),
            25,
            4096,
        )
        .await
        .map_err(|e| crate::language::Msg("server.gateway.ufw_open").because(e))?;
        ensure!(
            std::str::from_utf8(&added)?
                == selected
                    .iter()
                    .map(|p| format!("{p} added\n"))
                    .collect::<String>(),
            crate::language::Msg("server.gateway.ufw_changed")
        );
        result["applied"] = json!(true);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn route(host: &str) -> Route {
        Route {
            host: host.to_string(),
            instance: "site:prod".into(),
            target: "127.0.0.1:8000".into(),
            redirect_to: None,
            paths: Default::default(),
            enabled: true,
            tcp: false,
            binding_port: None,
            editor: None,
            external: false,
        }
    }
    #[tokio::test]
    async fn review_accepts_only_committed_managed_listeners_and_fresh_consent() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert_eq!(
            review(root.path(), "site:prod", None).await?["state"],
            "unmanaged"
        );
        assert!(
            review(root.path(), "site:prod", Some("stale"))
                .await
                .is_err()
        );
        assert!(!has_receipts(root.path()));
        fs::write(root.path().join("ufw-route-18080"), b"")?;
        assert!(has_receipts(root.path()));
        let mut ext = route("external.example.com");
        ext.external = true;
        let local = route("demo.test");
        assert!(listeners([&ext, &local].into_iter())?.is_empty());
        assert!(listeners([&route(":22")].into_iter()).is_err());
        let port = route(":18080");
        prune(
            root.path(),
            &BTreeMap::from([(":18080".to_owned(), port.clone())]),
        )
        .await;
        assert!(root.path().join("ufw-route-18080").is_file());
        let routes = [&port];
        let ports = listeners(routes.into_iter())?;
        let ip = "192.0.2.7".parse()?;
        let value = plan(ip, &routes, &ports, "18080 missing\n", None)?;
        let key = value["key"].as_str();
        assert_eq!(value["ports"], json!([18080]));
        assert_eq!(plan(ip, &routes, &ports, "18080 missing", key)?, value);
        assert!(plan(ip, &routes, &ports, "18080 restricted", key).is_err());
        assert!(plan(ip, &routes, &ports, "22 missing", None).is_err());
        assert!(plan(ip, &routes, &ports, "", None).is_err());
        assert!(plan("192.0.2.8".parse()?, &routes, &ports, "18080 missing", key).is_err());
        assert_eq!(
            plan(ip, &routes, &ports, "18080 custom", None)?["manual"],
            json!([18080])
        );
        assert!(plan(ip, &routes, &ports, "inactive", key).is_err());
        assert_eq!(
            plan(ip, &routes, &ports, "18080 existing", None)?["ports"],
            json!([])
        );
        prune(&root.path().join("empty"), &BTreeMap::new()).await;
        Ok(())
    }
}
