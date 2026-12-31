//! Per-node port inventory and explicit, reversible UFW changes. The broker
//! serializes mutations and owns confirmation, cancellation and recovery.
#[path = "ports_inventory.rs"]
mod inventory;
#[path = "ports_ufw.rs"]
mod ufw;

use crate::{
    language::{Msg, Text},
    netchange::{self, approval},
    util::digest,
};
use anyhow::{Context, Result, bail, ensure};
use inventory::Inventory;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, net::IpAddr, path::Path};
pub(crate) use ufw::rollback_rules;
use ufw::{Change, Firewall, Plan, Rule, contains, ranges};

/// Include both kernel-only Docker publications and local resolvers. Never
/// expose process arguments or unrelated sockets in the DNS address picker.
pub(crate) async fn dns_listeners(root: &Path) -> Vec<(std::net::Ipv4Addr, String, String)> {
    inventory::inspect(root, Path::new("/"))
        .await
        .listeners
        .into_iter()
        .filter_map(|listener| {
            let IpAddr::V4(address) = listener.ip()? else {
                return None;
            };
            (listener.port == 53).then(|| {
                (
                    address,
                    listener.protocol.clone(),
                    listener.label().to_string(),
                )
            })
        })
        .collect()
}

pub(crate) async fn for_unit(name: &str) -> Result<Value> {
    let mut list = BTreeSet::new();
    for (family, flag) in ["-4", "-6"].into_iter().enumerate() {
        let raw = crate::broker::output(
            crate::broker::program("/usr/bin/ss").args(["-H", "-lntup", flag]),
            5,
            2 * 1024 * 1024,
        )
        .await?;
        for entry in String::from_utf8_lossy(&raw)
            .lines()
            .filter_map(|line| inventory::socket(line, family, Path::new("/proc")))
        {
            if entry.service == name {
                list.insert((entry.protocol, entry.address, entry.port));
            }
        }
    }
    Ok(json!(list.into_iter().take(128).map(|(protocol,address,port)|json!({"protocol":protocol,"address":address,"port":port})).collect::<Vec<_>>()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    source: IpAddr,
    port: u16,
    protocol: String,
    destination: Option<IpAddr>,
}

// Evaluate only the visible UFW input chain. No network request is sent to
// either address. A conditional rule must not become an unconditional verdict.
fn check(fw: &Firewall, info: &Inventory, query: Check) -> Result<Value> {
    let Check {
        source,
        port,
        protocol,
        destination,
    } = query;
    ensure!(
        port > 0 && matches!(protocol.as_str(), "tcp" | "udp"),
        crate::language::Msg("server.gateway.port_protocol")
    );
    let family = usize::from(source.is_ipv6());
    if let Some(ip) = destination {
        ensure!(
            ip.is_ipv6() == source.is_ipv6(),
            crate::language::Msg("server.gateway.family")
        );
    }
    let mut warnings = info.warnings.clone();
    let mut bound = false;
    for l in &info.listeners {
        if l.port == port
            && l.protocol == protocol
            && l.family == family
            && l.ip()
                .is_some_and(|ip| ip.is_unspecified() || destination.is_none_or(|d| d == ip))
        {
            if !l.container.is_empty() {
                warnings.push(Msg("server.port.bypass").into());
            }
            if l.ip().is_some_and(|ip| !ip.is_loopback()) {
                bound = true;
            }
        }
    }
    if !bound {
        warnings.push(Msg("server.port.not_bound").into());
    }
    let mut id = None;
    let mut decision = "unknown";
    if let Some(key) = fw.reason {
        warnings.push(Msg(key).presentation());
    } else if source.is_loopback() || source.is_unspecified() {
        warnings.push(Msg("server.port.source").into());
    } else if family == 1 && !fw.ipv6 {
        warnings.push(Msg("server.port.v6_off").into());
    } else {
        decision = &fw.default;
        for r in &fw.rules {
            if r.family != family
                || !r.incoming()
                || !(r.protocol == protocol || r.protocol == "any")
            {
                continue;
            }
            if ufw::network(&r.source).is_err()
                || ufw::network(&r.destination).is_err()
                || (r.port != "any" && ranges(&r.port).is_err())
            {
                decision = "unknown";
                warnings.push(Msg("server.port.nonstandard").into());
                break;
            }
            if !r.matches(port, &protocol)
                || !contains(&r.source, source)
                || destination.is_some_and(|ip| !contains(&r.destination, ip))
            {
                continue;
            }
            id = Some(r.id());
            if r.direction != "in"
                || r.source_port != "any"
                || (destination.is_none() && !r.destination.ends_with("/0"))
            {
                decision = "unknown";
                warnings.push(Msg("server.port.conditional").into());
            } else {
                decision = &r.policy;
            }
            break;
        }
    }
    let mut row = json!({"decision":decision,"rule":id});
    attach(&mut row, "warnings", &warnings);
    Ok(row)
}

// A disabled or absent UFW cannot attest to reachability. It requires a
// separate acknowledgement and a real trial login. An active firewall still
// requires an explicit matching rule, even if its default policy is allow.
pub(crate) async fn ssh_port_rule(
    #[cfg(test)] paths: (&Path, &str),
    source: IpAddr,
    destination: IpAddr,
    port: u16,
) -> Result<Option<String>> {
    #[cfg(test)]
    let host = ufw::Host {
        etc: paths.0,
        binary: paths.1,
    };
    #[cfg(not(test))]
    let host = ufw::host();
    let config = host.etc.join("ufw/ufw.conf");
    let missing = matches!(fs::symlink_metadata(host.binary),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
    let fw = host.read().await;
    if missing || fw.inactive {
        let disabled = match fs::read_to_string(&config) {
            Ok(raw) => raw
                .lines()
                .map(str::trim)
                .filter(|s| s.starts_with("ENABLED="))
                .eq(["ENABLED=no"]),
            Err(error) => missing && error.kind() == std::io::ErrorKind::NotFound,
        };
        ensure!(
            disabled,
            crate::language::Msg("server.gateway.ufw_mismatch")
        );
        return Ok(None);
    }
    ensure!(
        fw.active && fw.reason.is_none(),
        crate::language::Msg("server.gateway.ufw_unknown")
    );
    let result = check(
        &fw,
        &Inventory::default(),
        Check {
            source,
            port,
            protocol: "tcp".into(),
            destination: Some(destination),
        },
    )?;
    Ok(Some(
        result["rule"]
            .as_str()
            .filter(|_| result["decision"] == "allow")
            .context(crate::language::Msg("server.gateway.ufw_ssh"))?
            .to_owned(),
    ))
}

// Direct invitations bind the hub's IPv4 listener. There is no source IP
// at invitation time, so only an unconditional rule can decide the outcome.
fn agent_access(fw: &Firewall, port: u16) -> &'static str {
    if !fw.active || fw.reason.is_some() || !fw.unknown.is_empty() {
        return "unknown";
    }
    let decision = |policy: &str| match policy {
        "deny" | "reject" => "blocked",
        "allow" => "allow",
        "limit" => "conditional",
        _ => "unknown",
    };
    for r in &fw.rules {
        if r.family != 0 || !r.incoming() || r.protocol == "udp" {
            continue;
        }
        if !matches!(r.protocol.as_str(), "tcp" | "any")
            || r.port != "any" && ranges(&r.port).is_err()
        {
            return "unknown";
        }
        if !r.matches(port, "tcp") {
            continue;
        }
        if r.direction != "in"
            || r.source_port != "any"
            || r.destination != "0.0.0.0/0"
            || r.source != "0.0.0.0/0"
        {
            return "conditional";
        }
        return decision(&r.policy);
    }
    decision(&fw.default)
}

fn attach(row: &mut Value, field: &str, messages: &[Text]) {
    row[field] = json!(messages.iter().map(Text::to_string).collect::<Vec<_>>());
    if !messages.is_empty() {
        row[format!("{field}_labels")] = json!(messages);
    }
}

fn view(fw: &Firewall, info: &Inventory, owner_dir: &Path) -> Result<Value> {
    let mut data = json!({"listeners":info.listeners,"apps":{},"udp_apps":info.udp_apps});
    for (port, entries) in &info.apps {
        let labels = approval::ordered(entries.iter().cloned())?
            .into_values()
            .collect::<Vec<_>>();
        let key = port.to_string();
        data["apps"][&key] = json!(labels.iter().map(Text::to_string).collect::<Vec<_>>());
        // User IDs, hosts, and SSH must remain literal across languages.
        if labels
            .iter()
            .any(|label| label.key != "server.value.literal")
        {
            data["app_labels"][&key] = json!(labels);
        }
    }
    attach(&mut data, "warnings", &info.warnings);
    data["active"] = json!(fw.active);
    data["default"] = json!(fw.default);
    data["ipv6"] = json!(fw.ipv6);
    data["reason"] = json!("");
    if let Some(reason) = fw.reason {
        data["reason"] = json!(Msg(reason));
        data["labels"]["reason"] = json!(Msg(reason).presentation());
    }
    data["unknown"] = json!(fw.unknown);
    for (row, l) in data["listeners"]
        .as_array_mut()
        .ok_or(crate::language::Msg("server.gateway.sockets"))?
        .iter_mut()
        .zip(&info.listeners)
    {
        row["local"] = json!(l.ip().is_some_and(|ip| ip.is_loopback()));
        row["rules"] = json!(
            fw.rules
                .iter()
                .filter(|r| r.family == l.family
                    && r.matches(l.port, &l.protocol)
                    && l.ip()
                        .is_some_and(|ip| ip.is_unspecified() || contains(&r.destination, ip)))
                .map(Rule::id)
                .collect::<Vec<_>>()
        );
    }
    let mut rules = Vec::new();
    for r in &fw.rules {
        let mut row = serde_json::to_value(r)?;
        row["id"] = json!(r.id());
        let owner = r.owner(owner_dir);
        row["owner"] = json!(owner);
        row["labels"]["owner"] = json!(owner.presentation());
        row["editable"] = json!(fw.editable(r));
        rules.push(row);
    }
    data["rules"] = Value::Array(rules);
    Ok(data)
}

fn overlap(a: &Rule, b: &Rule) -> bool {
    if !a.incoming()
        || a.family != b.family
        || (a.protocol != b.protocol && a.protocol != "any" && b.protocol != "any")
    {
        return false;
    }
    for (x, y) in [(&a.source, &b.source), (&a.destination, &b.destination)] {
        if let (Ok((p, _)), Ok((q, _))) = (ufw::network(x), ufw::network(y))
            && !contains(x, q)
            && !contains(y, p)
        {
            return false;
        }
    }
    match (ranges(&a.port), ranges(&b.port)) {
        (Ok(offer), Ok(wanted)) => offer
            .iter()
            .any(|&(i, j)| wanted.iter().any(|&(a, b)| i <= b && j >= a)),
        _ => true,
    }
}

fn review(fw: &Firewall, info: &Inventory, plan: &Plan, machine: &str) -> Result<Value> {
    let rules: Vec<_> = plan.old.iter().chain(&plan.new).collect();
    let mut affected = vec![];
    let mut warnings = info.warnings.clone();
    for l in &info.listeners {
        if rules.iter().any(|r| {
            r.family == l.family
                && r.matches(l.port, &l.protocol)
                && l.ip()
                    .is_none_or(|ip| ip.is_unspecified() || contains(&r.destination, ip))
        }) {
            affected.push(Text {
                key: "server.port.listener",
                args: json!({"transport":l.protocol.to_uppercase(),
                "number":l.port.to_string(),"address":l.address,"service":l.label()}),
            });
            if !l.container.is_empty() {
                warnings.push(Msg("server.port.publish").into());
            }
            if l.ip().is_some_and(|ip| ip.is_loopback()) {
                warnings.push(Msg("server.port.local").into());
            }
        }
    }
    for (port, apps) in &info.apps {
        if rules.iter().any(|r| r.matches(*port, "tcp")) {
            for app in apps {
                affected.push(Text {
                    key: "server.port.app",
                    args: json!({"transport":"TCP","number":port.to_string(),"service":app}),
                });
            }
        }
    }
    for (port, apps) in &info.udp_apps {
        if rules.iter().any(|r| r.matches(*port, "udp")) {
            for app in apps {
                affected.push(Text::literal(format!("UDP {port} · {app}")));
            }
        }
    }
    if affected.is_empty() {
        warnings.push(Msg("server.port.absent").into());
    }
    if plan.receipt.is_some() {
        warnings.push(Msg("server.port.manual").into());
    }
    if plan.old.as_ref().is_some_and(|r| !r.profile.is_empty())
        && plan.new.iter().any(|r| r.profile.is_empty())
    {
        warnings.push(Msg("server.port.profile").into());
    }
    let overlap: Vec<_> = fw
        .rules
        .iter()
        .filter(|r| Some(*r) != plan.old.as_ref() && rules.iter().any(|s| overlap(r, s)))
        .map(Rule::summary)
        .collect();
    if !overlap.is_empty() {
        warnings.push(Msg("server.port.first").into());
    }
    let warnings = approval::ordered(warnings)?;
    let affected = approval::ordered(affected)?;
    let overlaps = overlap
        .iter()
        .map(approval::bytes)
        .collect::<Result<Vec<_>>>()?;
    let mut data = json!({"before":plan.old,"after":plan.new,"summary":approval::bytes(&plan.summary)?,
        "affected":affected.keys().collect::<Vec<_>>(),"overlap":overlaps,"warnings":warnings.keys().collect::<Vec<_>>(),"default":fw.default});
    data["key"] = json!(digest(serde_json::to_vec(&(
        machine, &fw.raw, fw.ipv6, &data
    ))?));
    // Language and metadata may change independently of the already reviewed decision.
    data["summary"] = json!(plan.summary.to_string());
    data["labels"]["summary"] = json!(plan.summary);
    attach(
        &mut data,
        "affected",
        &affected.into_values().collect::<Vec<_>>(),
    );
    attach(&mut data, "overlap", &overlap);
    attach(
        &mut data,
        "warnings",
        &warnings.into_values().collect::<Vec<_>>(),
    );
    Ok(data)
}

pub(crate) async fn verify_trial(etc: &Path, binary: &str, dir: &Path) -> Result<()> {
    let expected = crate::runtime::read_limited(&dir.join("ufw-ready"), 64)
        .context(crate::language::Msg("server.gateway.incomplete"))?;
    let current = ufw::Host { etc, binary }.read().await;
    ensure!(
        current.reason.is_none() && current.fingerprint()?.as_bytes() == expected,
        crate::language::Msg("server.gateway.ufw_cancelled")
    );
    Ok(())
}

pub async fn dispatch(root: &Path, op: &str, data: Value) -> Result<Value> {
    ensure!(
        matches!(op, "ports" | "ports-preview" | "ports-apply"),
        crate::language::Msg("server.gateway.ports_action")
    );
    let payload = data
        .as_object()
        .ok_or(crate::language::Msg("server.gateway.ports_check"))?;
    let host = ufw::host();
    let dir = host.etc.join("arivo");
    let applying = op == "ports-apply";
    if op == "ports"
        && let Some(number) = payload.get("agent_port")
    {
        let port = number
            .as_u64()
            .and_then(|v| u16::try_from(v).ok())
            .filter(|port| *port >= 1024 && payload.len() == 1)
            .context(crate::language::Msg("server.gateway.agent_port"))?;
        return Ok(json!({"port":port,"access":agent_access(&host.read().await,port)}));
    }
    let allowed = if op == "ports" {
        &["check"][..]
    } else {
        &["change", "key", "acknowledged", "request_id"]
    };
    ensure!(
        payload.keys().all(|key| allowed.contains(&key.as_str())),
        crate::language::Msg("server.gateway.unknown_field")
    );
    if applying {
        ensure!(
            data["acknowledged"] == true && data["key"].is_string(),
            crate::language::Msg("server.gateway.warning")
        );
    }
    let (fw, info) = tokio::join!(host.read(), inventory::inspect(root, Path::new("/")));
    if op == "ports" {
        if let Some(input) = data.get("check") {
            return check(
                &fw,
                &info,
                serde_json::from_value(input.clone())
                    .context(crate::language::Msg("server.gateway.client_ip"))?,
            );
        }
        let mut result = view(&fw, &info, &dir)?;
        result["pending"] = netchange::pending(root)?;
        result["dns"] = json!(
            crate::runtime::reservations(root)?
                .into_iter()
                .filter_map(|r| {
                    r.dns
                        .map(|dns| json!({"id":r.owner,"running":r.running,"dns":dns}))
                })
                .collect::<Vec<_>>()
        );
        result["time"] = json!(crate::now());
        return Ok(result);
    }
    let change: Change = serde_json::from_value(data["change"].clone())
        .context(crate::language::Msg("server.gateway.rule"))?;
    let plan = fw.plan(&change, &dir)?;
    let server = fs::read_to_string("/etc/machine-id")
        .context(crate::language::Msg("server.gateway.select_server"))?;
    let mut result = review(&fw, &info, &plan, &server)?;
    if applying && data["key"] != result["key"] {
        bail!(crate::language::Msg("server.gateway.rules_services"));
    }
    host.run(&fw, &plan, None).await?;
    if applying {
        let pending = netchange::begin(root, "ports", &plan.summary).await?;
        host.run(&fw, &plan, Some(&root.join(netchange::STATE)))
            .await?;
        result["pending"] = pending;
    }
    Ok(result)
}

#[cfg(test)]
#[path = "../tests/cases/ports.rs"]
pub(crate) mod tests;
