//! SSH controls on the owner's interactive routes. None of these new
//! operations is part of the delegated permission or machine API catalogue.
use crate::{broker::Task, node::Node, util::field};
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;

pub fn is_extended(op: &str) -> bool {
    op.starts_with("ssh-") && !matches!(op, "ssh-users" | "ssh-access" | "ssh-plan" | "ssh-apply")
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
                .context(crate::language::Msg("server.ssh.await_check"))?,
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
        let message = match op {
            "ssh-password-apply" => format!("Изменён пароль Linux · {}", field(&response, "user")),
            "ssh-mfa-apply" => "Изменён второй фактор SSH. Ожидается контрольный вход".into(),
            "ssh-config-apply" => "Обновлены настройки SSH. Ожидается контрольный вход".into(),
            "ssh-config-confirm" | "ssh-mfa-confirm" => {
                "Подтверждён вход с новыми настройками SSH".into()
            }
            _ => "Восстановлены предыдущие настройки SSH".into(),
        };
        node.db
            .record("ssh-admin", Some(("ssh:server", "owner", "done")), message)
            .await?;
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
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
