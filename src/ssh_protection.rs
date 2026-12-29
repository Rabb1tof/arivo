//! SSH protection is opt-in. The executor exposes structured observations
//! only. The hub owns durable grouping and the existing notification routes.
use crate::{
    broker::{self, output, program},
    fleet::Fleet,
    node::Node,
    notify::Notifications,
    now,
    util::{digest, field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    time::Duration,
};
use uuid::Uuid;

#[path = "ssh_protection_fail2ban.rs"]
mod jail;
#[path = "ssh_protection_alerts.rs"]
mod watch;
pub(crate) use watch::{alerts, monitor};

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Event {
    at: i64,
    ip: IpAddr,
    accepted: bool,
    root: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    at: i64,
    // None is different from a working journal with zero matching records.
    journal: Option<Vec<Event>>,
    partial: bool,
    keys: Option<Vec<(String, Uuid, i64)>>,
}

fn event(line: &[u8], names: bool) -> Option<Event> {
    let raw: Value = serde_json::from_slice(line).ok()?;
    if !matches!(field(&raw, "_COMM"), "sshd" | "sshd-session" | "sshd-auth") {
        return None;
    }
    let message = field(&raw, "MESSAGE");
    // PAM and "Invalid user" diagnostics frequently accompany the same
    // failed authentication. Count the daemon's final decisions only.
    if !(message.starts_with("Accepted ") || message.starts_with("Failed ")) {
        return None;
    }
    let row = broker::security_event("ssh", line)?;
    let accepted = row["outcome"] == "accepted";
    Some(Event {
        at: row["ts"].as_i64()?,
        ip: field(&row, "ip").parse::<IpAddr>().ok()?.to_canonical(),
        accepted,
        root: accepted && row["login"] == "root",
        login: row["login"]
            .as_str()
            .filter(|v| names && accepted && crate::ssh_access::valid_login(v))
            .map(str::to_owned),
    })
}

async fn journal(since: i64, names: bool) -> Result<(Vec<Event>, bool)> {
    let probe = output(
        program("/usr/bin/journalctl").args([
            "--no-pager",
            "--lines=1",
            "--output=json",
            "--output-fields=__REALTIME_TIMESTAMP",
        ]),
        4,
        16384,
    )
    .await?;
    ensure!(
        serde_json::from_slice::<Value>(&probe)
            .is_ok_and(|v| v.get("__REALTIME_TIMESTAMP").is_some()),
        "Системный журнал не подтверждён"
    );
    let raw = output(
        program("/usr/bin/journalctl").args([
            "--no-pager",
            "--lines=1025",
            "--output=json",
            "--output-fields=MESSAGE,_COMM",
            "--since",
            &format!("@{since}"),
            "--unit=ssh.service",
            "--unit=sshd.service",
            "--unit=ssh@*.service",
        ]),
        6,
        4 * 1024 * 1024,
    )
    .await?;
    let lines = raw
        .split(|c| *c == b'\n')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let partial = lines.len() > 1024;
    Ok((
        lines
            .into_iter()
            .skip(usize::from(partial))
            .filter_map(|line| event(line, names))
            .collect(),
        partial,
    ))
}

async fn sample(data: &Value) -> Snapshot {
    let at = now();
    let since = data["since"]
        .as_i64()
        .unwrap_or(at - 600)
        .clamp(at - 86400, at);
    let read = if data["journal"] == false {
        None
    } else {
        journal(since, data["login_names"] == true).await.ok()
    };
    let partial = read.as_ref().is_some_and(|(_, partial)| *partial);
    let keys = if data["keys"] == true {
        crate::ssh_access::expirations(since, at + 86400).ok()
    } else {
        Some(Vec::new())
    };
    Snapshot {
        at,
        journal: read.map(|(events, _)| events),
        partial,
        keys,
    }
}

pub(crate) async fn executor(op: &str, data: &Value) -> Result<Value> {
    match op {
        "ssh-protection-sample" => Ok(json!(sample(data).await)),
        "ssh-protection" | "ssh-protection-plan" | "ssh-protection-apply" => {
            jail::execute(op, data).await
        }
        _ => bail!("Неизвестная операция защиты SSH"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observations_never_forward_free_form_text_or_authentication_secrets() -> Result<()> {
        for (line, success, is_root) in [
            (
                "Accepted publickey for root from 203.0.113.1 port 50011 ssh2: ED25519 SHA256:private-blob",
                true,
                true,
            ),
            (
                "Accepted password for operator from 2001:db8::1 port 50012 ssh2",
                true,
                false,
            ),
            (
                "Failed password for invalid user leaked-password from 203.0.113.4 port 50013 ssh2",
                false,
                false,
            ),
        ] {
            let raw = serde_json::to_vec(
                &json!({"_COMM":"sshd","MESSAGE":line,"__REALTIME_TIMESTAMP":"1730012345000000"}),
            )?;
            let item = event(&raw, false).unwrap();
            let detailed = event(&raw, true).unwrap();
            if success {
                assert_eq!(
                    detailed.login.as_deref(),
                    Some(if is_root { "root" } else { "operator" })
                );
            } else {
                assert!(detailed.login.is_none());
            }
            assert_eq!(item.accepted, success);
            assert_eq!(item.root, is_root);
            let public = serde_json::to_string(&item)?;
            assert!(
                !public.contains("private-blob")
                    && !public.contains("leaked-password")
                    && !public.contains("operator")
            );
        }
        for (comm, msg) in [
            ("other", "Accepted publickey for root from 203.0.113.1"),
            ("sshd", "Invalid user guest from 192.0.2.1"),
            ("sshd", "Failed password for anna from forged.name"),
        ] {
            assert!(
                event(&serde_json::to_vec(
                    &json!({"_COMM":comm,"MESSAGE":msg,"__REALTIME_TIMESTAMP":"1730012345000000"})
                )?,true)
                .is_none()
            );
        }
        Ok(())
    }
}
