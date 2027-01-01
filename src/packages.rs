//! OS package planning and bounded, explicit maintenance operations.
//! Only known component names can be installed. An upgrade requires installed
//! package identities from the host, plus a second identical native resolution.
use crate::{
    broker::{MissingMutationReply, Task, output, program},
    language::{Msg, Text},
    node::Node,
    now, runtime,
    store::{Store, UpdatePage, get, put},
    util::{digest, field, text, write_atomic},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};
use uuid::Uuid;

#[path = "packages_apt.rs"]
mod apt;
pub(crate) use apt::apt_worker;

pub const COMPONENTS: &[&str] = &[
    "restic",
    "docker-ce",
    "docker.io",
    "docker-compose-plugin",
    "docker-compose-v2",
    "docker-buildx-plugin",
    "docker-buildx",
    "docker-compose",
    "openssh-client",
    "openssh-clients",
    "smartmontools",
    "fail2ban",
    "libpam-google-authenticator",
    "python3",
    "python3-venv",
    "python3-pip",
    "nodejs",
    "npm",
    "dotnet-sdk-8.0",
    "dotnet-sdk-10.0",
    "podman",
    "git",
    "rsync",
    "curl",
    "jq",
    "nginx",
    "htop",
    "ncdu",
    "tmux",
    "unzip",
    "tree",
    "logrotate",
    "sqlite3",
    "sqlite",
    "lsof",
    "ca-certificates",
    "nano",
];
const PYTHON: &str = include_str!("../packaging/packages.py");
const PENDING: &str = "os-maintenance-window";
const RECEIPT: &str = "packages-last.json";
const RESTART: &str = "requested-restart.json";

// Old brokers reject these verbs before unpacking anything, even when a
// scheduled operation was approved on a previous version of the panel.
fn executor_action(action: &str) -> &str {
    match action {
        "package-install" => "package-install-checked",
        "package-upgrade" => "package-upgrade-checked",
        "package-configure-plan" => "package-configure-checked-plan",
        "package-configure" => "package-configure-checked",
        _ => action,
    }
}

pub(crate) fn mutation(action: &str) -> bool {
    matches!(
        action,
        "package-install-checked"
            | "package-upgrade-checked"
            | "package-configure"
            | "package-configure-checked"
    ) || crate::permission::lookup("node", action).is_some_and(|op| op.right != "read")
}

pub(crate) fn needs_repair(report: &Value) -> bool {
    let recovery = &report["recovery"];
    recovery["count"].as_u64().is_some_and(|n| n > 0)
        || recovery["blocked"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
}

pub(crate) fn manager() -> Result<&'static str> {
    if Path::new("/usr/bin/apt-get").is_file() && Path::new("/var/lib/dpkg/status").is_file() {
        return Ok("apt");
    }
    if Path::new("/usr/bin/dnf5").is_file() {
        return Ok("dnf5");
    }
    if Path::new("/usr/bin/dnf").is_file() {
        return Ok("dnf");
    }
    bail!(crate::language::Msg("server.automation.package_support"))
}
fn read(path: &str) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .chars()
        .take(180)
        .collect()
}
fn boot() -> String {
    read("/proc/sys/kernel/random/boot_id")
}
fn stored(root: &Path, name: &str) -> Result<Value> {
    let file = root.join(name);
    if file.try_exists()? {
        Ok(serde_json::from_slice(&runtime::read_limited(
            &file,
            900 * 1024,
        )?)?)
    } else {
        Ok(Value::Null)
    }
}
fn boot_status(root: &Path) -> Result<Value> {
    let mut last = stored(root, RECEIPT)?;
    if let Some(fields) = last.as_object_mut() {
        fields.remove("apt_approval");
    }
    let mut restart = stored(root, RESTART)?;
    let current = boot();
    let kernel = read("/proc/sys/kernel/osrelease");
    if restart.is_object() {
        let state = if !current.is_empty() && restart["boot"] != current {
            "returned"
        } else if now() - restart["at"].as_i64().unwrap_or_default() > 600 {
            "unconfirmed"
        } else {
            "pending"
        };
        restart["state"] = json!(state);
    }
    let marker = Path::new("/run/reboot-required").is_file();
    let kernel_pending =
        last["state"] == "done" && last["boot"] == current && last["kernel_update"] == true;
    Ok(
        json!({"boot":current,"kernel":kernel,"hostname":read("/proc/sys/kernel/hostname"),
        "restart":restart,"reboot_required":marker||kernel_pending,"marker":marker,"last":last,"checked":now()}),
    )
}

fn reboot_command(
    root: &Path,
    input: &Value,
    dispatch: bool,
) -> Result<(tokio::process::Command, Value)> {
    let status = boot_status(root)?;
    ensure!(
        !field(&status, "boot").is_empty()
            && text(input, "boot")? == status["boot"]
            && text(input, "confirmation")? == status["hostname"]
            && input["confirm"] == true,
        crate::language::Msg("server.automation.boot")
    );
    ensure!(
        status["restart"]["state"] != "pending",
        crate::language::Msg("server.automation.requested")
    );
    let ticket =
        json!({"at":now(),"boot":status["boot"],"kernel":status["kernel"],"state":"pending"});
    let mut cmd = program("/usr/bin/systemd-run");
    cmd.args([
        "--quiet",
        "--collect",
        "--on-active=15s",
        "--unit=arivo-requested-reboot",
        "/usr/bin/systemctl",
        "reboot",
    ]);
    if dispatch {
        write_atomic(&root.join(RESTART), serde_json::to_vec(&ticket)?, 0o600)?;
    }
    Ok((cmd, ticket))
}

async fn submit_reboot(
    root: &Path,
    mut command: tokio::process::Command,
    timeout: std::time::Duration,
) -> Result<()> {
    use std::process::Stdio;
    let task = command.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Ok(mut child) = task {
        // A timeout or lost client is not a rejection from systemd. The
        // marker still prevents another request until the boot is checked.
        let status = tokio::time::timeout(timeout, child.wait())
            .await
            .context(MissingMutationReply)?
            .context(MissingMutationReply)?;
        if status.success() {
            return Ok(());
        }
        ensure!(status.code().is_some(), MissingMutationReply);
    }
    fs::remove_file(root.join(RESTART)).context(MissingMutationReply)?;
    bail!(crate::language::Msg("server.automation.schedule_boot"))
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct Selection {
    component: String,
    packages: Vec<String>,
    start: i64,
    end: i64,
    confirm: bool,
    impact: bool,
    plan: String,
    transaction: String,
}
impl Selection {
    fn names(&self, mode: &str) -> Result<Vec<String>> {
        if matches!(mode, "list" | "configure") {
            ensure!(
                self.component.is_empty() && self.packages.is_empty(),
                crate::language::Msg("server.automation.dpkg")
            );
            return Ok(vec![]);
        }
        if mode == "install" {
            ensure!(
                COMPONENTS.contains(&self.component.as_str()) && self.packages.is_empty(),
                crate::language::Msg("server.automation.allowed_component")
            );
            return Ok(vec![self.component.clone()]);
        }
        let mut ids = BTreeSet::new();
        ensure!(
            mode == "upgrade"
                && self.component.is_empty()
                && (1..=256).contains(&self.packages.len()),
            crate::language::Msg("server.automation.package_count")
        );
        for name in &self.packages {
            let (package, arch) = name
                .split_once(':')
                .ok_or(crate::language::Msg("server.automation.package_arch"))?;
            ensure!(
                !package.is_empty()
                    && package.len() <= 151
                    && package.as_bytes()[0].is_ascii_alphanumeric()
                    && package
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._+-~".contains(&c))
                    && !arch.is_empty()
                    && arch.len() <= 35
                    && arch
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_+-".contains(&c))
                    && ids.insert(name.clone()),
                crate::language::Msg("server.automation.package_names")
            );
        }
        Ok(ids.into_iter().collect())
    }
    fn window(&mut self, apply: bool, at: i64) -> Result<()> {
        if !apply && self.start == 0 && self.end == 0 {
            self.start = at;
            self.end = at + 1800;
        }
        ensure!(
            self.start >= at - 14400
                && self.start <= at + 7 * 86400
                && self.end > at
                && self.end > self.start
                && self.end - self.start <= 14400,
            crate::language::Msg("server.automation.window")
        );
        Ok(())
    }
    fn token(&self, manager: &str, mode: &str, boot: &str, names: &[String]) -> Result<String> {
        Ok(digest(serde_json::to_vec(&(
            env!("CARGO_PKG_VERSION"),
            manager,
            mode,
            boot,
            names,
            self.start,
            self.end,
            &self.transaction,
        ))?))
    }
}
async fn resolve(
    manager: &str,
    mode: &str,
    names: &[String],
    selection: &Selection,
    apply: bool,
    notices: &[Value],
    expected: &Value,
) -> Result<Value> {
    let exe = ["/usr/bin/python3", "/usr/libexec/platform-python"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .ok_or(crate::language::Msg("server.automation.python"))?;
    let mut request = json!({"manager":manager,"mode":mode,"names":names,"catalog":COMPONENTS,"notices":notices,"expected":expected,
            "apply":apply,"transaction":selection.transaction,"start":selection.start,"end":selection.end,"confirm":selection.confirm,"impact":selection.impact});
    if mode == "configure" {
        // A matching version is a review hint, never a successful APT receipt.
        request["last_plan"] = request["expected"].take();
    }
    let mut cmd = program(exe);
    cmd.kill_on_drop(!apply)
        .env("LANG", "C.UTF-8")
        .args(["-I", "-B", "-c", PYTHON]);
    let result = if manager == "apt" {
        // The worker retains its lock until dpkg exits, even when its caller
        // has already timed out. Never put the input in the process list.
        let response = apt::exchange(&mut cmd, &request, (!apply).then_some(180)).await;
        if apply {
            response.context(MissingMutationReply)?
        } else {
            response.map_err(|e| crate::language::Msg("server.automation.python_apt").because(e))?
        }
    } else {
        let raw = output(
            cmd.arg(request.to_string()),
            if apply { 7200 } else { 180 },
            800 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.automation.package_response").because(e))?;
        serde_json::from_slice(&raw)
            .map_err(|e| crate::language::Msg("server.automation.package_module").because(e))?
    };
    adapter_result(result)
}

fn package_text(value: &Value) -> Option<Text> {
    Text::from_server(value).filter(|label| label.key.starts_with("server.package."))
}

// Python is a private adapter. Keep the public string arrays for older
// clients and send validated labels alongside them for other viewers.
fn adapter_result(mut reply: Value) -> Result<Value> {
    let invalid = Msg("server.automation.package_module");
    if reply.get("error").is_some() {
        bail!(package_text(&reply["presentation"]).ok_or(invalid)?);
    }
    fn attach(row: &mut Value, invalid: Msg) -> Result<()> {
        if let Some(blocked) = row.get_mut("blocked") {
            let messages = blocked
                .as_array()
                .ok_or(invalid)?
                .iter()
                .map(|value| package_text(value).ok_or(invalid))
                .collect::<Result<Vec<_>, _>>()?;
            if !messages.is_empty() {
                *blocked = json!(messages.iter().map(Text::english).collect::<Vec<_>>());
                row["blocked_labels"] = json!(messages);
            }
        }
        Ok(())
    }
    attach(&mut reply, invalid)?;
    if let Some(recovery) = reply.get_mut("recovery") {
        attach(recovery, invalid)?;
    }
    Ok(reply)
}

fn describe(record: &mut Value, field: &str, message: impl Into<Text>) {
    let label = message.into();
    record[field] = json!(label.english());
    record["labels"][field] = json!(label);
}

// Display a copy only, after permissions, approval and transaction checks.
// Never derive a warning, action or retry from the translated wording.
pub(crate) fn present(action: &str, reply: &mut Value) {
    if !matches!(
        action,
        "package-list"
            | "package-install-plan"
            | "package-upgrade-plan"
            | "package-configure-plan"
            | "system-boot"
    ) {
        return;
    }
    fn warnings(row: &mut Value) {
        let Some(list) = row["blocked"].as_array() else {
            return;
        };
        if list.is_empty() || list.iter().any(|item| !item.is_string()) {
            return;
        }
        let labels = list
            .iter()
            .enumerate()
            .map(|(i, original)| {
                package_text(&row["blocked_labels"][i])
                    .unwrap_or_else(|| Text::original(original.as_str().unwrap_or_default()))
            })
            .collect::<Vec<_>>();
        row["blocked"] = json!(labels.iter().map(Text::to_string).collect::<Vec<_>>());
        row["blocked_labels"] = json!(labels);
    }
    fn label(row: &mut Value, field: &str) {
        let Some(original) = row[field].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let message =
            Text::from_server(&row["labels"][field]).unwrap_or_else(|| Text::original(original));
        row[field] = json!(message.to_string());
        row["labels"] = json!({(field):message});
    }
    warnings(reply);
    if let Some(recovery) = reply.get_mut("recovery") {
        warnings(recovery);
    }
    label(reply, "reason");
    for name in ["activity", "window_result"] {
        if let Some(row) = reply.get_mut(name) {
            label(row, "message");
        }
    }
}
pub(crate) async fn advisories(notices: &[Value]) -> Result<Value> {
    let manager = manager()?;
    resolve(
        manager,
        "list",
        &[],
        &Selection::default(),
        false,
        notices,
        &Value::Null,
    )
    .await
}

#[derive(Clone, Copy, PartialEq)]
enum Run {
    Plan,
    Apply,
    AptWorker,
}

async fn transact(root: &Path, manager: &str, mode: &str, data: &Value, run: Run) -> Result<Value> {
    let apply = run != Run::Plan;
    let mut choice: Selection = serde_json::from_value(data.clone())
        .map_err(|e| crate::language::Msg("server.automation.package_options").because(e))?;
    let selected = choice.names(mode)?;
    let now = now();
    if mode != "list" {
        choice.window(apply, now)?;
    }
    let current = boot();
    let scheduled = choice.start > now;
    if apply {
        ensure!(
            !scheduled || data["immediate_only"] != true,
            crate::language::Msg("server.automation.outside")
        );
        ensure!(
            choice.confirm
                && !choice.transaction.is_empty()
                && choice.token(manager, mode, &current, &selected)? == choice.plan,
            crate::language::Msg("server.automation.package_plan")
        );
        ensure!(
            !scheduled || mode == "upgrade",
            crate::language::Msg("server.automation.immediate")
        );
        if manager == "apt" {
            ensure!(
                !current.is_empty()
                    && choice.transaction.len() == 64
                    && choice.transaction.bytes().all(|b| b.is_ascii_hexdigit()),
                crate::language::Msg("server.automation.boot_apt")
            );
        }
    }
    let change = apply && !scheduled;
    let expected = if run == Run::AptWorker {
        ensure!(
            change && manager == "apt",
            crate::language::Msg("server.automation.apt_window")
        );
        apt::prepare(root, mode, &selected, &choice).await?
    } else if change && manager == "apt" {
        ensure!(
            root == Path::new(crate::gateway::ROOT),
            crate::language::Msg("server.automation.executor_folder")
        );
        return apt::launch(mode, choice).await;
    } else if mode == "configure" && manager == "apt" {
        apt::last_plan(root)?
    } else if mode == "list" && manager == "apt" {
        apt::expected(root)?
    } else {
        Value::Null
    };
    let mut result = resolve(manager, mode, &selected, &choice, change, &[], &expected).await?;
    if mode != "list" {
        if apply {
            let empty = result["changes"].as_array().is_some_and(|s| s.is_empty());
            ensure!(
                result["blocked"].as_array().is_some_and(|s| s.is_empty()),
                crate::language::Msg("server.automation.blocked")
            );
            // A disappearing APT candidate must also invalidate a future
            // window. Only a locked check of a prior success may accept a
            // previously non-empty plan as an idempotent no-op.
            if !empty || manager == "apt" {
                ensure!(
                    result["transaction"] == choice.transaction,
                    crate::language::Msg("server.automation.versions_changed")
                );
                ensure!(
                    result["possible_reboot"] != true || choice.impact,
                    crate::language::Msg("server.automation.services_restart")
                );
            }
            result["scheduled"] = json!(scheduled && !empty);
            result["unchanged"] = json!(empty);
            if change && !empty {
                ensure!(
                    result["applied"] == true,
                    crate::language::Msg("server.automation.package_result")
                );
                let changes = result["changes"]
                    .as_array()
                    .ok_or(crate::language::Msg("server.automation.result"))?;
                let previous = stored(root, RECEIPT).context(MissingMutationReply)?;
                let kernel_pending =
                    previous["kernel_update"] == true && previous["boot"] == current;
                let mut record = json!({"at":now,"boot":current,"mode":mode,"state":"done",
                    "kernel_update":kernel_pending||changes.iter().any(|r|r["kernel"]==true),
                    "packages":changes.iter().map(|r|json!({"id":r["id"],"version":r["version"]})).collect::<Vec<_>>(),
                    "services":result["services"],"possible_reboot":result["possible_reboot"]});
                if manager == "apt" && mode != "configure" {
                    record["apt_approval"] = json!(choice.plan);
                }
                write_atomic(&root.join(RECEIPT), serde_json::to_vec(&record)?, 0o600)
                    .context(MissingMutationReply)?;
            }
        }
        choice.transaction = text(&result, "transaction")?.to_owned();
        result["plan"] = json!(choice.token(manager, mode, &current, &selected)?);
        result["start"] = json!(choice.start);
        result["end"] = json!(choice.end);
    }
    result["system"] = if change {
        boot_status(root).context(MissingMutationReply)?
    } else {
        boot_status(root)?
    };
    result["manager"] = json!(manager);
    Ok(result)
}

const ACTIVITY: &str = "os-operation-status";
const LAST_SYNC: &str = "os-last-refresh";

// Show a durable status after navigation. A lost worker cannot be treated
// as success and never starts another write by itself.
async fn activity(node: &Node) -> Result<Value> {
    let mut record = node
        .db
        .load::<Value>(ACTIVITY)
        .await?
        .unwrap_or(Value::Null);
    if record["state"] == "running" && !node.operation_active(field(&record, "request")) {
        record["state"] = json!("unknown");
        describe(&mut record, "message", Msg("server.package.unconfirmed"));
    }
    if let Some(fields) = record.as_object_mut() {
        fields.remove("request");
    }
    Ok(record)
}
async fn package_action(node: &Node, action: &str, data: &Value) -> Result<Value> {
    let mut record = json!({"action":action,"state":"running","started":now(),"request":text(data,"request_id")?});
    node.db.save(ACTIVITY, &record).await?;
    let mut result = dispatch(node, action, data.clone()).await;
    record["finished"] = json!(now());
    if let Ok(reply) = &mut result {
        record["count"] = json!(reply["changes"].as_array().map_or(0, Vec::len));
        if action == "package-upgrade" && reply["scheduled"] == true {
            // The broker has only checked the selection. The local transaction
            // below is the sole authority to run this operation in the future.
            match schedule(node, data, record.clone()).await {
                Ok(summary) => {
                    reply["pending"] = summary;
                    return result;
                }
                Err(error) => result = Err(error),
            }
        }
    }
    let mut reply = match result {
        Ok(reply) => reply,
        Err(error) => {
            record["state"] = json!(if error.is::<MissingMutationReply>() {
                "unknown"
            } else {
                "failed"
            });
            describe(
                &mut record,
                "message",
                crate::problem::short_detail(&error, 360),
            );
            if node
                .db
                .finish_write(move |db| put(db, ACTIVITY, &record))
                .await
                .is_err()
            {
                eprintln!("Arivo: {}", Msg("server.package.status_failed"));
            }
            return Err(error);
        }
    };
    // A confirmed external change cannot be rolled back by SQLite. Preserve
    // the broker's reply in the normal idempotency receipt, including warnings.
    record["state"] = json!(if reply["unchanged"] == true {
        "unchanged"
    } else {
        "done"
    });
    if action == "package-refresh" {
        let refreshed = reply["refreshed"].as_i64().unwrap_or_else(now);
        if node
            .db
            .finish_write(move |db| put(db, LAST_SYNC, &refreshed))
            .await
            .is_err()
        {
            reply["status_failed"] = json!(true);
            record["status_failed"] = json!(true);
        }
    }
    if node
        .db
        .finish_write(move |db| put(db, ACTIVITY, &record))
        .await
        .is_err()
    {
        reply["status_failed"] = json!(true);
    }
    Ok(reply)
}

fn refresh_error(stderr: &[u8]) -> Msg {
    let s = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let matches = |terms: &[&str]| terms.iter().any(|term| s.contains(term));
    if matches(&[
        "could not get lock",
        "unable to acquire",
        "unable to lock",
        "another app",
        "locked by",
    ]) {
        Msg("server.package.refresh_busy")
    } else if matches(&[
        "no_pubkey",
        "signature",
        "not signed",
        "certificate",
        "gpg",
        "signed-by",
    ]) {
        Msg("server.package.refresh_signature")
    } else if matches(&[
        "temporary failure resolving",
        "could not resolve",
        "network is unreachable",
        "failed to connect",
        "connection failed",
        "timed out",
        "timeout",
        "curl error",
    ]) {
        Msg("server.package.refresh_network")
    } else if matches(&[
        "401 ",
        "403 ",
        "forbidden",
        "unauthorized",
        "permission denied",
    ]) {
        Msg("server.package.refresh_access")
    } else if matches(&[
        "404 ",
        "does not have a release file",
        "malformed",
        "invalid entry",
    ]) {
        Msg("server.package.refresh_addresses")
    } else {
        Msg("server.package.refresh_failed")
    }
}

// Read the diagnostic stream locally. Never echo repository credentials,
// mirror URLs or the raw output of the package manager.
async fn refresh_metadata(command: &mut tokio::process::Command) -> Result<()> {
    use std::{process::Stdio, time::Duration};
    use tokio::io::AsyncReadExt;
    let mut process = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| crate::language::Msg("server.automation.package_start").because(e))?;
    let mut errors = process
        .stderr
        .take()
        .ok_or(crate::language::Msg("server.automation.no_reply"))?;
    let mut prefix = Vec::new();
    tokio::time::timeout(Duration::from_secs(480), async {
        (&mut errors)
            .take(64 * 1024)
            .read_to_end(&mut prefix)
            .await?;
        tokio::io::copy(&mut errors, &mut tokio::io::sink()).await?;
        let status = process.wait().await?;
        ensure!(status.success(), refresh_error(&prefix));
        Ok::<_, anyhow::Error>(())
    })
    .await
    .map_err(|e| crate::language::Msg("server.automation.refresh_timeout").because(e))?
}

pub async fn execute(root: &Path, action: &str, data: &Value) -> Result<Value> {
    if action == "system-boot" {
        return boot_status(root);
    }
    if action == "server-reboot" {
        let _hold = runtime::lock(root)?;
        let (command, ticket) = reboot_command(root, data, true)?;
        submit_reboot(root, command, std::time::Duration::from_secs(20)).await?;
        return Ok(ticket);
    }
    let manager = manager()?;
    let run = if action.ends_with("-plan") {
        Run::Plan
    } else {
        Run::Apply
    };
    let _hold = if action == "package-refresh"
        || manager != "apt"
            && matches!(
                action,
                "package-install-checked" | "package-upgrade-checked"
            ) {
        Some(runtime::lock(root)?)
    } else {
        None
    };
    match action {
        "package-refresh" => {
            let mut cmd = if manager == "apt" {
                let mut apt = program("/usr/bin/apt-get");
                apt.args([
                    "-q",
                    "-o",
                    "DPkg::Lock::Timeout=0",
                    "-o",
                    "APT::Update::Error-Mode=any",
                    "-o",
                    "Acquire::AllowInsecureRepositories=false",
                    "update",
                ]);
                apt
            } else {
                let mut dnf = program(if manager == "dnf" {
                    "/usr/bin/dnf"
                } else {
                    "/usr/bin/dnf5"
                });
                dnf.args(["--refresh", "--assumeno", "makecache"]);
                dnf
            };
            refresh_metadata(&mut cmd).await?;
            let catalog = resolve(
                manager,
                "list",
                &[],
                &Selection::default(),
                false,
                &[],
                &Value::Null,
            )
            .await
            .map_err(|e| crate::language::Msg("server.automation.list_read").because(e))?;
            ensure!(
                catalog["indexed"] != false,
                crate::language::Msg("server.automation.no_index")
            );
            Ok(
                json!({"refreshed":now(),"manager":manager,"updates":catalog["updates"].as_array().map_or(0,Vec::len)}),
            )
        }
        "package-list" => transact(root, manager, "list", &json!({}), Run::Plan).await,
        "package-install-plan" | "package-install-checked" => {
            transact(root, manager, "install", data, run).await
        }
        "package-upgrade-plan" | "package-upgrade-checked" => {
            transact(root, manager, "upgrade", data, run).await
        }
        "package-configure-checked-plan" | "package-configure-checked" => {
            ensure!(
                manager == "apt",
                crate::language::Msg("server.automation.dpkg_only")
            );
            ensure!(
                data.as_object()
                    .is_some_and(|fields| fields.keys().all(|key| run == Run::Apply
                        && matches!(
                            key.as_str(),
                            "request_id"
                                | "confirm"
                                | "plan"
                                | "transaction"
                                | "start"
                                | "end"
                                | "impact"
                        ))),
                crate::language::Msg("server.automation.configuration")
            );
            transact(root, manager, "configure", data, run).await
        }
        "package-upgrade" | "package-install" | "package-configure-plan" | "package-configure" => {
            bail!(crate::language::Msg("server.automation.upgrade"))
        }
        _ => bail!(crate::language::Msg("server.automation.package_action")),
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    id: Uuid,
    selection: Selection,
}
impl Pending {
    fn summary(&self) -> Value {
        json!({"id":self.id,"start":self.selection.start,"end":self.selection.end,"packages":self.selection.packages})
    }
}
async fn schedule(node: &Node, data: &Value, mut record: Value) -> Result<Value> {
    let pending = Pending {
        id: Uuid::new_v4(),
        selection: serde_json::from_value(data.clone())?,
    };
    record["state"] = json!("scheduled");
    let audit = Store::announcement_writer(
        UpdatePage::System,
        None,
        &Msg("server.package.scheduled").presentation(),
    );
    node.db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            ensure!(
                get::<Pending>(&tx, PENDING)?.is_none(),
                crate::language::Msg("server.automation.cancel_os")
            );
            put(&tx, PENDING, &pending)?;
            put(&tx, ACTIVITY, &record)?;
            audit(&tx)?;
            tx.commit()?;
            Ok(pending.summary())
        })
        .await
}

// Cancellation and dispatch both consume exactly one reviewed window.
// A metadata refresh might already have replaced its activity record.
fn take_window(db: &rusqlite::Connection, id: Uuid) -> Result<Option<Pending>> {
    let Some(job) = get::<Pending>(db, PENDING)?.filter(|job| job.id == id) else {
        return Ok(None);
    };
    ensure!(
        db.execute("DELETE FROM kv WHERE k=?", [PENDING])? == 1,
        crate::language::Msg("server.automation.window_changed")
    );
    db.execute(
        "DELETE FROM kv WHERE k=? AND json_extract(v,'$.state')='scheduled'",
        [ACTIVITY],
    )?;
    Ok(Some(job))
}

// Check raw tickets before filtering out the boot ID for delegated callers.
pub(crate) fn confirms_boot(reply: &Value, expected: &str) -> bool {
    !expected.is_empty() && field(reply, "boot") == expected && reply["state"] == "pending"
}

// These fields survive sanitization of a delegated receipt. Other
// operations have their own result contracts.
pub(crate) fn confirmation(action: &str, reply: &Value) -> Option<bool> {
    let confirmed = match action {
        "server-reboot" => return Some(reply["state"] == "pending"),
        "package-cancel" => reply["cancelled"] == true,
        "package-refresh" => reply["refreshed"].as_i64().is_some_and(|time| time > 0),
        "package-install" | "package-upgrade" | "package-configure" => {
            let flags = ["scheduled", "applied", "unchanged"];
            flags
                .iter()
                .all(|key| reply.get(key).is_none_or(Value::is_boolean))
                && flags.into_iter().filter(|key| reply[*key] == true).count() == 1
                && (reply["scheduled"] != true || action == "package-upgrade")
        }
        _ => return None,
    };
    Some(confirmed && reply.get("state").is_none_or(|state| state == "done"))
}

async fn dispatch(node: &Node, action: &str, data: Value) -> Result<Value> {
    let immediate = data["immediate_only"] == true;
    let reply = node
        .broker
        .run(Task::Packages {
            action: executor_action(action).to_owned(),
            data,
        })
        .await?;
    // A valid envelope with an incomplete payload does not acknowledge
    // a mutation. In particular a scheduled tick cannot schedule itself.
    ensure!(
        confirmation(action, &reply) != Some(false) && (!immediate || reply["scheduled"] != true),
        MissingMutationReply
    );
    Ok(reply)
}
pub async fn call(node: &Node, action: &str, data: Value) -> Result<Value> {
    let _guard = if matches!(
        action,
        "package-install"
            | "package-upgrade"
            | "package-configure"
            | "package-cancel"
            | "server-reboot"
            | "package-refresh"
    ) {
        Some(node.write_slot().await?)
    } else {
        None
    };
    if action == "package-cancel" {
        ensure!(
            data["confirm"] == true,
            crate::language::Msg("server.automation.cancel_window")
        );
        let id = Uuid::parse_str(text(&data, "id")?)
            .map_err(|e| crate::language::Msg("server.automation.current_window").because(e))?;
        let audit = Store::announcement_writer(
            UpdatePage::System,
            None,
            &Msg("server.package.cancelled").presentation(),
        );
        node.db
            .run(move |db| {
                let tx = db.transaction()?;
                take_window(&tx, id)?
                    .ok_or(crate::language::Msg("server.automation.current_window"))?;
                audit(&tx)?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        return Ok(json!({"cancelled":true}));
    }
    let pending = node.db.load::<Pending>(PENDING).await?;
    if matches!(action, "package-list" | "system-boot") && !node.broker.enabled() {
        let mut reply = json!({"available":false,"choices":[],"updates":[]});
        describe(&mut reply, "reason", Msg("server.package.executor"));
        return Ok(reply);
    }
    if matches!(
        action,
        "package-install" | "package-upgrade" | "package-configure" | "server-reboot"
    ) {
        ensure!(
            pending.is_none(),
            crate::language::Msg("server.automation.wait_os")
        );
    }
    let mut result = if matches!(
        action,
        "package-install" | "package-upgrade" | "package-configure" | "package-refresh"
    ) {
        package_action(node, action, &data).await?
    } else if action == "package-list" {
        let record = activity(node).await?;
        let last = node.db.load::<i64>(LAST_SYNC).await?;
        if record["state"] == "running" {
            return Ok(json!({"available":true,"busy":true,"activity":record,"refreshed":last}));
        }
        let mut current = dispatch(node, action, data.clone()).await?;
        current["activity"] = record;
        current["refreshed"] = json!(last);
        current
    } else {
        dispatch(node, action, data.clone()).await?
    };
    let audit = if matches!(action, "package-list" | "system-boot") {
        result["available"] = json!(true);
        result["pending"] = json!(pending.map(|p| p.summary()));
        result["window_result"] = json!(node.db.load::<Value>("os-window-result").await?);
        return Ok(result);
    } else if action == "package-refresh" {
        node.db
            .record_text(
                "packages",
                Some(("local", "owner", "done")),
                Msg("server.package.refreshed"),
            )
            .await
    } else if action == "server-reboot" {
        ensure!(
            confirms_boot(&result, field(&data, "boot")),
            MissingMutationReply
        );
        let audit = Store::announcement_writer(
            UpdatePage::System,
            None,
            &Msg("server.package.reboot").presentation(),
        );
        node.db.run(move |db| audit(db)).await
    } else if result["applied"] == true {
        let values = |key: &str| json!({"packages":result["changes"].as_array().into_iter().flatten().take(32).map(|p|json!({"id":p["id"],"version":p[key]})).collect::<Vec<_>>()});
        let message = Text {
            key: "server.package.verified",
            args: json!({"count":result["changes"].as_array().map_or(0,Vec::len)}),
        };
        let audit = Store::write_event(
            "update",
            Some(("local", "owner", "done")),
            message.english(),
            crate::timeline::delta(&values("current"), &values("version")),
            json!({"destination":UpdatePage::System,"presentation":message}),
        );
        node.db.run(move |db| audit(db)).await
    } else {
        return Ok(result);
    };
    if audit.is_err() {
        result["audit_failed"] = json!(true);
    }
    Ok(result)
}
pub async fn tick(node: &Node) -> Result<()> {
    let Some(job) = node.db.load::<Pending>(PENDING).await? else {
        return Ok(());
    };
    if job.selection.start > now() {
        return Ok(());
    }
    let Ok(_lock) = node.write_slot().await else {
        return Ok(());
    };
    // Reserve in durable storage before dispatch. A crash can leave unknown
    // state, but cannot replay a partially applied package transaction.
    let Some((job, mut record)) = node
        .db
        .run(move |db| {
            let tx = db.transaction()?;
            let Some(job) = take_window(&tx, job.id)? else {
                return Ok(None);
            };
            if job.selection.start > now() {
                return Ok(None);
            }
            let mut record = job.summary();
            record["state"] = json!("unknown");
            put(&tx, "os-window-result", &record)?;
            tx.commit()?;
            Ok(Some((job, record)))
        })
        .await?
    else {
        return Ok(());
    };
    let result = if job.selection.end <= now() {
        Err(anyhow::anyhow!(crate::language::Msg(
            "server.automation.missed"
        )))
    } else {
        let mut request = json!(job.selection);
        request["immediate_only"] = json!(true);
        dispatch(node, "package-upgrade", request).await
    };
    let state = match &result {
        Ok(_) => "done",
        Err(e) if e.is::<MissingMutationReply>() => "unknown",
        Err(_) => "failed",
    };
    let reason = result
        .err()
        .map(|e| crate::problem::short_detail(&e, 360))
        .unwrap_or_else(|| Msg("server.package.window_done").presentation());
    record["state"] = json!(state);
    describe(&mut record, "message", reason.clone());
    node.db.save("os-window-result", &record).await?;
    let audit = Store::announcement_writer(
        UpdatePage::System,
        Some(("local", "scheduler", state)),
        &reason,
    );
    node.db.run(move |db| audit(db)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn package_labels_never_change_approval_or_expose_adapter_diagnostics() -> Result<()> {
        let held = json!({"key":"server.package.held","args":{"package":"app:amd64"}});
        let mut plan = adapter_result(
            json!({"transaction":"approved","changes":[],"plan":"fixture",
            "blocked":[held],"recovery":{"blocked":[held],"count":1}}),
        )?;
        let problem = json!({"key":"server.package.package_problem","args":{
            "package":"app:amd64","stage":Msg("server.package.stage_unpack").presentation(),
            "detail":Msg("server.package.denied").presentation()}});
        let err =
            adapter_result(json!({"error":"private detail","presentation":problem})).unwrap_err();
        assert!(!err.to_string().contains("private detail"));
        assert!(
            adapter_result(
                json!({"blocked":[{"key":"server.value.literal","args":{"value":"private"}}]})
            )
            .is_err()
        );
        assert!(adapter_result(json!({"blocked":[null]})).is_err());
        plan["activity"] = json!({"message":"legacy report","state":"unknown"});
        for (tag, hold, denied) in [
            ("en", "Version held", "Access denied"),
            ("de", "Version zurückgehalten", "Zugriff verweigert"),
            ("ru", "Удержана версия", "Отказ в доступе"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let mut view = plan.clone();
                    present("package-upgrade-plan", &mut view);
                    for row in [&view, &view["recovery"]] {
                        assert!(row["blocked"][0].as_str().unwrap().contains(hold));
                        assert_eq!(row["blocked_labels"][0], held);
                    }
                    assert_eq!(
                        view["activity"]["labels"]["message"]["args"]["text"],
                        "legacy report"
                    );
                    assert!(needs_repair(&view));
                    assert!(
                        err.to_string().contains(denied) && err.to_string().contains("app:amd64")
                    );
                    for key in ["plan", "transaction", "changes"] {
                        assert_eq!(view[key], plan[key]);
                    }
                })
                .await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn repository_failures_are_actionable_and_do_not_echo_the_remote_url() -> Result<()> {
        for (msg, expected) in [
            ("E: Could not get lock /var/lib/apt/lists/lock", "busy"),
            ("Temporary failure resolving", "network"),
            ("NO_PUBKEY 7543", "signature"),
            ("401 Unauthorized", "permissions"),
            ("404 Not Found", "addresses"),
            ("daemon unavailable", "log"),
        ] {
            let mut cmd = program("/bin/sh");
            cmd.args([
                "-c",
                r#"echo "$1 https://login:do-not-print@example.invalid/apt" >&2; exit 100"#,
                "test",
                msg,
            ]);
            let error = refresh_metadata(&mut cmd).await.unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("do-not-print") && !error.contains("example.invalid"));
        }
        refresh_metadata(&mut program("/usr/bin/true")).await?;
        Ok(())
    }
    #[tokio::test]
    async fn in_flight_package_check_is_visible_after_navigation_and_a_failure_preserves_success()
    -> Result<()> {
        use tokio::sync::oneshot;
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::UnixListener,
        };
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let db = crate::store::Store::open(&root.join("data.sqlite"))?;
        let path = root.join("broker.sock");
        let sock = UnixListener::bind(&path)?;
        let node = Node::new(db.clone(), root.to_owned(), Some(path));
        let (ready, await_ready) = oneshot::channel();
        let (resume, await_resume) = oneshot::channel();
        let broker = tokio::spawn(async move {
            let mut pause = Some((ready, await_resume));
            for action in [
                "package-refresh",
                "package-list",
                "package-refresh",
                "package-list",
            ] {
                let (mut client, _) = sock.accept().await?;
                let count = client.read_u32().await?;
                let mut input = vec![0; count as usize];
                client.read_exact(&mut input).await?;
                let Task::Packages { action: verb, .. } = serde_json::from_slice(&input)? else {
                    bail!("unexpected operation")
                };
                assert_eq!(action, verb);
                let reply = if let Some((ready, resume)) = pause.take() {
                    ready.send(()).unwrap();
                    resume.await?;
                    json!({"data":{"refreshed":1721599789,"updates":0,"manager":"apt"}})
                } else if verb == "package-refresh" {
                    json!({"error":"Пакетный менеджер занят."})
                } else {
                    json!({"data":{"updates":[],"choices":[],"indexed":true,"manager":"apt"}})
                };
                let bytes = serde_json::to_vec(&reply)?;
                client.write_u32(bytes.len() as u32).await?;
                client.write_all(&bytes).await?;
            }
            Ok::<_, anyhow::Error>(())
        });
        let origin = node.clone();
        let id = Uuid::new_v4();
        let task = tokio::spawn(async move {
            origin
                .call("package-refresh", json!({"request_id":id}))
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(8), await_ready).await??;
        let pending = node.call("package-list", json!({})).await?;
        assert_eq!(pending["busy"], true);
        assert!(pending["activity"].get("request").is_none());
        assert_eq!(pending["activity"]["state"], "running");
        assert!(
            node.call("package-refresh", json!({"request_id":Uuid::new_v4()}))
                .await
                .is_err()
        );
        resume.send(()).unwrap();
        assert_eq!(task.await??["updates"], 0);
        let done = node.call("package-list", json!({})).await?;
        assert_eq!(done["refreshed"], 1721599789);
        assert_eq!(done["activity"]["state"], "done");
        assert_eq!(
            node.call("package-refresh", json!({"request_id":id}))
                .await?["updates"],
            0
        );
        assert!(
            node.call("package-refresh", json!({"request_id":Uuid::new_v4()}))
                .await
                .is_err()
        );
        let failed = node.call("package-list", json!({})).await?;
        assert_eq!(failed["activity"]["state"], "failed");
        assert_eq!(failed["refreshed"], 1721599789);
        broker.await??;
        db.save(
            ACTIVITY,
            &json!({"state":"running","request":Uuid::new_v4()}),
        )
        .await?;
        assert_eq!(activity(&node).await?["state"], "unknown");
        Ok(())
    }
    #[test]
    fn package_selection_cannot_turn_into_shell_arguments() -> Result<()> {
        for bad in [
            "../repo",
            "--allow-remove",
            "https://example.test/x.deb",
            "-x",
            "tree 1",
            "curl;whoami",
            "docker*",
            "file:/tmp/pkg",
        ] {
            let picked = Selection {
                component: bad.into(),
                ..Default::default()
            };
            assert!(picked.names("install").is_err());
            let update = Selection {
                packages: vec![format!("{bad}:amd64")],
                ..Default::default()
            };
            assert!(update.names("upgrade").is_err());
        }
        let mut request = Selection {
            packages: vec!["libc6:amd64".into(), "perl-base:amd64".into()],
            ..Default::default()
        };
        let ids = request.names("upgrade")?;
        request.window(false, 1000)?;
        let proof = request.token("apt", "upgrade", "a", &ids)?;
        assert_ne!(request.token("apt", "upgrade", "b", &ids)?, proof);
        request.end += 1;
        assert_ne!(request.token("apt", "upgrade", "a", &ids)?, proof);
        assert!(request.window(true, 5000).is_err());
        assert!(
            Selection {
                start: 500,
                end: i64::MAX,
                ..Default::default()
            }
            .window(false, 300)
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn reboot_requires_independent_confirmation_and_a_new_boot_id() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let state = execute(root, "system-boot", &json!({})).await?;
        let yes = json!({"boot":state["boot"],"confirmation":state["hostname"],"confirm":true});
        assert!(reboot_command(root, &json!({"confirm":true}), false).is_err());
        let (cmd, mut marker) = reboot_command(root, &yes, false)?;
        assert!(confirms_boot(&marker, text(&state, "boot")?));
        assert!(!confirms_boot(&marker, "other-boot"));
        assert!(!confirms_boot(
            &json!({"state":"pending"}),
            text(&state, "boot")?
        ));
        assert!(!confirms_boot(&json!({"state":"pending","boot":""}), ""));
        assert_eq!(cmd.as_std().get_program(), "/usr/bin/systemd-run");
        assert!(cmd.as_std().get_args().any(|a| a == "--on-active=15s"));
        assert!(!root.join(RESTART).exists());
        write_atomic(&root.join(RESTART), serde_json::to_vec(&marker)?, 0o600)?;
        assert!(reboot_command(root, &yes, false).is_err());
        marker["boot"] = json!("previous-boot");
        write_atomic(&root.join(RESTART), serde_json::to_vec(&marker)?, 0o600)?;
        assert_eq!(boot_status(root)?["restart"]["state"], "returned");
        assert!(
            execute(
                root,
                "server-reboot",
                &json!({"boot":"old","confirm":false})
            )
            .await
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn reboot_timeout_keeps_the_guard_but_a_definite_refusal_releases_it() -> Result<()> {
        use std::time::Duration;
        let home = tempfile::tempdir()?;
        let root = home.path();
        let current = boot_status(root)?;
        let request =
            json!({"boot":current["boot"],"confirmation":current["hostname"],"confirm":true});
        for fake in ["/does-not-exist", "/usr/bin/false"] {
            let _marker = reboot_command(root, &request, true)?;
            let refused = submit_reboot(root, program(fake), Duration::from_secs(5))
                .await
                .unwrap_err();
            assert!(!refused.is::<MissingMutationReply>());
            assert!(!root.join(RESTART).exists());
        }
        let _marker = reboot_command(root, &request, true)?;
        let mut slow = program("/usr/bin/sleep");
        slow.arg("30");
        assert!(
            submit_reboot(root, slow, Duration::ZERO)
                .await
                .unwrap_err()
                .is::<MissingMutationReply>()
        );
        assert_eq!(boot_status(root)?["restart"]["state"], "pending");
        assert!(reboot_command(root, &request, false).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn only_an_atomically_reserved_package_window_reaches_the_executor() -> Result<()> {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::UnixListener,
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("broker.sock");
        let listener = UnixListener::bind(&path)?;
        let db = Store::open(Path::new(":memory:"))?;
        let node = Node::new(db.clone(), dir.path().into(), Some(path));
        let window =
            json!({"packages":["tree:amd64"],"start":now()-1,"end":now()+60,"confirm":true});
        let activity = json!({"action":"package-upgrade"});
        db.run(|db| {
            db.execute_batch(
                "CREATE TRIGGER blocked BEFORE INSERT ON events WHEN NEW.kind='update'
                BEGIN SELECT RAISE(FAIL,'blocked'); END",
            )?;
            Ok(())
        })
        .await?;
        assert!(schedule(&node, &window, activity.clone()).await.is_err());
        tick(&node).await?;
        assert!(db.load::<Value>(PENDING).await?.is_none());
        assert!(db.load::<Value>(ACTIVITY).await?.is_none());
        db.run(|db| {
            db.execute_batch(
                "DROP TRIGGER blocked;
                CREATE TRIGGER reject_reserve BEFORE INSERT ON kv WHEN NEW.k='os-window-result'
                BEGIN SELECT RAISE(FAIL,'blocked'); END",
            )?;
            Ok(())
        })
        .await?;
        let saved = schedule(&node, &window, activity.clone()).await?;
        assert!(schedule(&node, &window, activity).await.is_err());
        assert!(tick(&node).await.is_err());
        assert_eq!(db.load::<Pending>(PENDING).await?.unwrap().summary(), saved);
        assert_eq!(
            db.load::<Value>(ACTIVITY).await?.unwrap()["state"],
            "scheduled"
        );
        db.run(|db| {
            db.execute_batch("DROP TRIGGER reject_reserve")?;
            Ok(())
        })
        .await?;
        for (index, (response, expected)) in [
            (json!({"applied":true}), "done"),
            (json!({"unchanged":true}), "done"),
            (json!({"scheduled":true}), "unknown"),
            (json!({}), "unknown"),
            (Value::Null, "unknown"),
        ]
        .into_iter()
        .enumerate()
        {
            if index != 0 {
                schedule(&node, &window, json!({"action":"package-upgrade"})).await?;
            }
            let mock = async {
                let (mut client, _) = listener.accept().await?;
                let mut input = vec![0; client.read_u32().await? as usize];
                client.read_exact(&mut input).await?;
                let Task::Packages { action, data } = serde_json::from_slice(&input)? else {
                    bail!("unexpected operation")
                };
                assert_eq!(action, "package-upgrade-checked");
                assert_eq!(data["immediate_only"], true);
                assert!(db.load::<Value>(PENDING).await?.is_none());
                assert_eq!(
                    db.load::<Value>("os-window-result").await?.unwrap()["state"],
                    "unknown"
                );
                let reply = serde_json::to_vec(&json!({"data":response}))?;
                client.write_u32(reply.len() as u32).await?;
                client.write_all(&reply).await?;
                Ok::<_, anyhow::Error>(())
            };
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::try_join!(mock, tick(&node))?;
                tick(&node).await
            })
            .await??;
            assert_eq!(
                db.load::<Value>("os-window-result").await?.unwrap()["state"],
                expected
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn pending_window_can_be_cancelled_and_never_runs_after_expiry() -> Result<()> {
        let d = tempfile::tempdir()?;
        let node = Node::new(
            crate::store::Store::open(&d.path().join("db"))?,
            d.path().into(),
            None,
        );
        let mut job = Pending {
            id: Uuid::new_v4(),
            selection: Selection {
                start: now() + 120,
                end: now() + 240,
                ..Default::default()
            },
        };
        node.db.save(PENDING, &job).await?;
        tick(&node).await?;
        assert!(node.db.load::<Pending>(PENDING).await?.is_some());
        assert_eq!(job.summary()["id"], json!(job.id));
        assert!(
            call(
                &node,
                "package-cancel",
                json!({"id":"wrong","confirm":true})
            )
            .await
            .is_err()
        );
        assert_eq!(
            call(&node, "package-cancel", json!({"id":job.id,"confirm":true})).await?["cancelled"],
            true
        );
        job.selection.end = now() - 60;
        job.selection.start = now() - 900;
        node.db.save(PENDING, &job).await?;
        tick(&node).await?;
        let failed = node.db.load::<Value>("os-window-result").await?.unwrap();
        assert_eq!(failed["state"], "failed");
        tick(&node).await?;
        assert!(node.db.load::<Pending>(PENDING).await?.is_none());
        assert!(dispatch(&node, "package-list", json!({})).await.is_err());
        Ok(())
    }
    #[tokio::test]
    async fn installed_apt_selection_is_a_read_only_no_op() -> Result<()> {
        if manager().ok() != Some("apt")
            || !Path::new("/usr/lib/python3/dist-packages/apt").is_dir()
        {
            return Ok(());
        }
        let root = tempfile::tempdir()?;
        let cfg = json!({"component":"coreutils"});
        assert!(
            execute(root.path(), "package-install-plan", &cfg)
                .await
                .is_err()
        );
        let status = execute(root.path(), "package-list", &json!({})).await?;
        if let Some(record) = status["choices"]
            .as_array()
            .and_then(|a| a.iter().find(|row| !field(row, "current").is_empty()))
        {
            let plan = execute(
                root.path(),
                "package-install-plan",
                &json!({"component":record["name"]}),
            )
            .await?;
            assert_eq!(plan["changes"], json!([]));
            assert!(!plan["plan"].as_str().unwrap_or_default().is_empty());
        }
        Ok(())
    }
}
