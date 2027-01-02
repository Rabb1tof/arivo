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
#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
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
pub(crate) use jail::port_sync;
#[path = "ssh_protection_alerts.rs"]
mod watch;
pub(crate) use watch::{alerts, inbox_watches, monitor};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LoginMethod {
    Publickey,
    Password,
    KeyboardInteractive,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Event {
    at: i64,
    ip: IpAddr,
    accepted: bool,
    root: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    invalid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    method: Option<LoginMethod>,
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

// A PID alone can be reused, even in a short polling interval. The boot
// and process identifiers are trusted journal fields, never message text.
type Connection = (Uuid, u32, IpAddr, u16);
const CORRELATION: i64 = 600;

fn closed_peer(message: &str) -> Option<(IpAddr, u16)> {
    let tail = message.strip_suffix(" [preauth]")?;
    if ![
        "Connection closed by ",
        "Connection reset by ",
        "Disconnected from ",
    ]
    .iter()
    .any(|prefix| tail.starts_with(prefix))
    {
        return None;
    }
    let mut fields = tail.split_ascii_whitespace().rev();
    let port = fields.next()?.parse::<u16>().ok()?;
    if port == 0 || fields.next()? != "port" {
        return None;
    }
    Some((fields.next()?.parse().ok()?, port))
}

fn event(line: &[u8], names: bool, pending: &mut BTreeMap<Connection, i64>) -> Option<Event> {
    let raw: Value = serde_json::from_slice(line).ok()?;
    if !broker::ssh_source(&raw)
        || !matches!(field(&raw, "_COMM"), "sshd" | "sshd-session" | "sshd-auth")
    {
        return None;
    }
    let message = field(&raw, "MESSAGE");
    let at = field(&raw, "__REALTIME_TIMESTAMP").parse::<i64>().ok()? / 1_000_000;
    let accepted = message.starts_with("Accepted ");
    let closed = closed_peer(message);
    let (ip, port) = closed.or_else(|| broker::ssh_peer(message))?;
    let ip = ip.to_canonical();
    let connection = || -> Option<Connection> {
        let boot = Uuid::parse_str(field(&raw, "_BOOT_ID")).ok()?;
        let pid = field(&raw, "_PID").parse().ok()?;
        (pid > 0 && !boot.is_nil()).then_some((boot, pid, ip, port))
    };
    if message.starts_with("Invalid user ") {
        pending.insert(connection()?, at);
        return None;
    }
    if closed.is_some() {
        // A preauth disconnect can be a probe. Count it only after an
        // unresolved invalid-user report from this exact connection.
        let started = pending.remove(&connection()?)?;
        if !(0..=CORRELATION).contains(&at.saturating_sub(started)) {
            return None;
        }
    } else if (accepted || message.starts_with("Failed ")) && message.contains(" for ") {
        // Each independent final decision counts. Ignore accompanying
        // diagnostics and do not count a later disconnect a second time.
        if let Some(key) = connection() {
            pending.remove(&key);
        }
    } else {
        return None;
    }
    // Export only confirmed, known methods. Never expose a raw log
    // fragment, a key fingerprint, or the source port as a server port.
    let (login, method) = if let Some(record) = message.strip_prefix("Accepted ") {
        let (kind, user) = record.rsplit_once(" from ")?.0.split_once(" for ")?;
        let method = match kind {
            "publickey" => Some(LoginMethod::Publickey),
            "password" => Some(LoginMethod::Password),
            "keyboard-interactive" | "keyboard-interactive/pam" => {
                Some(LoginMethod::KeyboardInteractive)
            }
            _ => None,
        };
        (Some(user), method)
    } else {
        (None, None)
    };
    Some(Event {
        at,
        ip,
        accepted,
        method,
        invalid: closed.is_some(),
        root: login == Some("root"),
        login: login
            .filter(|v| names && crate::ssh_access::valid_login(v))
            .map(str::to_owned),
    })
}

fn observations(raw: &[u8], names: bool) -> (Vec<Event>, bool) {
    let mut lines = raw
        .split(|c| *c == b'\n')
        .filter(|s| !s.is_empty())
        .take(1025)
        .collect::<Vec<_>>();
    // The sentinel is now the oldest entry. Parse chronologically so a
    // diagnostic and its final decision always arrive in connection order.
    let partial = lines.len() > 1024;
    lines.truncate(1024);
    let mut pending = BTreeMap::new();
    let events = lines
        .into_iter()
        .rev()
        .filter_map(|line| event(line, names, &mut pending))
        .collect();
    (events, partial)
}

fn journal_start(since: i64, clock: i64) -> i64 {
    // A disconnect inside the requested window can refer to an invalid
    // username logged before it. Bound correlation by the same day and
    // record cap, and return only events inside the requested interval.
    since
        .saturating_sub(CORRELATION)
        .max(clock.saturating_sub(86400))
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
        crate::language::Msg("server.ssh.journal")
    );
    let from = journal_start(since, now());
    let raw = broker::ssh_journal(
        1025,
        &format!("@{from}"),
        "MESSAGE,_COMM,_PID,_BOOT_ID",
        6,
        4 * 1024 * 1024,
    )
    .await?;
    let (mut events, partial) = observations(&raw, names);
    events.retain(|e| e.at >= since);
    Ok((events, partial))
}

async fn sample(data: &Value) -> Snapshot {
    let at = now();
    let since = data["since"]
        .as_i64()
        .unwrap_or(at - 600)
        .clamp(at - 86400, at);
    let mut read = if data["journal"] == false {
        None
    } else {
        journal(since, data["login_names"] == true).await.ok()
    };
    // Older hubs reject extra fields in the snapshot.
    if let Some((events, _)) = &mut read {
        for event in events {
            if data["failure_details"] != true {
                event.invalid = false;
            }
            if data["auth_method"] != true {
                event.method = None;
            }
        }
    }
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

pub(crate) async fn executor(root: &std::path::Path, op: &str, data: &Value) -> Result<Value> {
    match op {
        "ssh-protection-sample" => Ok(json!(sample(data).await)),
        "ssh-protection" | "ssh-protection-plan" | "ssh-protection-apply" => {
            jail::execute(root, op, data).await
        }
        _ => bail!(crate::language::Msg("server.ssh.protection")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(at: i64, pid: u32, message: impl AsRef<str>) -> String {
        json!({"_COMM":"sshd-session","_SYSTEMD_UNIT":"ssh@fixture.service","_PID":pid.to_string(),"_BOOT_ID":"1".repeat(32),
            "MESSAGE":message.as_ref(),"__REALTIME_TIMESTAMP":(at*1_000_000).to_string()})
        .to_string()
    }

    #[test]
    fn newest_journal_rows_win_but_connection_decisions_run_in_order() {
        let query = broker::ssh_query("@1700000000", "MESSAGE,_COMM,_PID,_BOOT_ID");
        let args = query.as_std().get_args().collect::<Vec<_>>();
        for flag in [
            "--reverse",
            "--since",
            "@1700000000",
            "--output-fields=MESSAGE,_COMM,_PID,_BOOT_ID,_SYSTEMD_UNIT",
            "_SYSTEMD_UNIT=ssh.service",
            "_SYSTEMD_UNIT=sshd.service",
            "_SYSTEMD_SLICE=system-ssh.slice",
            "_COMM=sshd",
            "_COMM=sshd-session",
            "_COMM=sshd-auth",
        ] {
            assert!(args.iter().any(|arg| *arg == flag));
        }
        assert!(
            args.iter()
                .all(|arg| !arg.as_encoded_bytes().contains(&b'*'))
        );
        for n in [2, 1024, 1025] {
            let raw = (1..=n)
                .rev()
                .map(|at| {
                    let result = if at > n - 2 { "Accepted" } else { "Failed" };
                    line(
                        at,
                        222,
                        format!("{result} password for root from 192.0.2.1 port 41111 ssh2"),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let (events, partial) = observations(raw.as_bytes(), false);
            assert_eq!(partial, n > 1024);
            assert_eq!(events.len(), n.min(1024) as usize);
            assert_eq!(events.first().unwrap().at, (n - 1023).max(1));
            assert_eq!(events.last().unwrap().at, n);
            assert_eq!(events.iter().filter(|e| e.accepted).count(), 2);
            assert!(events.windows(2).all(|p| p[0].at < p[1].at));
        }
    }

    #[test]
    fn indexed_ssh_candidates_require_a_matching_system_unit_before_use() {
        let mut row = json!({
            "_COMM":"sshd-auth","__REALTIME_TIMESTAMP":"1234567890000",
            "MESSAGE":"Accepted publickey for alice from 192.0.2.1 port 50011 ssh2"
        });
        for (unit, expected) in [
            (Value::Null, false),
            (json!("ssh.service"), true),
            (json!("sshd.service"), true),
            (json!(r"ssh@42-192.0.2.1:22\x2d0.service"), true),
            (json!("ssh@.service"), false),
            (json!("example-ssh@demo.service"), false),
            (json!("unrelated.service"), false),
            (json!("ssh@demo.service.scope"), false),
            (json!(["ssh.service", "unrelated.service"]), false),
        ] {
            row["_SYSTEMD_UNIT"] = unit;
            let raw = serde_json::to_vec(&row).unwrap();
            assert_eq!(broker::security_event("ssh", &raw).is_some(), expected);
            assert_eq!(observations(&raw, false).0.len(), usize::from(expected));
        }
        let unrelated = line(12, 21, "Invalid user test from 192.0.2.1 port 41111")
            .replace("ssh@fixture.service", "unrelated.service");
        let close = line(
            13,
            21,
            "Connection closed by invalid user test 192.0.2.1 port 41111 [preauth]",
        );
        assert!(
            observations(format!("{close}\n{unrelated}").as_bytes(), true)
                .0
                .is_empty()
        );
    }

    #[test]
    fn invalid_user_is_counted_only_on_its_own_final_disconnect() -> Result<()> {
        let invalid = "Invalid user bad from 203.0.113.1 port 12 from 192.0.2.5 port 51000";
        let close = "Connection closed by invalid user bad 192.0.2.5 port 51000 [preauth]";
        let failed = "Failed password for invalid user bad from 203.0.113.1 port 12 from 192.0.2.5 port 51000 ssh2";
        let run = |entries: Vec<String>| {
            let raw = entries.into_iter().rev().collect::<Vec<_>>().join("\n");
            observations(raw.as_bytes(), true).0
        };
        for other in [
            line(11, 222, close),
            line(11, 111, close.replace("51000", "51001")),
            line(11, 111, close.replace("192.0.2.5", "192.0.2.6")),
            line(11, 111, close).replace(&"1".repeat(32), &"2".repeat(32)),
            line(11, 111, close.trim_end_matches(" [preauth]")),
            line(611, 111, close),
        ] {
            assert!(run(vec![line(10, 111, invalid), other]).is_empty());
        }
        assert!(run(vec![line(10, 111, close)]).is_empty());
        let one = run(vec![
            line(10, 111, invalid),
            line(11, 111, close),
            line(11, 111, close),
        ]);
        assert_eq!(one.len(), 1);
        assert!(one[0].invalid && !one[0].accepted && one[0].login.is_none());
        assert_eq!(one[0].at, 11);
        let two = run(vec![
            line(10, 111, invalid),
            line(
                10,
                111,
                "pam_unix(sshd:auth): authentication failure rhost=192.0.2.5",
            ),
            line(10, 111, failed),
            line(10, 111, failed),
            line(11, 111, close),
        ]);
        assert_eq!(two.len(), 2);
        assert!(
            two.iter()
                .all(|e| !e.invalid && !e.accepted && e.login.is_none())
        );
        for events in [one, two] {
            assert!(events.iter().all(|e| e.ip.to_string() == "192.0.2.5"));
            let rendered = serde_json::to_string(&events)?;
            assert!(!rendered.contains("bad") && !rendered.contains("MESSAGE"));
        }
        Ok(())
    }

    #[test]
    fn only_known_accepted_methods_cross_the_agent_boundary() -> Result<()> {
        for (prefix, method) in [
            ("Accepted publickey", Some(LoginMethod::Publickey)),
            ("Accepted password", Some(LoginMethod::Password)),
            (
                "Accepted keyboard-interactive/pam",
                Some(LoginMethod::KeyboardInteractive),
            ),
            ("Accepted custom-mechanism", None),
            ("Failed password", None),
        ] {
            let raw = line(
                12,
                21,
                format!("{prefix} for root from 192.0.2.1 port 41111 ssh2"),
            );
            let current = event(raw.as_bytes(), false, &mut BTreeMap::new()).unwrap();
            assert_eq!(current.method, method);
            assert_eq!(current.login, None);
            let mut older = json!(current);
            older.as_object_mut().unwrap().remove("method");
            let compatible: Event = serde_json::from_value(older.clone())?;
            assert_eq!(compatible.method, None);
            assert_eq!(json!(compatible), older);
            older["method"] = json!("unexpected method");
            assert!(serde_json::from_value::<Event>(older).is_err());
        }
        Ok(())
    }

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
                &json!({"_COMM":"sshd","_SYSTEMD_UNIT":"sshd.service","MESSAGE":line,"__REALTIME_TIMESTAMP":"1730012345000000"}),
            )?;
            let item = event(&raw, false, &mut BTreeMap::new()).unwrap();
            let detailed = event(&raw, true, &mut BTreeMap::new()).unwrap();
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
                    &json!({"_COMM":comm,"_SYSTEMD_UNIT":"ssh.service","MESSAGE":msg,"__REALTIME_TIMESTAMP":"1730012345000000"})
                )?,true, &mut BTreeMap::new())
                .is_none()
            );
        }
        Ok(())
    }
}
