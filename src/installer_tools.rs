//! Optional installation bundle. The local administrator chooses the bundle;
//! rights granted to the panel are independent of packages present on the host.
use crate::{
    broker::program,
    deploy::Method,
    deploy_tools,
    util::{field, print_line},
};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::io::{IsTerminal, Write};

#[derive(Default, Debug)]
struct Plan {
    installed: Vec<String>,
    missing: Vec<String>,
    packages: Vec<&'static str>,
    docker: bool,
}

fn plan(info: &Value, restic: bool, smart: bool) -> Plan {
    let mut result = Plan::default();
    let ready = |kind: &str| {
        info["tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|r| r["kind"] == kind && r["ready"] == true)
        })
    };
    let ssh = if info["manager"] == "apt" {
        "openssh-client"
    } else {
        "openssh-clients"
    };
    let ssh_name = crate::language::Msg("cli.tools.ssh").to_string();
    for (name, ok, package) in [
        ("Docker Engine", ready("docker"), None),
        ("Docker Compose", ready("compose"), None),
        ("Docker Buildx", ready("buildx"), None),
        ("Git", ready("git"), Some("git")),
        (ssh_name.as_str(), ready("ssh"), Some(ssh)),
        ("restic", restic, Some("restic")),
        ("smartmontools", smart, Some("smartmontools")),
    ] {
        if ok {
            result.installed.push(name.to_owned());
            continue;
        }
        result.missing.push(name.to_owned());
        if let Some(pkg) = package {
            result.packages.push(pkg)
        } else {
            result.docker = true;
        }
    }
    result
}

async fn inspect() -> Result<(Plan, String)> {
    let info = deploy_tools::inspect(Method::Compose, true, true, None).await?;
    let result = plan(
        &info,
        deploy_tools::executable("/usr/bin/restic"),
        deploy_tools::executable("/usr/sbin/smartctl"),
    );
    Ok((result, field(&info, "manager").to_owned()))
}

async fn packages(manager: &str, names: &[&str]) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    let mut command = match manager {
        "apt" => {
            let refreshed = program("/usr/bin/apt-get")
                .args(["-o", "APT::Update::Error-Mode=any", "update"])
                .status()
                .await?;
            ensure!(
                refreshed.success(),
                crate::language::Msg("server.installer.apt")
            );
            let mut apt = program("/usr/bin/apt-get");
            apt.env("DEBIAN_FRONTEND", "noninteractive").args([
                "install",
                "--yes",
                "--no-remove",
                "--no-upgrade",
                "--no-install-recommends",
            ]);
            apt
        }
        "dnf" | "dnf5" => {
            let mut dnf = program(if manager == "dnf5" {
                "/usr/bin/dnf5"
            } else {
                "/usr/bin/dnf"
            });
            dnf.args([
                "install",
                "-y",
                "--setopt=install_weak_deps=False",
                "--setopt=obsoletes=0",
            ]);
            dnf
        }
        _ => bail!(crate::language::Msg("server.installer.tools")),
    };
    ensure!(
        command.args(names).status().await?.success(),
        crate::language::Text {
            key: "cli.tools.failed",
            args: serde_json::json!({"packages":names.join(", ")})
        }
    );
    Ok(())
}

pub(crate) async fn prepare(requested: bool, existing: bool, docker_panel: bool) -> Result<()> {
    if !requested && (existing || !std::io::stdin().is_terminal()) {
        return Ok(());
    }
    let (tools, manager) = inspect().await?;
    print_line(crate::language::Msg("cli.tools.title"))?;
    if !tools.installed.is_empty() {
        print_line(crate::language::Text {
            key: "cli.tools.ready",
            args: serde_json::json!({"tools":tools.installed.join(", ")}),
        })?;
    }
    if tools.missing.is_empty() {
        return Ok(());
    }
    print_line(crate::language::Text {
        key: "cli.tools.missing",
        args: serde_json::json!({"tools":tools.missing.join(", ")}),
    })?;
    if tools.docker {
        print_line(crate::language::Msg("cli.tools.docker"))?;
    }
    if docker_panel {
        print_line(crate::language::Msg("cli.tools.container"))?;
    }
    if !requested {
        write!(
            std::io::stdout(),
            "{}",
            crate::language::Msg("cli.tools.prompt")
        )?;
        std::io::stdout().flush()?;
        let mut reply = String::new();
        std::io::stdin().read_line(&mut reply)?;
        if !matches!(
            reply.trim().to_ascii_lowercase().as_str(),
            "y" | "yes" | "д" | "да"
        ) {
            return Ok(());
        }
    }
    packages(&manager, &tools.packages).await?;
    if tools.docker && !docker_panel {
        let status = program("/bin/sh")
            .env("ARIVO_LANGUAGE", crate::language::current().tag())
            .args([
                "-ec",
                include_str!(concat!(env!("OUT_DIR"), "/docker-install.sh")),
                "arivo-tools",
                "tools",
            ])
            .status()
            .await?;
        ensure!(
            status.success(),
            crate::language::Msg("server.installer.docker")
        );
    }
    let (again, _) = inspect().await?;
    ensure!(
        again.packages.is_empty() && (!again.docker || docker_panel),
        crate::language::Text {
            key: "cli.tools.check",
            args: serde_json::json!({"tools":again.missing.join(", ")})
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn one_package_per_missing_tool_and_never_a_second_docker_engine() {
        let mut info = json!({"manager":"apt","tools":[{"kind":"git","ready":true},{"kind":"docker","ready":true}]});
        let apt = plan(&info, true, false);
        assert!(apt.docker);
        assert_eq!(apt.packages, ["openssh-client", "smartmontools"]);
        info["manager"] = json!("dnf5");
        assert_eq!(
            plan(&info, false, true).packages,
            ["openssh-clients", "restic"]
        );
        for k in ["compose", "buildx", "ssh"] {
            info["tools"]
                .as_array_mut()
                .unwrap()
                .push(json!({"kind":k,"ready":true}));
        }
        let ready = plan(&info, true, true);
        assert_eq!(ready.installed.len(), 7);
        assert!(ready.packages.is_empty() && ready.missing.is_empty() && !ready.docker);
    }
    #[tokio::test]
    async fn unsupported_package_manager_refuses_before_changing_the_host() -> Result<()> {
        packages("missing", &[]).await?;
        assert!(packages("missing", &["restic"]).await.is_err());
        Ok(())
    }
}
