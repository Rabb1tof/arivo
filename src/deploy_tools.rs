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

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeTools {
    Python,
    PythonVenv,
    Node,
    Dotnet,
}

pub(crate) fn executable(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
fn providers(kind: &str, manager: &str) -> &'static [&'static str] {
    match (kind, manager) {
        ("git", _) => &["git"],
        ("python", _) => &["python3"],
        ("venv", "apt") => &["python3-venv"],
        ("venv", _) => &["python3-pip"],
        ("node", _) => &["nodejs"],
        ("npm", _) => &["npm"],
        ("dotnet", _) => &["dotnet-sdk-10.0", "dotnet-sdk-8.0"],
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
pub(crate) async fn inspect(
    method: Method,
    git: bool,
    ssh: bool,
    runtime: Option<RuntimeTools>,
) -> Result<Value> {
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
    match runtime {
        Some(RuntimeTools::Python | RuntimeTools::PythonVenv) => {
            let python = executable("/usr/bin/python3");
            add(
                "python",
                true,
                python,
                "",
                "Для этого профиля нужен Python 3.",
            );
            if matches!(runtime, Some(RuntimeTools::PythonVenv)) && python {
                // Only standard modules. Disable site initialization, bytecode,
                // user paths and environment variables before inspecting them.
                let ready = output(
                    program("/usr/bin/python3").args([
                        "-I",
                        "-S",
                        "-B",
                        "-c",
                        "import venv, ensurepip",
                    ]),
                    4,
                    1024,
                )
                .await
                .is_ok();
                add(
                    "venv",
                    true,
                    ready,
                    "",
                    "Для установки библиотек проекта нужны venv и ensurepip.",
                );
            }
        }
        Some(RuntimeTools::Node) => {
            add(
                "node",
                true,
                executable("/usr/bin/node"),
                "",
                "Для запуска нужен Node.js.",
            );
            add(
                "npm",
                true,
                executable("/usr/bin/npm"),
                "",
                "Для установки зависимостей нужен npm.",
            );
        }
        Some(RuntimeTools::Dotnet) => {
            let sdk = executable("/usr/bin/dotnet")
                && ["/usr/share/dotnet/sdk", "/usr/lib/dotnet/sdk"]
                    .iter()
                    .any(|root| {
                        std::fs::read_dir(root)
                            .into_iter()
                            .flatten()
                            .flatten()
                            .any(|entry| entry.path().join("dotnet.dll").is_file())
                    });
            add(
                "dotnet",
                true,
                sdk,
                "",
                "Нужен .NET SDK. Сверьте версию с проектом и global.json.",
            );
        }
        None => {}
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
        .context(crate::language::Msg("server.deploy.launch"))?;
    ensure!(
        data.as_object()
            .is_some_and(|fields| fields.iter().all(|(key, value)| {
                match key.as_str() {
                    "method" => true,
                    "git" | "ssh" => value.is_boolean(),
                    "runtime" => value.is_string(),
                    _ => false,
                }
            })),
        crate::language::Msg("server.deploy.profile_fields")
    );
    let git = data["git"] == true;
    let ssh = data["ssh"] == true;
    let runtime: Option<RuntimeTools> = data
        .get("runtime")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .context(crate::language::Msg("server.deploy.profile"))?;
    ensure!(
        runtime.is_none() || method == Method::Systemd,
        crate::language::Msg("server.deploy.container")
    );
    ensure!(git || !ssh, crate::language::Msg("server.deploy.ssh"));
    if !node.broker.enabled() {
        return Ok(
            json!({"tools":[],"reason":"Для проверки нужен локальный исполнитель Arivo на выбранном сервере."}),
        );
    }
    node.broker
        .run(Task::DeployTools {
            method,
            git,
            ssh,
            runtime,
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_packages_are_suggested_and_no_ssh_server() {
        for manager in ["apt", "dnf", "dnf5"] {
            for kind in [
                "git", "ssh", "compose", "docker", "buildx", "python", "venv", "node", "npm",
                "dotnet",
            ] {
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
        let report = inspect(Method::Systemd, false, false, None).await?;
        assert_eq!(report["tools"], json!([]));
        let git = inspect(Method::Systemd, true, true, None).await?;
        assert_eq!(git["tools"][0]["kind"], "git");
        assert_eq!(git["tools"][1]["kind"], "ssh");
        assert_eq!(git["tools"][1]["required"], true);
        assert_eq!(
            inspect(Method::Systemd, true, false, None).await?["tools"][1]["required"],
            false
        );
        for (profile, kind) in [
            (RuntimeTools::Python, "python"),
            (RuntimeTools::PythonVenv, "python"),
            (RuntimeTools::Node, "node"),
            (RuntimeTools::Dotnet, "dotnet"),
        ] {
            let report = inspect(Method::Systemd, false, false, Some(profile)).await?;
            assert_eq!(report["tools"][0]["kind"], kind);
            assert_eq!(report["tools"][0]["required"], true);
        }
        Ok(())
    }
}
