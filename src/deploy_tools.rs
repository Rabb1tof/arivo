//! Fixed, read-only host probes for the deployment form. The client sends
//! the launch mode, never a repository address, shell command or package.
use crate::{
    broker::{Task, output, program},
    deploy::Method,
    node::Node,
    packages,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

fn executable(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
fn providers(kind: &str, manager: &str) -> &'static [&'static str] {
    match (kind, manager) {
        ("git", _) => &["git"],
        ("ssh", "apt") => &["openssh-client"],
        ("ssh", _) => &["openssh-clients"],
        ("docker", "apt") => &["docker.io", "docker-ce"],
        ("docker", _) => &["docker-ce"],
        ("compose", "apt") => &[
            "docker-compose-v2",
            "docker-compose-plugin",
            "docker-compose",
        ],
        ("compose", _) => &["docker-compose-plugin", "docker-compose"],
        ("buildx", "apt") => &["docker-buildx", "docker-buildx-plugin"],
        ("buildx", _) => &["docker-buildx-plugin"],
        _ => &[],
    }
}
async fn version(args: &[&str]) -> Option<String> {
    let out = output(program("/usr/bin/docker").args(args), 5, 4096)
        .await
        .ok()?;
    let value = std::str::from_utf8(&out)
        .ok()?
        .trim()
        .trim_start_matches('v');
    (!value.is_empty()
        && value.len() <= 96
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+~:_-".contains(&b)))
    .then(|| value.to_owned())
}
pub(crate) async fn inspect(method: Method, git: bool, ssh: bool) -> Result<Value> {
    let manager = packages::manager().unwrap_or_default();
    let mut tools = Vec::new();
    let mut add = |kind: &str, required: bool, ok: bool, version: &str, reason: &str| {
        let candidates = if manager.is_empty() {
            &[][..]
        } else {
            providers(kind, manager)
        };
        tools.push(json!({"kind":kind,"required":required,"ready":ok,"version":version,"providers":candidates,"reason":if ok{""}else{reason}}))
    };
    if git {
        add(
            "git",
            true,
            executable("/usr/bin/git"),
            "",
            "На сервере нужен Git для чтения репозитория.",
        );
        let client = [
            "/usr/bin/ssh",
            "/usr/bin/ssh-keygen",
            "/usr/bin/ssh-keyscan",
        ]
        .iter()
        .all(|p| executable(p));
        add(
            "ssh",
            ssh,
            client,
            "",
            if ssh {
                "Для выбранной ссылки нужен клиент OpenSSH."
            } else {
                "Понадобится для доступа по SSH. Для HTTPS не требуется."
            },
        );
    }
    if method != Method::Systemd {
        let binary = executable("/usr/bin/docker");
        let engine = if binary {
            version(&["version", "--format", "{{.Server.Version}}"]).await
        } else {
            None
        };
        add(
            "docker",
            true,
            engine.is_some(),
            engine.as_deref().unwrap_or_default(),
            if binary {
                "Клиент Docker найден, но служба не ответила. Проверьте её в разделе «Сервисы»."
            } else {
                "Docker Engine не установлен."
            },
        );
        if method == Method::Compose {
            let compose = if binary {
                version(&["compose", "version", "--short"]).await
            } else {
                None
            };
            let ready = compose
                .as_deref()
                .and_then(|v| v.split('.').next())
                .and_then(|v| v.parse::<u32>().ok())
                .is_some_and(|v| v >= 2);
            add(
                "compose",
                true,
                ready,
                compose.as_deref().unwrap_or_default(),
                "Нужен подключаемый модуль Docker Compose версии 2 или новее.",
            );
        }
        if git {
            let buildx = binary
                && output(
                    program("/usr/bin/docker").args(["buildx", "version"]),
                    4,
                    4096,
                )
                .await
                .is_ok();
            add(
                "buildx",
                false,
                buildx,
                "",
                "Дополнительный компонент для сборки Dockerfile с BuildKit.",
            );
        }
    }
    Ok(json!({"tools":tools,"manager":manager,"checked":crate::now()}))
}
pub async fn call(node: &Node, data: &Value) -> Result<Value> {
    let method = serde_json::from_value(data["method"].clone())
        .context("Выберите способ запуска приложения")?;
    ensure!(
        data.as_object()
            .is_some_and(|fields| fields.iter().all(|(key, value)| {
                match key.as_str() {
                    "method" => true,
                    "git" | "ssh" => value.is_boolean(),
                    _ => false,
                }
            })),
        "Передайте только способ запуска и признаки Git и SSH"
    );
    let git = data["git"] == true;
    let ssh = data["ssh"] == true;
    ensure!(git || !ssh, "SSH требуется только для Git");
    if !node.broker.enabled() {
        return Ok(
            json!({"tools":[],"reason":"Для проверки нужен локальный исполнитель Arivo на выбранном сервере."}),
        );
    }
    node.broker
        .run(Task::DeployTools { method, git, ssh })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_packages_are_suggested_and_no_ssh_server() {
        for manager in ["apt", "dnf", "dnf5"] {
            for kind in ["git", "ssh", "compose", "docker", "buildx"] {
                let choices = providers(kind, manager);
                assert!(!choices.is_empty());
                assert!(
                    choices
                        .iter()
                        .all(|p| packages::COMPONENTS.contains(p) && !p.contains("server"))
                );
            }
        }
        assert_eq!(providers("ssh", "apt"), ["openssh-client"]);
        assert_eq!(providers("ssh", "dnf5"), ["openssh-clients"]);
        assert!(providers("shell", "apt").is_empty());
    }
    #[tokio::test]
    async fn a_native_program_needs_no_repository_or_container_tools() -> Result<()> {
        let report = inspect(Method::Systemd, false, false).await?;
        assert_eq!(report["tools"], json!([]));
        let git = inspect(Method::Systemd, true, true).await?;
        assert_eq!(git["tools"][0]["kind"], "git");
        assert_eq!(git["tools"][1]["kind"], "ssh");
        assert_eq!(git["tools"][1]["required"], true);
        assert_eq!(
            inspect(Method::Systemd, true, false).await?["tools"][1]["required"],
            false
        );
        Ok(())
    }
}
