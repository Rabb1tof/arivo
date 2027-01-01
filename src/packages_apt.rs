//! APT may need to set SUID/SGID bits when unpacking signed system packages.
//! Keep that exception in a single transient service, never in the general
//! broker. The service runs the installed binary and accepts data, not argv.
use super::*;
use std::{io::Read, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

const ATTEMPT: &str = "apt-expected.json";
const INPUT_LIMIT: u64 = 64 * 1024;
const RESPONSE_LIMIT: u64 = 800 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Work {
    mode: String,
    selection: Selection,
}

impl Work {
    fn action(&self) -> Result<&'static str> {
        Ok(match self.mode.as_str() {
            "install" => "package-install-checked",
            "upgrade" => "package-upgrade-checked",
            "configure-checked" => "package-configure-checked",
            _ => bail!(crate::language::Msg("server.automation.apt_action")),
        })
    }
}

fn service() -> Command {
    let mut cmd = program("/usr/bin/systemd-run");
    cmd.kill_on_drop(false)
        .args([
            "--system",
            "--quiet",
            "--wait",
            "--pipe",
            "--collect",
            "--no-ask-password",
            "--property=Type=exec",
            "--property=Restart=no",
            "--property=UMask=0077",
            "--property=ProtectHome=yes",
            "--property=PrivateTmp=yes",
            "--property=NoNewPrivileges=yes",
            "--property=ProtectKernelTunables=yes",
            "--property=ProtectKernelModules=yes",
            "--property=LimitCORE=0",
            "--property=TasksMax=96",
            "--property=RestrictSUIDSGID=no",
        ])
        .arg(format!("--unit=arivo-apt-{}", Uuid::new_v4().simple()))
        .args(["--", "/usr/local/bin/arivo", "apt-worker"]);
    cmd
}

// Only stdin and the structured response cross the process boundary.
// The Python adapter redirects both native streams before calling APT.
pub(super) async fn exchange(
    cmd: &mut Command,
    request: &Value,
    limit: Option<u64>,
) -> Result<Value> {
    let bytes = serde_json::to_vec(request)?;
    ensure!(
        bytes.len() <= crate::broker::MAX_PACKET,
        crate::language::Msg("server.automation.request_size")
    );
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| crate::language::Msg("server.automation.apt_start").because(e))?;
    let work = async {
        let mut input = child
            .stdin
            .take()
            .ok_or(crate::language::Msg("server.automation.apt_input"))?;
        input.write_all(&bytes).await?;
        drop(input);
        let mut output = child
            .stdout
            .take()
            .ok_or(crate::language::Msg("server.automation.apt_reply"))?;
        let mut reply = Vec::new();
        (&mut output)
            .take(RESPONSE_LIMIT + 1)
            .read_to_end(&mut reply)
            .await?;
        tokio::io::copy(&mut output, &mut tokio::io::sink()).await?;
        ensure!(
            child.wait().await?.success(),
            crate::language::Msg("server.automation.apt_service")
        );
        ensure!(
            reply.len() as u64 <= RESPONSE_LIMIT,
            crate::language::Msg("server.automation.apt_size")
        );
        Ok::<Value, anyhow::Error>(serde_json::from_slice(&reply)?)
    };
    match limit {
        Some(secs) => tokio::time::timeout(Duration::from_secs(secs), work).await?,
        None => work.await,
    }
}

pub(super) async fn launch(mode: &str, selection: Selection) -> Result<Value> {
    // The executable can be replaced while the socket broker stays alive.
    // A worker predating the dedicated local grant rejects this mode.
    let work = Work {
        mode: if mode == "configure" {
            "configure-checked"
        } else {
            mode
        }
        .to_owned(),
        selection,
    };
    work.action()?;
    let request = json!(work);
    ensure!(
        serde_json::to_vec(&request)?.len() as u64 <= INPUT_LIMIT,
        crate::language::Msg("server.automation.apt_plan_size")
    );
    ensure!(
        Path::new("/usr/bin/systemd-run").is_file(),
        crate::language::Msg("server.automation.systemd")
    );
    let mut reply = exchange(&mut service(), &request, Some(7200))
        .await
        .context(MissingMutationReply)?;
    if let Some(message) = reply["error"].as_str() {
        // A pre-localization worker only returns a bounded string.
        if let Some(label) = Text::from_server(&reply["presentation"]) {
            bail!(label);
        }
        bail!(Text::original(
            message.chars().take(320).collect::<String>()
        ));
    }
    ensure!(reply["data"].is_object(), MissingMutationReply);
    Ok(reply["data"].take())
}

pub(crate) async fn apt_worker() -> Result<()> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.automation.executor_rights")
    );
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= INPUT_LIMIT,
        crate::language::Msg("server.automation.apt_plan_size")
    );
    let work: Work = serde_json::from_slice(&bytes)
        .map_err(|e| crate::language::Msg("server.automation.invalid_apt").because(e))?;
    let result = async {
        let action = work.action()?;
        ensure!(
            manager()? == "apt",
            crate::language::Msg("server.automation.no_apt")
        );
        let root = Path::new(crate::gateway::ROOT);
        // The lifetime of this guard must not depend on the web process,
        // the connection to the agent, or the socket-activated broker.
        let _hold = runtime::lock(root)?;
        crate::local_policy::authorize(&Task::Packages {
            action: action.to_owned(),
            data: Value::Null,
        })?;
        transact(
            root,
            "apt",
            if work.mode == "configure-checked" {
                "configure"
            } else {
                &work.mode
            },
            &json!(work.selection),
            Run::AptWorker,
        )
        .await
    }
    .await;
    let response = match result {
        Ok(data) => json!({"data":data}),
        Err(e) if e.is::<MissingMutationReply>() => json!({"unknown":true}),
        Err(e) => crate::problem::payload(&e, 320),
    };
    crate::util::print_line(response)?;
    Ok(())
}

// Persist only the expected versions, before any unpack. A follow-up list
// compares them with dpkg even if the worker lost its response. Recovery
// keeps that evidence, including packages that never reached the new version.
pub(super) async fn prepare(
    root: &Path,
    mode: &str,
    selected: &[String],
    choice: &Selection,
) -> Result<Value> {
    if mode == "configure" {
        return last_plan(root);
    }
    let plan = resolve("apt", mode, selected, choice, false, &[], &Value::Null).await?;
    check_review(root, mode, choice, &plan)
}

fn check_review(root: &Path, mode: &str, choice: &Selection, plan: &Value) -> Result<Value> {
    let changes = plan["changes"]
        .as_array()
        .ok_or(crate::language::Msg("server.automation.apt_verify"))?;
    let blocked = plan["blocked"]
        .as_array()
        .ok_or(Msg("server.automation.apt_verify"))?;
    if let Some(message) = blocked.first() {
        if let Some(label) = package_text(&plan["blocked_labels"][0]) {
            bail!(label);
        }
        let text = message
            .as_str()
            .ok_or(Msg("server.automation.apt_verify"))?;
        bail!(Text::original(text.chars().take(300).collect::<String>()));
    }
    let last = stored(root, RECEIPT)?;
    if last["state"] == "done" && last["mode"] == mode && last["apt_approval"] == choice.plan {
        // The token binds the original resolver fingerprint, boot, names and
        // launch window. Re-read all target versions under APT's system lock.
        ensure!(
            changes.is_empty() && last["packages"].as_array().is_some_and(|v| !v.is_empty()),
            crate::language::Msg("server.automation.applied")
        );
        return Ok(last["packages"].clone());
    }
    ensure!(
        plan["transaction"] == choice.transaction,
        crate::language::Msg("server.automation.apt_changed")
    );
    ensure!(
        plan["possible_reboot"] != true || choice.impact,
        crate::language::Msg("server.automation.reboot_possible")
    );
    if changes.is_empty() {
        return Ok(Value::Null);
    }
    let targets = changes
        .iter()
        .map(|p| json!({"id":p["id"],"version":p["version"]}))
        .collect::<Vec<_>>();
    let record = serde_json::to_vec(&json!({"at": now(), "packages":targets}))?;
    ensure!(
        record.len() < RESPONSE_LIMIT as usize,
        crate::language::Msg("server.automation.apt_plan_size")
    );
    write_atomic(&root.join(ATTEMPT), record, 0o600)?;
    Ok(Value::Null)
}

// Only the last attempted install/upgrade is evidence of a reviewed version.
// A later dpkg repair receipt may include unrelated local packages.
pub(super) fn last_plan(root: &Path) -> Result<Value> {
    Ok(stored(root, ATTEMPT)?
        .get_mut("packages")
        .map(Value::take)
        .unwrap_or_default())
}

pub(super) fn expected(root: &Path) -> Result<Value> {
    let mut attempt = stored(root, ATTEMPT)?;
    let last = stored(root, RECEIPT)?;
    // A previous installation may not have written an attempt. A later
    // repair must not hide a package that still needs its original upgrade.
    let mut targets = Vec::new();
    if last["mode"] == "configure" && last["at"].as_i64() >= attempt["at"].as_i64() {
        targets.extend(last["packages"].as_array().into_iter().flatten().cloned());
    }
    if let Some(items) = attempt.get_mut("packages").and_then(Value::as_array_mut) {
        targets.append(items);
    }
    Ok(Value::Array(targets))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn worker_refuses_unprivileged_callers_and_non_package_operations() {
        // Never start the privileged helper when local tests run as root.
        if !crate::install::root() {
            let denied = apt_worker().await.unwrap_err();
            assert!(denied.to_string().contains("System executor privileges"));
        }
        let invalid = launch("shell", Selection::default()).await.unwrap_err();
        assert_eq!(
            crate::problem::presentation(&invalid).unwrap().key,
            "server.automation.apt_action"
        );
        assert_eq!(invalid.to_string(), "Invalid APT operation");
    }

    #[tokio::test]
    async fn preparing_configuration_never_replaces_outstanding_upgrade_versions() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let old = json!({"at": 20, "packages":[{"id":"sudo:amd64","version":"2"}]});
        let bytes = serde_json::to_vec(&old)?;
        write_atomic(&root.join(ATTEMPT), &bytes, 0o600)?;
        let result = prepare(root, "configure", &[], &Selection::default()).await?;
        assert_eq!(result, old["packages"]);
        assert_eq!(fs::read(root.join(ATTEMPT))?, bytes);
        assert_eq!(expected(root)?, old["packages"]);
        Ok(())
    }

    #[test]
    fn empty_resolution_requires_the_original_plan_or_matching_success_receipt() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let choice = Selection {
            plan: "approved".into(),
            transaction: "upgrade-to-2".into(),
            ..Default::default()
        };
        let package = json!({"id":"sudo:amd64","version":"2"});
        let gone = json!({"changes":[], "blocked":[], "transaction":"no-candidate"});
        assert!(check_review(root, "upgrade", &choice, &gone).is_err());
        assert!(!root.join(ATTEMPT).exists());
        let empty = Selection {
            transaction: "no-candidate".into(),
            ..Default::default()
        };
        assert!(check_review(root, "upgrade", &empty, &gone)?.is_null());
        for token in ["different", "approved"] {
            let receipt = json!({"state":"done", "mode":"upgrade", "apt_approval":token,"packages":[package]});
            write_atomic(&root.join(RECEIPT), serde_json::to_vec(&receipt)?, 0o600)?;
            assert!(boot_status(root)?["last"].get("apt_approval").is_none());
            let checked = check_review(root, "upgrade", &choice, &gone);
            if token == "approved" {
                assert_eq!(checked?, json!([package]));
            } else {
                assert!(checked.is_err());
            }
        }
        let old_again = json!({"changes":[package],"blocked":[],"transaction":"upgrade-to-2"});
        assert!(check_review(root, "upgrade", &choice, &old_again).is_err());
        Ok(())
    }

    #[test]
    fn recovery_keeps_unfinished_targets_and_handles_legacy_transactions() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        assert_eq!(expected(root)?, json!([]));
        let repaired = json!({"id":"curl:amd64","version":"2"});
        let pending = json!({"id":"sudo:amd64","version":"2"});
        let last = json!({"mode":"configure","at":30,"packages":[repaired]});
        write_atomic(&root.join(RECEIPT), serde_json::to_vec(&last)?, 0o600)?;
        assert_eq!(expected(root)?, json!([repaired]));
        assert_eq!(last_plan(root)?, Value::Null);
        for at in [20, 40] {
            let attempt = json!({"at":at,"packages":[pending]});
            write_atomic(&root.join(ATTEMPT), serde_json::to_vec(&attempt)?, 0o600)?;
            assert_eq!(last_plan(root)?, json!([pending]));
            assert_eq!(
                expected(root)?,
                if at == 20 {
                    json!([repaired, pending])
                } else {
                    json!([pending])
                }
            );
        }
        Ok(())
    }

    #[test]
    fn apt_service_is_fixed_and_not_a_scope_or_shell() {
        let cmd = service();
        let call = cmd.as_std();
        assert_eq!(call.get_program(), "/usr/bin/systemd-run");
        let args: Vec<_> = call.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert!(args.ends_with(&["--", "/usr/local/bin/arivo", "apt-worker"]));
        for flag in [
            "--pipe",
            "--wait",
            "--collect",
            "--property=Type=exec",
            "--property=NoNewPrivileges=yes",
            "--property=ProtectHome=yes",
            "--property=RestrictSUIDSGID=no",
            "--property=Restart=no",
        ] {
            assert!(args.contains(&flag));
        }
        assert!(!args.contains(&"--scope"));
        let unit = include_str!("../packaging/install.sh")
            .split("arivo-broker@.service")
            .nth(1)
            .unwrap()
            .split("\nUNIT")
            .next()
            .unwrap();
        assert!(unit.contains("RestrictSUIDSGID=true"));
        for mode in [
            "install",
            "upgrade",
            "configure-checked",
            "configure",
            "shell",
            "list",
        ] {
            let request = Work {
                mode: mode.into(),
                selection: Selection::default(),
            };
            if matches!(mode, "shell" | "list" | "configure") {
                assert!(request.action().is_err());
            } else {
                let expected = format!("package-{}", mode.trim_end_matches("-checked"));
                assert_eq!(request.action().unwrap(), executor_action(&expected));
                assert!(mutation(request.action().unwrap()));
            }
        }
    }

    #[test]
    fn owner_recovery_excludes_arbitrary_selection_and_delegated_actions() -> Result<()> {
        for op in [
            "package-configure",
            "package-configure-plan",
            "package-configure-checked",
            "package-configure-checked-plan",
            "package-install-checked",
            "package-upgrade-checked",
        ] {
            assert!(crate::permission::lookup("node", op).is_none());
            assert_eq!(mutation(op), !op.ends_with("-plan"));
        }
        assert!(
            Selection {
                component: "tree".into(),
                ..Default::default()
            }
            .names("configure")
            .is_err()
        );
        assert!(
            Selection {
                packages: vec!["tree:amd64".into()],
                ..Default::default()
            }
            .names("configure")
            .is_err()
        );
        let choice = Selection::default();
        assert_ne!(
            choice.token("apt", "upgrade", "boot", &[])?,
            choice.token("apt", "configure", "boot", &[])?
        );
        Ok(())
    }
}
