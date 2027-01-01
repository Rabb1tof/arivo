//! Encrypted copies of one Arivo Compose deployment. All file and Docker
//! operations happen in the executor, under the same lock as deploy/rollback.
use crate::{
    broker::{output, program},
    deploy::{Deployment, Method},
    language::{Msg, Text},
    now, runtime,
    util::{digest, field, ident, text, write_atomic},
};
#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[path = "backup_data.rs"]
mod data;
#[path = "backup_listing.rs"]
pub(crate) mod listing;
#[path = "migration_executor.rs"]
pub(crate) mod migration;
#[path = "recovery.rs"]
mod recovery;
#[path = "backup_store.rs"]
mod store;

pub(crate) const RECONFIRM: crate::language::Msg = crate::language::Msg("server.backup.reconfirm");
pub(crate) fn reconfirm() -> crate::problem::Problem {
    crate::problem::BACKUP_RECONFIRM.localized(RECONFIRM)
}
pub(crate) const UPGRADE: crate::language::Msg = crate::language::Msg("server.backup.upgrade");

// Unlike the original 0.18 preview, rc.2 separates independent installations
// which have reused the same name. The wire version must be checked again
// after any reconnect, including between status and a scheduled command.
pub(crate) fn supports_retention(version: &str) -> bool {
    semver::Version::parse(version).is_ok_and(|v| {
        let mut minimum = semver::Version::new(0, 18, 0);
        minimum.pre = semver::Prerelease::new("rc.2").unwrap();
        v.cmp_precedence(&minimum).is_ge()
    })
}

// Executed in the same SQLite transaction as local removal. A replay of an
// old remote receipt must not invalidate a newly approved replacement.
pub(crate) fn detach_jobs(
    db: &rusqlite::Connection,
    node: &str,
    id: &str,
    lineage: &str,
) -> Result<()> {
    db.execute(
        "UPDATE kv SET v=json_remove(json_set(v,'$.paused',json('true'),
                '$.revision',coalesce(json_extract(v,'$.revision'),0)+1),'$.backup')
         WHERE k GLOB 'job:*' AND json_extract(v,'$.action')='backup'
           AND json_extract(v,'$.instance')=?1 AND json_extract(v,'$.targets[0]')=?2
           AND (json_extract(v,'$.backup.lineage')=?3 OR json_extract(v,'$.backup.lineage') IS NULL)
           AND (json_extract(v,'$.backup') IS NOT NULL OR coalesce(json_extract(v,'$.paused'),0)=0)",
        rusqlite::params![id,node,lineage],
    )?;
    Ok(())
}

pub(crate) fn legacy_update(plan: &Value) -> Result<()> {
    ensure!(
        plan["needs_backup"] != true
            && field(plan, "backup").is_empty()
            && !(plan["changed"] == true
                && plan["volumes_before"]
                    .as_array()
                    .is_some_and(|v| !v.is_empty())),
        UPGRADE
    );
    Ok(())
}

pub(crate) fn mark_legacy(status: &mut Value) {
    if let Some(obj) = status.as_object_mut() {
        obj.remove("destination");
        obj.remove("data_verification");
        obj.remove("backup_protocol");
        obj.remove("index_protection");
        obj.remove("protection");
    }
    for key in ["items", "instances"] {
        if let Some(rows) = status.get_mut(key).and_then(Value::as_array_mut) {
            for row in rows.iter_mut().filter(|v| v.is_object()) {
                row["recheck"] = json!(row["checked"].as_i64().is_some_and(|ts| ts > 0));
                row["checked"] = json!(0);
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approval {
    pub destination: String,
    pub release: String,
    pub running: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lineage: String,
}

impl Approval {
    pub(crate) fn scoped(&self) -> bool {
        valid_lineage(&self.lineage)
    }
    pub(crate) fn from_status(status: &Value, runtime: &Value) -> Result<Self> {
        ensure!(
            status["data_verification"] == true && status["backup_protocol"] == 2,
            UPGRADE
        );
        ensure!(
            status["installed"] == true && status["index_error"] != true,
            crate::language::Msg("server.backup.check")
        );
        let destination = field(status, "destination");
        ensure!(
            valid_hash(destination),
            crate::language::Msg("server.backup.connect")
        );
        ensure!(
            runtime["unknown"] != true,
            crate::language::Msg("server.backup.instance_state")
        );
        let release = text(runtime, "release")?;
        let lineage = field(runtime, "lineage");
        ensure!(
            valid_lineage(release) && valid_lineage(lineage),
            reconfirm()
        );
        Ok(Self {
            destination: destination.into(),
            release: release.into(),
            running: runtime["running"].as_bool().ok_or_else(reconfirm)?,
            lineage: lineage.into(),
        })
    }

    fn check(request: &Value, destination: &str, item: &Deployment) -> Result<()> {
        ensure!(
            valid_hash(destination)
                && request["destination"] == destination
                && request["release"] == item.runtime.release
                && valid_lineage(item.runtime.lineage())
                && (request.get("lineage").is_none() && request.get("start_before").is_none()
                    || request["lineage"] == item.runtime.lineage())
                && request["running"] == item.runtime.running,
            reconfirm()
        );
        Ok(())
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Verification {
    archive: i64,
    services: i64,
    data: i64,
    // Recorded only after the archived configuration and images were checked.
    // This digest covers private inputs and must stay out of public replies.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    basis: String,
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    id: String,
    release: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    lineage: String,
    fingerprint: String,
    created: i64,
    volumes: Vec<String>,
    exports: Vec<String>,
    bytes: u64,
    #[serde(default)]
    snapshot: String,
    #[serde(default)]
    // Last successful check, independent of the latest attempt. It protects
    // the archive even when the new attempt fails and invalidates its proof.
    checked: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verification: Option<Verification>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retention_pending: bool,
    // Local index only. An absent marker is an older index which might
    // already have been reconstructed without its verification history.
    #[serde(default, skip_serializing)]
    history_known: Option<bool>,
    #[serde(default, skip_serializing)]
    index_proof: Option<String>,
    // A receipt, never part of a persisted index or transfer.
    #[serde(skip)]
    index_pending: bool,
}
impl Snapshot {
    fn history_uncertain(&self) -> bool {
        !self.lineage.is_empty() && self.history_known == Some(false)
    }

    fn same_archive(&self, other: &Self) -> bool {
        self.id == other.id
            && self.release == other.release
            && self.lineage == other.lineage
            && self.fingerprint == other.fingerprint
            && self.created == other.created
            && self.volumes == other.volumes
            && self.exports == other.exports
            && self.bytes == other.bytes
    }

    fn checked_before(&self) -> bool {
        self.created > 0 && self.checked >= self.created
    }

    fn verified(&self) -> bool {
        self.checked_before()
            && self.verification.as_ref().is_some_and(|v| {
                v.data == self.checked
                    && v.data >= v.services
                    && v.services >= v.archive
                    && v.archive >= self.created
            })
    }

    fn validate(&self) -> Result<()> {
        valid_id(&self.id)?;
        ensure!(
            valid_hash(&self.fingerprint)
                && (self.lineage.is_empty() || valid_lineage(&self.lineage))
                && self
                    .verification
                    .as_ref()
                    .is_none_or(|v| v.basis.is_empty() || valid_hash(&v.basis))
                && self.release.len() == 32
                && self.release.bytes().all(|c| c.is_ascii_hexdigit())
                && self.created > 0
                && self.volumes.len() <= 128
                && self.exports.len() <= 500,
            crate::language::Msg("server.backup.invalid")
        );
        for name in &self.volumes {
            ident(name)?;
        }
        for name in &self.exports {
            data::validate_export(name)?;
        }
        Ok(())
    }
    fn public(&self) -> Value {
        let progress = self
            .verification
            .as_ref()
            .map(|v| json!({"archive":v.archive,"services":v.services,"data":v.data}));
        let mut item = json!({"id":self.id,"release":self.release,"lineage":self.lineage,"created":self.created,
            "checked":if self.verified(){self.checked}else{0},"retention_pending":self.retention_pending,
            "verification":progress,"recheck":self.checked_before()&&!self.verified(),
            "volumes":self.volumes,"exports":self.exports,"bytes":self.bytes,"snapshot":self.snapshot});
        if self.index_pending {
            item["index_pending"] = json!(true);
        }
        // Older controllers deserialize legacy pages with deny_unknown_fields.
        // Leave the wire shape alone until after filtering on the controller.
        if let Some(message) = warning(&item) {
            item["warning"] = json!(message.english());
        }
        item
    }
}
fn warning(row: &Value) -> Option<Msg> {
    if row["index_pending"] == true {
        Some(Msg("server.backup_event.index"))
    } else if row["retention_pending"] == true {
        Some(Msg("server.backup_event.retention"))
    } else {
        None
    }
}

pub(crate) fn present(action: &str, data: &mut Value) {
    fn show(row: &mut Value) {
        let Some(message) = warning(row).map(Msg::presentation).or_else(|| {
            row["warning"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(Text::original)
        }) else {
            return;
        };
        row["warning"] = json!(message.to_string());
        if row["labels"].is_null() || row["labels"].is_object() {
            row["labels"]["warning"] = json!(message);
        }
    }
    match action {
        "backup-create" => show(data),
        "backup-verify" | "backup-trim" => {
            if let Some(row) = data.get_mut("item") {
                show(row);
            }
        }
        "backup-status" | "backup-refresh" | "backup-save" => {
            if let Some(rows) = data.get_mut("items").and_then(Value::as_array_mut) {
                rows.iter_mut().for_each(show);
            }
        }
        _ => {}
    }
}

fn valid_lineage(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|v| v.is_ascii_hexdigit())
}

// Each independent history gets its own limit. Protect both the newest
// successful snapshot ever and the latest one whose proof still holds.
#[derive(Default)]
struct Retention {
    count: usize,
    previous: bool,
    verified: bool,
}
impl Retention {
    fn protected(&mut self, row: &Snapshot, keep: usize) -> bool {
        self.count += 1;
        let protect = row.history_uncertain()
            || (!self.previous && row.checked_before())
            || (!self.verified && row.verified());
        self.previous |= row.checked_before();
        self.verified |= row.verified();
        self.count > keep && protect
    }
}
fn valid_id(id: &str) -> Result<()> {
    ensure!(
        id.split_once(':')
            .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
        crate::language::Msg("server.backup.project")
    );
    Ok(())
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn confirms_archive(value: &Value, id: &str) -> bool {
    !id.is_empty() && value["id"] == id && valid_hash(field(value, "snapshot"))
}

pub(crate) fn confirms_restore(
    response: &Value,
    id: &str,
    snapshot: &str,
    created: Option<i64>,
) -> bool {
    let item = &response["item"];
    valid_hash(snapshot)
        && item["id"] == id
        && item["snapshot"] == snapshot
        && item["checked"].as_i64().is_some_and(|at| {
            at > 0
                && created.is_none_or(|start| at >= start)
                && item["created"].as_i64().is_none_or(|start| at >= start)
        })
        && response["result"]["data_verified"] == true
}

fn regular(dir: &Path, file: &str, limit: u64) -> Result<Vec<u8>> {
    let path = dir.join(file);
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_file(),
        crate::language::Msg("server.backup.unsafe")
    );
    runtime::read_limited(&path, limit)
}

fn stage(root: &Path) -> Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    Ok(tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .prefix("staging-")
        .tempdir_in(store::work(root)?)?)
}

// Unlike normal status, an uninstall preview must not create recovery/.
pub(crate) fn trials_on_disk(root: &Path) -> Result<Vec<Value>> {
    let path = root.join("recovery");
    if !path.is_symlink() && !path.try_exists()? {
        return Ok(Vec::new());
    }
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_dir(),
        crate::language::Msg("server.backup.trial_path")
    );
    recovery::trials(&path)
}

// Container addresses and observation timestamps can change on an ordinary
// restart. Keep the port, routes, release, private settings and frozen image
// IDs in the proof. The full deployment fingerprint still authenticates the
// exact payload used by recovery and migration.
fn data_state(
    item: &Deployment,
    source: &[u8],
    images: &BTreeMap<String, String>,
) -> Result<String> {
    let mut stable = data::archive_copy(item, source, images)?.into_owned();
    let runtime = &mut stable.runtime;
    runtime.changed = 0;
    for endpoint in runtime
        .endpoint
        .iter_mut()
        .chain(runtime.path_targets.values_mut())
        .chain(runtime.tcp_targets.values_mut())
    {
        if let Ok(socket) = endpoint.parse::<std::net::SocketAddr>() {
            let private = match socket.ip() {
                std::net::IpAddr::V4(ip) => ip.is_private(),
                std::net::IpAddr::V6(ip) => ip.is_unique_local(),
            };
            if private {
                *endpoint = format!("private:{}", socket.port());
            }
        }
    }
    Ok(digest(serde_json::to_vec(&(
        "backup-data-v1",
        stable,
        digest(source),
        images,
    ))?))
}

fn recovery_basis(root: &Path, item: &Deployment) -> Result<String> {
    let (source, _, images) = data::frozen(root, item)?;
    data_state(item, &source, &images)
}

// Only the maintenance step which follows its own verified backup compares
// this digest. A normal preview never needs repository access for it, and
// a missing frozen manifest must not weaken or disable ordinary approvals.
pub(crate) fn care_update_basis(
    root: &Path,
    item: &Deployment,
    candidate: impl Serialize,
) -> Result<Option<String>> {
    let Ok(data) = recovery_basis(root, item) else {
        return Ok(None);
    };
    Ok(Some(digest(serde_json::to_vec(&(
        "care-with-backup-v1",
        data,
        candidate,
    ))?)))
}

pub(crate) async fn require_verified(
    root: &Path,
    item: &Deployment,
    refresh: bool,
) -> Result<String> {
    ensure!(
        !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
        crate::language::Msg("server.backup.unfinished")
    );
    let repo = store::Repository::open(root)?;
    if refresh {
        // A deployment check is not a storage administrator's index repair.
        repo.prepare_archive().await?;
    }
    let hash = item.fingerprint()?;
    let basis = recovery_basis(root, item).ok();
    let id = item.config.id();
    let clock = now();
    let mut verified = None;
    repo.scan(|row| {
        if verified.is_none()
            && row.id == id
            && (row.lineage.is_empty() || row.lineage == item.runtime.lineage())
            && row.verified()
            && row.verification.as_ref().is_some_and(|proof| {
                if proof.basis.is_empty() {
                    row.fingerprint == hash
                } else {
                    basis.as_ref() == Some(&proof.basis)
                }
            })
            && (clock - 86400..=clock).contains(&row.created)
            && row.checked <= clock
        {
            verified = Some(row.snapshot);
        }
        Ok(())
    })?;
    verified.ok_or_else(|| crate::language::Msg("server.backup.recent").into())
}

pub(super) async fn execute(root: &Path, op: &str, input: &Value) -> Result<Value> {
    if op == "backup-status" {
        return store::status(root, input);
    }
    // An index refresh can follow verification while another broker is
    // publishing a short inventory update. Wait only for lock admission.
    // Never replay repository access, cleanup or a stop/start operation.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let _lock = loop {
        match runtime::lock(root) {
            Ok(held) => break held,
            Err(error)
                if matches!(op, "backup-refresh" | "backup-restore-mode")
                    && matches!(error.downcast_ref(), Some(crate::problem::Busy::Project))
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(error),
        }
    };
    if op == "backup-save" {
        return store::configure(root, input).await;
    }
    if op == "backup-discard" {
        ensure!(
            input["confirm"] == true,
            crate::language::Msg("server.backup.remove_trial")
        );
        return recovery::discard(&store::work(root)?, text(input, "id")?, text(input, "key")?)
            .await;
    }
    if op == "backup-refresh" {
        ensure!(
            input.get("retry_cleanup").is_none(),
            crate::language::Msg("server.backup.owner")
        );
        store::Repository::open(root)?.sync().await?;
        return store::status(root, &json!({}));
    }
    let id = text(input, "id")?;
    valid_id(id)?;
    if op == "backup-restore-mode" {
        // Private executor read under the backup permission. Only a pinned
        // row already visible in the selected destination may be inspected.
        let repo = store::Repository::open(root)?;
        ensure!(
            input["destination"] == repo.settings.destination,
            reconfirm()
        );
        let row = repo.select(id, text(input, "snapshot")?)?;
        return Ok(json!(repo.keep_allowed(&row).await?));
    }
    ensure!(
        input["confirm"] == true,
        crate::language::Msg("server.backup.confirm")
    );
    match op {
        "backup-create" => {
            let item = runtime::active(root, id)?;
            let settings = store::Settings::load(root)?;
            Approval::check(input, &settings.destination, &item)?;
            let deadline = input.get("start_before");
            data::check_window(deadline)?;
            let repo = store::Repository::new(root, settings)?;
            // Even a well-formed local array can be missing the last verified
            // row. Discover gaps before withdrawing routes or stopping writers.
            repo.prepare_archive().await?;
            let stage = stage(root)?;
            data::check_window(deadline)?;
            let mut info =
                data::capture(root, &item, stage.path(), data::Purpose::Backup(deadline)).await?;
            info.lineage = item.runtime.lineage().to_owned();
            let saved = repo.archive(stage.path(), info).await?;
            Ok(saved.public())
        }
        "backup-trim" => {
            let repo = store::Repository::open(root)?;
            ensure!(
                input["destination"] == repo.settings.destination,
                reconfirm()
            );
            let mut row = repo.select(id, text(input, "snapshot")?)?;
            ensure!(
                !row.lineage.is_empty()
                    && row.lineage == runtime::active(root, id)?.runtime.lineage(),
                crate::language::Msg("server.backup.old")
            );
            repo.retry_retention(&mut row).await?;
            Ok(json!({"item":row.public(),"trimmed":true}))
        }
        "backup-verify" | "backup-verify-kept" => {
            let repo = store::Repository::open(root)?;
            ensure!(
                input
                    .get("destination")
                    .is_none_or(|d| *d == repo.settings.destination),
                reconfirm()
            );
            let snapshot = text(input, "snapshot")?;
            let keep = input["keep"] == true;
            recovery::admit(&store::work(root)?, keep)?;
            let mut row = if keep {
                // Refuse the mode without rewriting even a legacy index.
                let row = repo
                    .select(id, snapshot)
                    .map_err(|e| crate::language::Msg("server.backup.trial_retry").because(e))?;
                ensure!(
                    repo.keep_allowed(&row).await?,
                    crate::language::Msg("server.backup.trial_template")
                );
                row
            } else {
                repo.for_verify(id, snapshot, input.get("destination").is_some())
                    .await?
            };
            let stage = stage(root)?;
            let (_, _, free, _) = crate::metrics::space(stage.path())?;
            ensure!(
                free > row
                    .bytes
                    .saturating_mul(2)
                    .saturating_add(100 * 1024 * 1024),
                crate::language::Msg("server.backup.restore_space")
            );
            // A new attempt supersedes an old declaration of success. Keep
            // the old checked timestamp only as a retention safeguard.
            row.verification = None;
            repo.record(&row)?;
            repo.unpack(&row, stage.path()).await?;
            let mut proof = Verification {
                archive: now(),
                ..Default::default()
            };
            let result = recovery::verify_saved(root, stage.path(), &row, keep, &mut proof).await;
            row.verification = Some(proof);
            if result.is_err() {
                repo.record(&row)?;
            }
            let result = result?;
            let maintain = !row.lineage.is_empty()
                && runtime::active(root, id)
                    .is_ok_and(|item| item.runtime.lineage() == row.lineage);
            repo.verified(&mut row, maintain).await?;
            Ok(json!({"item":row.public(),"result":result}))
        }
        _ => bail!(crate::language::Msg("server.backup.action")),
    }
}

fn backup_event(action: &str, id: &str, result: &Result<Value>) -> (&'static str, Text) {
    let label = match action {
        "backup-create" => Msg("server.backup_event.create"),
        "backup-verify" => Msg("server.backup_event.verify"),
        "backup-discard" => Msg("server.backup_event.discard"),
        "backup-trim" => Msg("server.backup_event.trim"),
        "backup-save" => Msg("server.backup_event.save"),
        _ => Msg("server.backup_event.read"),
    };
    let (state, description) = match result {
        Ok(value) => (
            "done",
            warning(value)
                .or_else(|| warning(&value["item"]))
                .unwrap_or(Msg("server.backup_event.done")),
        ),
        Err(e) if e.is::<crate::broker::MissingMutationReply>() => {
            ("unknown", Msg("server.backup_event.unknown"))
        }
        Err(_) => ("failed", Msg("server.backup_event.failed")),
    };
    let mut args = json!({"action":label.presentation(),"result":description.presentation()});
    let key = if id.is_empty() {
        "server.backup_event.storage"
    } else {
        args["id"] = json!(id);
        "server.backup_event.instance"
    };
    (state, Text { key, args })
}

pub(super) async fn call(node: &crate::node::Node, action: &str, data: Value) -> Result<Value> {
    if action == "backup-status" && !node.broker.enabled() {
        let mut status = json!({"executor":false,"installed":false,"items":[],"trials":[]});
        listing::Query::parse(&data)?.page(&mut status, &[], 0)?;
        return Ok(status);
    }
    let id = field(&data, "id");
    let id = if valid_id(id).is_ok() {
        id.to_owned()
    } else {
        String::new()
    };
    // Serialize writes with the manifest import triggered by a live
    // backup. Status stays readable while the executor holds this permit.
    let _slot = if action == "backup-status" {
        None
    } else {
        let slot = node.write_slot().await;
        if slot.is_err() && action == "backup-create" && data.get("start_before").is_some() {
            // The scheduler can retry this explicit pre-dispatch refusal
            // inside its original window, rechecking consent first.
            bail!(crate::problem::Busy::Node);
        }
        Some(slot?)
    };
    let restarting = action == "backup-create" && data["running"] == true && node.broker.enabled();
    let expected_snapshot = field(&data, "snapshot").to_owned();
    let restore_mode = action == "backup-status"
        && data.get("_backup_scope").is_none()
        && !id.is_empty()
        && valid_hash(&expected_snapshot);
    // Older executors must reject a retained trial before invalidating an
    // existing verification receipt. Temporary checks keep their old wire form.
    let executor_action = if action == "backup-verify" && data["keep"] == true {
        "backup-verify-kept"
    } else {
        action
    };
    let mut result = node
        .broker
        .run(crate::broker::Task::Backup {
            action: executor_action.into(),
            data,
            protect_index: !matches!(action, "backup-status" | "backup-discard"),
        })
        .await;
    if action == "backup-status"
        && let Ok(status) = &mut result
    {
        if status["index_protection"] != true {
            mark_legacy(status);
        } else if restore_mode
            && valid_hash(field(status, "destination"))
            && let Some(index) = status["items"].as_array().and_then(|items| {
                items
                    .iter()
                    .position(|row| row["id"] == id && row["snapshot"] == expected_snapshot)
            })
        {
            let query = crate::broker::Task::Backup {
                action: "backup-restore-mode".into(),
                data: json!({"id":id,"snapshot":expected_snapshot,"destination":status["destination"]}),
                protect_index: true,
            };
            if let Ok(Value::Bool(allowed)) = node.broker.run(query).await {
                status["items"][index]["keep_allowed"] = json!(allowed);
            }
        }
    }
    // Validate the executor receipt before recording success or caching
    // the operation. An incomplete reply never authorizes another capture.
    if result.as_ref().is_ok_and(|value| match action {
        "backup-create" => !confirms_archive(value, &id),
        "backup-verify" => !confirms_restore(value, &id, &expected_snapshot, None),
        _ => false,
    }) {
        result = Err(crate::broker::MissingMutationReply.into());
    }
    if restarting {
        // Even a failed dump or lost reply can leave new Docker addresses
        // or a pending publication. Invalidate before releasing the slot.
        node.sync_instances
            .store(true, std::sync::atomic::Ordering::Release);
    }
    if action != "backup-status" {
        let (state, message) = backup_event(action, &id, &result);
        // Failure to append a secondary event must never change the executor
        // receipt or turn a completed backup into an invitation to repeat it.
        if node
            .db
            .record_text("backup", Some((&id, "backup", state)), message)
            .await
            .is_err()
        {
            eprintln!(
                "{}",
                Text {
                    key: "server.backup_event.audit_failed",
                    args: json!({"action":action,"state":state})
                }
            );
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn backup_warnings_and_history_keep_the_receipt_and_outcome() {
        let id = "samples:prod";
        let snapshot = "b".repeat(64);
        for (index_pending, retention_pending, expected) in [
            (true, true, "server.backup_event.index"),
            (false, true, "server.backup_event.retention"),
            (false, false, "server.backup_event.done"),
        ] {
            let item = Snapshot {
                id: id.into(),
                snapshot: snapshot.clone(),
                index_pending,
                retention_pending,
                ..Default::default()
            }
            .public();
            assert!(item.get("labels").is_none());
            let (state, event) = backup_event("backup-create", id, &Ok(item.clone()));
            assert_eq!(state, "done");
            assert_eq!(event.args["result"]["key"], expected);
            let event = Text::from_server(&json!(event)).unwrap();
            let german = crate::language::resolve("panel", "de");
            assert!(event.render(german).contains(id));
            assert_ne!(event.english(), event.render(german));
            let mut response = json!({"items":[item.clone()]});
            german
                .scope(async { present("backup-status", &mut response) })
                .await;
            let row = &response["items"][0];
            assert_eq!(row["snapshot"], snapshot);
            assert_eq!(row["retention_pending"], retention_pending);
            assert_eq!(row["index_pending"], item["index_pending"]);
            if index_pending || retention_pending {
                assert_eq!(row["labels"]["warning"]["key"], expected);
                assert_ne!(row["warning"], item["warning"]);
                assert_eq!(row["warning"], Msg(expected).presentation().render(german));
            } else {
                assert!(row.get("warning").is_none());
            }
        }
        let mut flags_only = json!({"index_pending":true,"labels":{"other":"untouched"}});
        present("backup-create", &mut flags_only);
        assert_eq!(flags_only["labels"]["other"], "untouched");
        assert_eq!(
            flags_only["labels"]["warning"]["key"],
            "server.backup_event.index"
        );
        let mut empty = json!({"ok":true});
        present("backup-refresh", &mut empty);
        assert_eq!(empty, json!({"ok":true}));
        let mut legacy = json!({"item":{"warning":"operator details"}});
        present("backup-verify", &mut legacy);
        assert_eq!(
            legacy["item"]["labels"]["warning"]["key"],
            "server.detail.original"
        );
        assert_eq!(
            legacy["item"]["labels"]["warning"]["args"]["text"],
            "operator details"
        );
        for (error, state) in [
            (
                anyhow::Error::from(crate::broker::MissingMutationReply),
                "unknown",
            ),
            (anyhow::anyhow!("sensitive system output"), "failed"),
        ] {
            let (actual, message) = backup_event("backup-save", "", &Err(error));
            assert_eq!(actual, state);
            assert_eq!(message.key, "server.backup_event.storage");
            assert_eq!(
                message.args["result"]["key"],
                format!("server.backup_event.{state}")
            );
            assert!(!message.english().contains("sensitive"));
        }
    }

    fn item() -> Result<Deployment> {
        Ok(Deployment {
            config: serde_json::from_value(
                json!({"project":"samples","instance":"prod","service":"web","method":"compose","source":"compose.yaml"}),
            )?,
            runtime: crate::deploy::Runtime {
                release: "1".repeat(32),
                running: true,
                ..Default::default()
            },
        })
    }

    #[test]
    fn backup_compatibility_distinguishes_the_first_preview_and_unknown_agents() {
        for version in [
            "",
            "unknown",
            "0.17.1",
            "0.18.0-beta.3",
            "0.18.0-rc.1",
            "0.18.0-rc.1+local",
        ] {
            assert!(!supports_retention(version), "{version}");
        }
        for version in [
            "0.18.0-rc.2",
            "0.18.0-rc.12",
            "0.18.0",
            "0.19.0-alpha.1",
            "1.0.0",
        ] {
            assert!(supports_retention(version), "{version}");
        }
        assert!(crate::permission::lookup("node", "backup-trim").is_none());
    }

    #[test]
    fn backup_approval_binds_destination_release_and_downtime_together() -> Result<()> {
        let deployment = item()?;
        let endpoint = "d".repeat(64);
        let status = json!({"installed":true,"data_verification":true,"backup_protocol":2,"destination":endpoint});
        let runtime = deployment.exposed()["runtime"].clone();
        let approved = Approval::from_status(&status, &runtime)?;
        let request = serde_json::to_value(&approved)?;
        Approval::check(&request, &endpoint, &deployment)?;
        for invalid in [Value::Null, json!("e".repeat(32)), json!("bad")] {
            let mut other = request.clone();
            other["lineage"] = invalid;
            assert!(Approval::check(&other, &endpoint, &deployment).is_err());
        }
        let mut direct = request.clone();
        direct.as_object_mut().unwrap().remove("lineage");
        Approval::check(&direct, &endpoint, &deployment)?;
        direct["start_before"] = json!(now() + 100);
        assert!(Approval::check(&direct, &endpoint, &deployment).is_err());
        let legacy = json!({"id":deployment.config.id(),"release":deployment.runtime.release,
            "confirm":true,"request_id":uuid::Uuid::new_v4()});
        assert_eq!(
            Approval::check(&legacy, &endpoint, &deployment)
                .unwrap_err()
                .to_string(),
            RECONFIRM.to_string()
        );
        assert_eq!(
            Approval::from_status(&json!({"installed":true,"backup_window":true}), &runtime)
                .err()
                .unwrap()
                .to_string(),
            UPGRADE.to_string()
        );
        for drift in 1..8 {
            let mut next = deployment.clone();
            if drift & 1 != 0 {
                next.runtime.release = "2".repeat(32);
            }
            if drift & 2 != 0 {
                next.runtime.running = false;
            }
            let destination = if drift & 4 != 0 {
                "e".repeat(64)
            } else {
                endpoint.clone()
            };
            let refused = Approval::check(&request, &destination, &next).unwrap_err();
            assert_eq!(refused.to_string(), RECONFIRM.to_string());
            assert_eq!(crate::problem::code(&refused), "backup_reconfirm");
        }
        let mut incomplete = request;
        incomplete.as_object_mut().unwrap().remove("running");
        assert!(Approval::check(&incomplete, &endpoint, &deployment).is_err());
        let mut unknown = runtime;
        unknown["unknown"] = json!(true);
        assert!(Approval::from_status(&status, &unknown).is_err());
        assert!(Approval::from_status(&json!({"installed":true}), &unknown).is_err());
        Ok(())
    }

    #[test]
    fn legacy_checks_are_not_data_proof_and_only_backup_dependent_updates_are_blocked() -> Result<()>
    {
        let mut row = Snapshot {
            id: "samples:prod".into(),
            created: 100,
            checked: 200,
            ..Default::default()
        };
        assert!(row.checked_before() && !row.verified());
        assert!(row.public()["recheck"] == true && row.public()["checked"] == 0);
        row.verification = Some(Verification {
            archive: 180,
            services: 190,
            data: 0,
            ..Default::default()
        });
        assert!(!row.verified());
        row.verification.as_mut().unwrap().data = 200;
        assert!(row.verified());
        let mut old = json!({"items":[row.public()],"instances":[{"id":"samples:prod","checked":200}],
            "destination":"d".repeat(64),"data_verification":true});
        mark_legacy(&mut old);
        assert!(old.get("destination").is_none() && old.get("data_verification").is_none());
        for key in ["items", "instances"] {
            assert_eq!(old[key][0]["checked"], 0);
            assert_eq!(old[key][0]["recheck"], true);
        }
        for plan in [
            json!({"backup":"some-sha"}),
            json!({"needs_backup":true}),
            json!({"changed":true,"volumes_before":["db"]}),
        ] {
            assert!(legacy_update(&plan).is_err());
        }
        legacy_update(&json!({"changed":true,"volumes_before":[],"backup":""}))?;
        legacy_update(&json!({"changed":false,"volumes_before":["db"]}))?;
        Ok(())
    }
}
