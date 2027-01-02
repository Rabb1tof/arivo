//! Network changes are tentative until a fresh request confirms connectivity.
//! The rollback runs on this host even if the browser, agent or SSH session dies.
use crate::{
    broker::{output, program},
    language::{Msg, Text},
    util::{text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[path = "network_approval.rs"]
pub(crate) mod approval;

pub(crate) const STATE: &str = "pending-network";
pub(crate) const EXPECTED: [&str; 2] = ["ufw-v4.next", "ufw-v6.next"];
const LAST: &str = "network-outcome.json";
const RECOVERY: &str = "systemd/system/arivo-network-recover.service";
const TIMEOUT: i64 = 150;
const AUDIT: &str = "network-rollbacks";
const BATCH: usize = 32;

// Only these fixed paths are reachable from the broker and recovery CLI.
struct System<'a> {
    etc: &'a str,
    systemctl: &'a str,
    systemd_run: &'a str,
    ufw: &'a str,
}

const SYSTEM: System<'static> = System {
    etc: "/etc",
    systemctl: "/usr/bin/systemctl",
    systemd_run: "/usr/bin/systemd-run",
    ufw: "/usr/sbin/ufw",
};

// Other threads can fork while this file is locked. Close-on-exec does not
// release an inherited descriptor immediately, so explicitly unlock first.
struct NetworkLock(fs::File);
impl NetworkLock {
    async fn acquire(root: &Path, op: &str) -> Result<Self> {
        use tokio::time::{Duration, Instant, sleep};

        // A restarted service may already answer while discovery is still
        // verifying the proxy reload. Wait only for the lock, never replay a write.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let err = match crate::runtime::lock_raw(root) {
                Ok(file) => return Ok(Self(file)),
                Err(err) => err,
            };
            if !matches!(
                op,
                "route-save"
                    | "route-delete"
                    | "traefik-plan"
                    | "traefik-apply"
                    | "traefik-dashboard-set"
            ) || !matches!(err.downcast_ref(), Some(crate::problem::Busy::Project))
            {
                return Err(err);
            }
            sleep(Duration::from_millis(40)).await;
            if Instant::now() >= deadline {
                return Err(err);
            }
        }
    }
}
impl Drop for NetworkLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
const UNIT: &str = "[Unit]
Description=Arivo network rollback on startup
ConditionPathExists=/var/lib/arivo-executor/pending-network/state.json
After=local-fs.target ufw.service
Before=arivo.service arivo-agent.service
[Service]
Type=oneshot
UMask=0077
TimeoutStartSec=180
Restart=on-failure
RestartSec=10s
ExecStart=/usr/local/bin/arivo network-recover --boot
[Install]
WantedBy=multi-user.target
";

pub(crate) fn guard(root: &Path) -> Result<()> {
    ensure!(
        !root.join(STATE).try_exists()?,
        crate::language::Msg("server.gateway.pending")
    );
    Ok(())
}

pub fn pending(root: &Path) -> Result<Value> {
    let dir = root.join(STATE);
    if !dir.try_exists()? {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&crate::runtime::read_limited(
        &dir.join("state.json"),
        65536,
    )?)?)
}

pub(crate) fn check_deadline(root: &Path) -> Result<()> {
    ensure!(
        pending(root)?["deadline"]
            .as_i64()
            .is_some_and(|t| t > crate::now()),
        crate::language::Msg("server.gateway.expired")
    );
    Ok(())
}

fn caption(row: &Value, field: &str) -> Option<Text> {
    let original = row[field].as_str().filter(|s| !s.is_empty())?;
    Some(Text::from_server(&row["labels"][field]).unwrap_or_else(|| Text::original(original)))
}

pub(crate) fn summary(reply: &Value) -> Text {
    caption(reply, "summary")
        .or_else(|| caption(&reply["pending"], "summary"))
        .unwrap_or_else(|| Msg("server.network.settings").presentation())
}

// The broker and remote agents return strings for older readers. Render
// only after the response has passed through the caller's access policy.
pub(crate) fn present(action: &str, data: &mut Value) {
    if !matches!(
        action,
        "ports"
            | "ports-apply"
            | "ports-preview"
            | "ports-confirm"
            | "ports-cancel"
            | "proxy"
            | "proxy-apply"
            | "proxy-preview"
            | "proxy-confirm"
            | "proxy-cancel"
            | "route-save"
            | "route-delete"
            | "route-check"
            | "traefik-plan"
            | "traefik-apply"
            | "traefik-dashboard-set"
            | "domain-check"
            | "domain-dns"
            | "dns-options"
    ) {
        return;
    }
    fn show(row: &mut Value, field: &str) {
        if let Some(message) = caption(row, field) {
            row[field] = json!(message.to_string());
            if !row["labels"].is_object() {
                row["labels"] = json!({});
            }
            row["labels"][field] = json!(message);
        }
    }
    for field in ["summary", "warning", "reason", "resolver"] {
        show(data, field);
    }
    for field in ["pending", "outcome"] {
        if let Some(item) = data.get_mut(field) {
            show(item, "summary");
        }
    }
    if action == "dns-options" {
        for entry in data
            .get_mut("interfaces")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(labels) = entry["owners_labels"].as_array() {
                let rendered = labels
                    .iter()
                    .map(|message| Text::from_server(message).map(|t| t.to_string()))
                    .collect::<Option<Vec<_>>>();
                if let Some(names) = rendered.filter(|names| {
                    entry["owners"]
                        .as_array()
                        .is_some_and(|v| v.len() == names.len())
                }) {
                    entry["owners"] = json!(names);
                }
            }
        }
    }
    if action == "ports" {
        for rule in data
            .get_mut("rules")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            show(rule, "owner");
        }
        if let Some(labels) = data.get("app_labels").and_then(Value::as_object).cloned() {
            for (port, list) in labels {
                if let Some(names) = data
                    .get_mut("apps")
                    .and_then(|apps| apps.get_mut(&port))
                    .and_then(Value::as_array_mut)
                {
                    for (i, name) in names.iter_mut().enumerate() {
                        if let Some(text) = Text::from_server(&list[i]) {
                            *name = json!(text.to_string());
                        }
                    }
                }
            }
        }
    }
    for name in ["warnings", "affected", "overlap", "conflicts", "blockers"] {
        // Route plans carry exact addresses here. Firewall plans use the
        // same field name for descriptions that do need localization.
        if action == "traefik-plan" && name == "affected" {
            continue;
        }
        let Some(items) = data[name].as_array() else {
            continue;
        };
        let key = format!("{name}_labels");
        if items.is_empty() || items.iter().any(|v| !v.is_string()) {
            continue;
        }
        let messages = items
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                Text::from_server(&data[&key][i])
                    .unwrap_or_else(|| Text::original(raw.as_str().unwrap_or_default()))
            })
            .collect::<Vec<_>>();
        data[name] = json!(messages.iter().map(Text::to_string).collect::<Vec<_>>());
        data[key] = json!(messages);
    }
}

pub fn outcome(root: &Path) -> Value {
    let Ok(data) = crate::runtime::read_limited(&root.join(LAST), 8192) else {
        return Value::Null;
    };
    let Ok(mut event) = serde_json::from_slice::<Value>(&data) else {
        return Value::Null;
    };
    let label = Text::from_server(&event["labels"]["summary"]);
    if let Some(fields) = event.as_object_mut() {
        fields.retain(|name, _| {
            matches!(
                name.as_str(),
                "id" | "ok" | "kind" | "confirmed" | "time" | "summary"
            )
        });
        if let Some(message) = label {
            event["labels"] = json!({"summary":message});
        }
        event
    } else {
        Value::Null
    }
}

// Private broker outbox. Only these fields travel to the local SQLite
// writer, never an old request body, the confirmation ticket or raw rules.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rollback {
    pub id: String,
    pub time: i64,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<Value>,
}

fn rollback_log(root: &Path, ack: Value) -> Result<Value> {
    let dir = root.join(AUDIT);
    let valid = |id: &str| id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit());
    if !dir.try_exists()? {
        return Ok(json!([]));
    }
    // Original readers accept exactly id, time and summary. Keep that
    // format on disk and on the default read, even after binary rollback.
    let with_labels = ack == json!({"labels":true});
    if !ack.is_null() && !with_labels {
        let ids: Vec<String> = serde_json::from_value(ack)?;
        ensure!(
            ids.len() <= BATCH && ids.iter().all(|id| valid(id)),
            crate::language::Msg("server.gateway.audit_ack")
        );
        for id in ids {
            match fs::remove_file(dir.join(&id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => (),
            }
            let _ = fs::remove_file(dir.join(format!("{id}.label")));
        }
        fs::File::open(dir)?.sync_all()?;
        return Ok(Value::Null);
    }
    let mut batch = Vec::new();
    for file in fs::read_dir(&dir)? {
        let file = file?;
        let name = file.file_name();
        let Some(id) = name.to_str().filter(|name| valid(name)) else {
            continue;
        };
        let mut row: Rollback =
            serde_json::from_slice(&crate::runtime::read_limited(&file.path(), 8192)?)?;
        ensure!(
            row.id == id,
            crate::language::Msg("server.gateway.rollback_record")
        );
        row.presentation = if with_labels {
            crate::runtime::read_limited(&dir.join(format!("{id}.label")), 4096)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| Text::from_server(&v))
                .filter(|text| text.key.starts_with("server.network."))
                .map(|text| json!(text))
        } else {
            None
        };
        batch.push(row);
        if batch.len() == BATCH {
            break;
        }
    }
    batch.sort_by_key(|row| row.time);
    Ok(serde_json::to_value(batch)?)
}

fn timer(id: &str) -> String {
    format!(
        "arivo-network-{}",
        crate::util::digest(id).get(..16).unwrap()
    )
}

async fn install_recovery(sys: &System<'_>) -> Result<()> {
    let path = Path::new(sys.etc).join(RECOVERY);
    if path.exists() {
        ensure!(
            fs::read_to_string(&path)?
                .starts_with("[Unit]\nDescription=Arivo network rollback on startup\n"),
            crate::language::Msg("server.gateway.other_recovery")
        );
    }
    if fs::read_to_string(&path).ok().as_deref() != Some(UNIT) {
        write_atomic(&path, UNIT, 0o644)?;
        output(program(sys.systemctl).arg("daemon-reload"), 25, 4096).await?;
    }
    output(
        program(sys.systemctl).args(["enable", "arivo-network-recover.service"]),
        25,
        4096,
    )
    .await?;
    Ok(())
}

fn receipt_paths(config: &Path) -> Result<Vec<PathBuf>> {
    if !config.exists() {
        return Ok(vec![]);
    }
    let mut list = Vec::new();
    for entry in fs::read_dir(config)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("ufw-") && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            ensure!(
                entry.file_type()?.is_file(),
                crate::language::Msg("server.gateway.ufw_record")
            );
            list.push(entry.path());
        }
    }
    Ok(list)
}

// IPv6 and per-route receipts are optional. Record exactly what existed so
// a missing file cannot be mistaken for an intentionally absent one.
fn firewall_stamp(dir: &Path) -> Result<String> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.gateway.ufw_filename")))?;
        let limit = if matches!(name.as_str(), "user.rules" | "user6.rules") {
            16 * 1024 * 1024
        } else {
            8192
        };
        let bytes = crate::runtime::read_limited(&item.path(), limit)?;
        entries.push((
            name,
            item.metadata()?.mode() & 0o777,
            crate::util::digest(bytes),
        ));
    }
    entries.sort_unstable();
    Ok(crate::util::digest(serde_json::to_vec(&entries)?))
}

fn snapshot_firewall(base: &Path, backup: &Path) -> Result<()> {
    let cfg = base.join("arivo");
    let dst = backup.join("ufw");
    fs::create_dir(&dst)?;
    for v in ["user.rules", "user6.rules"] {
        let file = base.join("ufw").join(v);
        if file.try_exists()? {
            let meta = fs::symlink_metadata(&file)?;
            ensure!(
                meta.is_file(),
                crate::language::Msg("server.gateway.ufw_system")
            );
            write_atomic(
                &dst.join(v),
                crate::runtime::read_limited(&file, 16 * 1024 * 1024)?,
                meta.mode() & 0o777,
            )?;
        }
    }
    ensure!(
        dst.join("user.rules").is_file(),
        crate::language::Msg("server.gateway.ufw_missing")
    );
    for file in receipt_paths(&cfg)? {
        write_atomic(
            &dst.join(file.file_name().unwrap()),
            crate::runtime::read_limited(&file, 8192)?,
            0o600,
        )?;
    }
    write_atomic(&backup.join("ufw.sha256"), firewall_stamp(&dst)?, 0o600)
}
fn restore_firewall(base: &Path, backup: &Path) -> Result<bool> {
    let src = backup.join("ufw");
    let expected = crate::runtime::read_limited(&backup.join("ufw.sha256"), 64)
        .map_err(|e| crate::language::Msg("server.gateway.ufw_checksum").because(e))?;
    ensure!(
        src.join("user.rules").is_file() && firewall_stamp(&src)?.as_bytes() == expected,
        crate::language::Msg("server.gateway.ufw_copy")
    );
    let read = |path: &Path| -> Result<String> {
        Ok(String::from_utf8(crate::runtime::read_limited(
            path,
            16 * 1024 * 1024,
        )?)?)
    };
    let mut changes = Vec::new();
    for (family, name) in ["user.rules", "user6.rules"].into_iter().enumerate() {
        let goal = backup.join(EXPECTED[family]);
        if !goal.try_exists()? {
            continue;
        }
        let file = base.join("ufw").join(name);
        let original = src.join(name);
        let live = read(&file)?;
        let restored =
            crate::ports::rollback_rules(&read(&original)?, &read(&goal)?, &live, family)?;
        changes.push((file, live, restored, fs::metadata(original)?.mode() & 0o777));
    }
    // A revalidation error before the first invocation has nothing to undo.
    if changes.is_empty() {
        ensure!(
            !backup.join("ufw-ready").try_exists()?,
            crate::language::Msg("server.gateway.ufw_saved")
        );
        return Ok(false);
    }
    let cfg = base.join("arivo");
    let receipt = backup.join("removed-receipt");
    let removed = if receipt.try_exists()? {
        let name = String::from_utf8(crate::runtime::read_limited(&receipt, 256)?)?;
        let source = receipt_paths(&src)?
            .into_iter()
            .find(|f| f.file_name().and_then(|n| n.to_str()) == Some(&name))
            .ok_or(crate::language::Msg("server.gateway.ufw_marker"))?;
        ensure!(
            cfg.is_dir(),
            crate::language::Msg("server.gateway.ufw_markers")
        );
        Some((cfg.join(name), crate::runtime::read_limited(&source, 8192)?))
    } else {
        None
    };
    for (path, observed, data, mode) in changes {
        ensure!(
            read(&path)? == observed,
            crate::language::Msg("server.gateway.ufw_drift")
        );
        if observed != data {
            write_atomic(&path, data, mode)?;
        }
    }
    if let Some((path, data)) = removed
        && !path.try_exists()?
    {
        write_atomic(&path, data, 0o600)?;
    }
    Ok(true)
}

/// The caller holds the deployment lock from preview revalidation through
/// application. No network state is changed before the recovery job is armed.
pub async fn begin(root: &Path, kind: &str, summary: &Text) -> Result<Value> {
    prepare(root, kind, summary, &SYSTEM).await
}

async fn prepare(root: &Path, kind: &str, summary: &Text, sys: &System<'_>) -> Result<Value> {
    guard(root)?;
    ensure!(
        matches!(kind, "ports" | "proxy"),
        crate::language::Msg("server.gateway.network_type")
    );
    let id = uuid::Uuid::new_v4().simple().to_string();
    let scratch = tempfile::Builder::new()
        .prefix("prepare-network-")
        .tempdir_in(root)?;
    fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
    if kind == "proxy" {
        crate::gateway::snapshot(root, scratch.path())?;
    } else {
        snapshot_firewall(Path::new(sys.etc), scratch.path())?;
    }
    install_recovery(sys).await?;
    let original = summary.english();
    let mut state = json!({"kind":kind,"ticket":id,"deadline":crate::now()+TIMEOUT,"summary":original.chars().take(640).collect::<String>()});
    if original.chars().count() <= 640 && serde_json::to_vec(summary)?.len() <= 3072 {
        state["labels"] = json!({"summary":summary});
    }
    write_atomic(
        &scratch.path().join("state.json"),
        serde_json::to_vec(&state)?,
        0o600,
    )?;
    output(
        program(sys.systemd_run).args([
            "--quiet",
            "--collect",
            &format!("--on-active={TIMEOUT}s"),
            "--timer-property=AccuracySec=1s",
            "--property=Restart=on-failure",
            "--property=RestartSec=10s",
            "--unit",
            &timer(&id),
            "/usr/local/bin/arivo",
            "network-recover",
            "--ticket",
            &id,
        ]),
        15,
        8192,
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.no_rollback").because(e))?;
    fs::rename(scratch.path(), root.join(STATE))?;
    fs::File::open(root)?.sync_all()?;
    Ok(state)
}

fn clear(root: &Path, record: &Value) -> Result<()> {
    write_atomic(&root.join(LAST), serde_json::to_vec(record)?, 0o600)?;
    let dir = root.join(STATE);
    let expired = root.join(format!("network-expired-{}", uuid::Uuid::new_v4().simple()));
    fs::rename(&dir, &expired)?;
    fs::File::open(root)?.sync_all()?;
    // Only the private transaction directory created above is removed.
    if fs::remove_dir_all(expired).is_err() {
        eprintln!("Arivo: {}", Msg("server.network.copy"));
    }
    Ok(())
}

async fn finish_locked(
    root: &Path,
    state: &Value,
    confirm: bool,
    reason: &'static str,
    sys: &System<'_>,
) -> Result<Value> {
    let kind = text(state, "kind")?;
    if confirm {
        check_deadline(root)?;
        if kind == "proxy" {
            crate::gateway::confirm(root).await?;
        } else {
            crate::ports::verify_trial(Path::new(sys.etc), sys.ufw, &root.join(STATE)).await?;
            check_deadline(root)?;
        }
    } else {
        match kind {
            "proxy" => crate::gateway::restore(root, &root.join(STATE)).await?,
            "ports" if restore_firewall(Path::new(sys.etc), &root.join(STATE))? => {
                output(program(sys.ufw).arg("reload"), 45, 4096)
                    .await
                    .map_err(|e| crate::language::Msg("server.gateway.ufw_restore").because(e))?;
                let result = output(
                    program(sys.ufw)
                        .env("LC_ALL", "C")
                        .args(["status", "verbose"]),
                    10,
                    1024 * 1024,
                )
                .await?;
                ensure!(
                    result.starts_with(b"Status: active"),
                    crate::language::Msg("server.gateway.ufw_after_restore")
                );
            }
            "ports" => (),
            _ => bail!(crate::language::Msg("server.gateway.network_record")),
        }
    }
    let original = text(state, "summary")?;
    let detail =
        Text::from_server(&state["labels"]["summary"]).unwrap_or_else(|| Text::original(original));
    let message = Text {
        key: reason,
        args: json!({"summary":detail}),
    };
    let summary = message.english();
    let label = serde_json::to_vec(&message)?;
    let attach = summary.chars().count() <= 640 && label.len() <= 4096;
    let time = crate::now();
    let id = crate::util::digest(text(state, "ticket")?)[..32].to_owned();
    if !confirm {
        let dir = root.join(AUDIT);
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let row = Rollback {
            id: id.clone(),
            time,
            summary: summary.chars().take(640).collect(),
            presentation: None,
        };
        // Publish the label before the receipt so a concurrent import
        // cannot acknowledge the receipt and leave a new label behind.
        // Losing optional display data cannot prevent recovery.
        let sidecar = dir.join(format!("{id}.label"));
        if attach {
            let _ = write_atomic(&sidecar, label, 0o600);
        }
        if let Err(error) = write_atomic(&dir.join(&id), serde_json::to_vec(&row)?, 0o600) {
            let _ = fs::remove_file(sidecar);
            return Err(error);
        }
    }
    let mut event =
        json!({"ok":true,"id":id,"kind":kind,"confirmed":confirm,"time":time,"summary":summary});
    if attach {
        event["labels"] = json!({"summary":message});
    }
    clear(root, &event)?;
    if let Some(ticket) = state["ticket"].as_str() {
        // A confirmed change must not leave a timer behind after uninstall.
        let name = format!("{}.timer", timer(ticket));
        let _ = output(
            program(sys.systemctl).args(["stop", "--no-block", &name]),
            5,
            4096,
        )
        .await;
    }
    if !confirm {
        eprintln!("Arivo: {message}");
    }
    Ok(event)
}

pub async fn recover(root: &Path, ticket: Option<&str>, boot: bool) -> Result<()> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.gateway.recover_root")
    );
    recover_pending(root, ticket, boot, &SYSTEM).await
}

async fn recover_pending(
    root: &Path,
    ticket: Option<&str>,
    boot: bool,
    sys: &System<'_>,
) -> Result<()> {
    let fp = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(root.join("deployment.lock"))?;
    fp.lock()?;
    let _lock = NetworkLock(fp);
    let state = pending(root)?;
    if state.is_null() || (!boot && ticket != state["ticket"].as_str()) {
        return Ok(());
    }
    finish_locked(
        root,
        &state,
        false,
        if boot {
            "server.network.boot"
        } else {
            "server.network.expired"
        },
        sys,
    )
    .await?;
    Ok(())
}
pub async fn dispatch(root: &Path, op: &str, data: Value) -> Result<Value> {
    operation(root, op, data, &SYSTEM).await
}

async fn operation(root: &Path, op: &str, data: Value, sys: &System<'_>) -> Result<Value> {
    if op == "network-rollback-log" {
        return rollback_log(root, data);
    }
    let ports = matches!(
        op,
        "ports" | "ports-apply" | "ports-preview" | "ports-cancel" | "ports-confirm"
    );
    let write = !matches!(
        op,
        "proxy" | "proxy-ca" | "ports" | "route-check" | "traefik-routes" | "traefik-dashboard"
    );
    let _lock = if write {
        Some(NetworkLock::acquire(root, op).await?)
    } else {
        None
    };
    if matches!(
        op,
        "ports-confirm" | "ports-cancel" | "proxy-confirm" | "proxy-cancel"
    ) {
        let current = pending(root)?;
        ensure!(
            !current.is_null()
                && text(&data, "ticket")? == current["ticket"]
                && current["kind"] == if ports { "ports" } else { "proxy" },
            crate::language::Msg("server.gateway.task_changed")
        );
        let commit = op.ends_with("-confirm");
        return finish_locked(
            root,
            &current,
            commit,
            if commit {
                "server.network.confirmed"
            } else {
                "server.network.cancelled"
            },
            sys,
        )
        .await;
    }
    if write {
        guard(root)?;
        crate::ssh_config::guard(root)?;
    }
    let result = if ports {
        crate::ports::dispatch(root, op, data).await
    } else {
        Box::pin(crate::gateway::dispatch(root, op, data)).await
    };
    match result {
        Err(err) if matches!(op, "ports-apply" | "proxy-apply") => {
            let current = pending(root)?;
            if !current.is_null() {
                finish_locked(root, &current, false, "server.network.failed", sys)
                    .await
                    .map_err(|e| {
                        crate::language::Msg("server.gateway.recovery_error").because(e)
                    })?;
                bail!(crate::language::Text {
                    key: "server.detail.settings",
                    args: serde_json::json!({"err": crate::problem::detail(&err)})
                });
            }
            Err(err)
        }
        Ok(mut v) if matches!(op, "proxy" | "ports") => {
            v["outcome"] = outcome(root);
            Ok(v)
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "../tests/cases/netchange.rs"]
mod tests;
