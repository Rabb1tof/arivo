//! SSH controls on the owner's interactive routes. None of these new
//! operations is part of the delegated permission or machine API catalogue.
use crate::language::{Msg, Text};
use crate::{broker::Task, node::Node, util::field};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) use crate::util::utc_stamp as stamp;

// Apply the same display rules to local broker and remote agent replies.
// Only display fields may change. Target IDs, evidence and approvals stay
// in the original protocol fields. Never traverse arbitrary request JSON.
fn present_row(row: &mut Value) {
    if !row.is_object() {
        return;
    }
    for name in ["changes", "warnings", "diagnostics"] {
        let Some(items) = row[name].as_array() else {
            continue;
        };
        if items.iter().any(|item| !item.is_string()) {
            continue;
        }
        let texts = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                Text::from_server(&row["labels"][name][index])
                    .unwrap_or_else(|| Text::original(item.as_str().unwrap_or_default()))
            })
            .collect::<Vec<_>>();
        row[name] = json!(texts.iter().map(Text::to_string).collect::<Vec<_>>());
        if row["labels"].is_null() || row["labels"].is_object() {
            row["labels"][name] = json!(texts);
        }
    }
    for key in ["method", "reason"] {
        if row[key].is_string()
            && let Some(name) = row["labels"][key]
                .as_str()
                .filter(|v| v.starts_with("server.trace.ssh_"))
            && let Some(msg) = Msg::known(name)
        {
            row["labels"][key] = json!(msg.presentation());
            row[key] = json!(msg);
        }
    }
    for key in [
        "instructions",
        "issue",
        "summary",
        "notice",
        "reason",
        "busy",
        "message",
        "impact",
        "key_reason",
        "port_reason",
        "totp_reason",
        "mfa_reason",
        "login_reason",
    ] {
        let Some(raw) = row[key].as_str().filter(|v| !v.is_empty()) else {
            continue;
        };
        if let Some(text) = Text::from_server(&row["labels"][key]) {
            row[key] = json!(text.to_string());
        } else if row["labels"].is_null() || row["labels"].is_object() {
            // Mark legacy explanations without inferring actions from prose.
            let original = Text::original(raw);
            row["labels"][key] = json!(original);
            row[key] = json!(original.to_string());
        }
    }
}

pub(crate) fn present(action: &str, data: &mut Value) {
    if !matches!(
        action,
        "linux-accounts"
            | "linux-account-plan"
            | "linux-account-apply"
            | "linux-account-delete"
            | "ssh-users"
            | "ssh-admin-access"
            | "ssh-access"
            | "ssh-diagnose"
            | "ssh-session-plan"
            | "ssh-session-apply"
            | "ssh-protection"
            | "ssh-protection-plan"
            | "ssh-protection-apply"
            | "ssh-config"
            | "ssh-config-plan"
            | "ssh-config-apply"
            | "ssh-config-confirm"
            | "ssh-config-revert"
            | "ssh-mfa-plan"
            | "ssh-mfa-apply"
            | "ssh-mfa-confirm"
            | "ssh-mfa-revert"
    ) {
        return;
    }
    present_row(data);
    for nested in ["ssh_ports", "port_sync", "pending", "last", "mfa_setup"] {
        if let Some(item) = data.get_mut(nested) {
            present_row(item);
        }
    }
    for group in [
        "users",
        "groups",
        "findings",
        "ssh_sessions",
        "events",
        "history",
    ] {
        for row in data
            .get_mut(group)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            present_row(row);
        }
    }
    for field in ["audit", "admin_audit"] {
        if let Some(rows) = data.get_mut(field) {
            crate::store::present("events", rows);
        }
    }
}

pub fn is_extended(op: &str) -> bool {
    op.starts_with("ssh-") && !matches!(op, "ssh-users" | "ssh-access" | "ssh-plan" | "ssh-apply")
}

// Changing Fail2ban's destination is an explicit choice on either plan.
// The executor also binds this choice to the prepared trial and checks
// the saved setting again at confirmation, independent of the browser.
pub(crate) fn port_sync(op: &str, data: &Value) -> bool {
    match op {
        "ssh-config-plan" | "ssh-config-apply" => data["sync_protection"] == true,
        "ssh-protection-plan" | "ssh-protection-apply" => data["action"] == "sync-port",
        _ => false,
    }
}

pub fn requires_tls(op: &str) -> bool {
    is_extended(op)
        && !matches!(
            op,
            "ssh-config"
                | "ssh-admin-access"
                | "ssh-protection"
                | "ssh-diagnose"
                | "ssh-config-revert"
                | "ssh-mfa-revert"
        )
}

pub(crate) fn policy_write(op: &str) -> bool {
    matches!(
        op,
        "ssh-config-apply"
            | "ssh-config-confirm"
            | "ssh-config-revert"
            | "ssh-protection-apply"
            | "ssh-mfa-apply"
            | "ssh-mfa-confirm"
            | "ssh-mfa-revert"
    )
}

fn general(op: &str) -> bool {
    op == "ssh-config"
        || op.starts_with("ssh-config-")
        || op.starts_with("ssh-mfa-")
        || op.starts_with("ssh-password-")
        || op == "ssh-diagnose"
}

pub async fn execute(root: &Path, op: &str, data: &Value) -> Result<Value> {
    if !general(op) {
        return crate::ssh_access::executor(root, op, data).await;
    }
    match op {
        "ssh-password-plan" | "ssh-password-apply" => {
            crate::linux_accounts::password::execute(root, op, data).await
        }
        "ssh-diagnose" => crate::ssh_diagnostics::inspect(data).await,
        _ => crate::ssh_config::executor(root, op, data).await,
    }
}

pub async fn call(node: &Node, op: &str, data: Value) -> Result<Value> {
    if !general(op) {
        return crate::ssh_access::call(node, op, data).await;
    }
    // Never queue a restore or an acknowledgement behind unrelated work.
    let recovery = op.ends_with("-confirm") || op.ends_with("-revert");
    let _hold = if op.ends_with("-apply") {
        Some(node.write_slot().await?)
    } else {
        None
    };
    let _check = if !recovery && Node::read_only(op) {
        Some(
            node.checks
                .try_acquire()
                .map_err(|error| crate::language::Msg("server.ssh.await_check").because(error))?,
        )
    } else {
        None
    };
    let response = node
        .broker
        .run(Task::SshAccess {
            action: op.into(),
            data,
        })
        .await?;
    if !Node::read_only(op) {
        let message: Text = match op {
            "ssh-password-apply" => Text {
                key: "server.ssh_event.password",
                args: json!({"user":field(&response,"user")}),
            },
            "ssh-mfa-apply" => Msg("server.ssh_event.mfa").into(),
            "ssh-config-apply" => Msg("server.ssh_event.config").into(),
            "ssh-config-confirm" | "ssh-mfa-confirm" => Msg("server.ssh_event.confirmed").into(),
            _ => Msg("server.ssh_event.restored").into(),
        };
        node.db
            .record_text("ssh-admin", Some(("ssh:server", "owner", "done")), message)
            .await?;
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn ssh_error_labels_survive_the_executor_without_private_context() -> Result<()> {
        let db = crate::store::Store::open(Path::new(":memory:"))?;
        let invalid = json!({"private-fixture":"not-to-be-returned"});
        let cases = [
            (
                crate::ssh_diagnostics::inspect(&invalid).await.unwrap_err(),
                "server.ssh.diagnostic_args",
            ),
            (
                crate::ssh_identity::offer(&db, invalid.clone())
                    .await
                    .unwrap_err(),
                "server.ssh.invalid_invite",
            ),
            (
                crate::ssh_identity::offer(
                    &db,
                    json!({"action":"inspect","token":"private-fixture"}),
                )
                .await
                .unwrap_err(),
                "server.ssh.invalid_invite",
            ),
        ];
        for (error, key) in cases {
            let payload = crate::problem::executor_reply(&error);
            assert_eq!(payload["presentation"]["key"], key, "{payload}");
            assert!(payload.get("code").is_none());
            assert!(!payload.to_string().contains("private-fixture"));
            let received = crate::problem::from_executor(&payload).unwrap();
            for tag in ["en", "ru", "de"] {
                crate::language::resolve("panel", tag)
                    .scope(async {
                        assert_eq!(received.to_string(), Msg(key).to_string());
                        assert!(!received.to_string().contains("L-"));
                    })
                    .await;
            }
        }
        Ok(())
    }

    #[test]
    fn extended_actions_are_not_delegated_and_never_request_credentials_over_http() {
        for op in [
            "ssh-password-plan",
            "ssh-password-apply",
            "ssh-key-plan",
            "ssh-key-apply",
            "ssh-session-apply",
            "ssh-config-apply",
            "ssh-config-confirm",
            "ssh-mfa-apply",
            "ssh-terminal-open",
            "ssh-terminal-io",
            "ssh-config-plan",
            "ssh-protection-plan",
            "ssh-protection-apply",
        ] {
            assert!(is_extended(op) && requires_tls(op));
            assert!(crate::permission::lookup("node", op).is_none());
        }
        assert!(!requires_tls("ssh-config-revert"));
        assert!(!is_extended("ssh-users"));
        assert!(!requires_tls("ssh-plan"));
    }
    #[test]
    fn passwords_are_excluded_from_stored_operation_fingerprints() -> Result<()> {
        let mut data = json!({"user":"demo","password":"one example","request_id":"r","plan":"p"});
        let first = Node::operation_hash("ssh-password-apply", &data)?;
        data["password"] = json!("another example");
        assert_eq!(first, Node::operation_hash("ssh-password-apply", &data)?);
        data["user"] = json!("demo2");
        assert_ne!(first, Node::operation_hash("ssh-password-apply", &data)?);
        Ok(())
    }
}
