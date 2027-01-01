//! A detached instance is no longer a deployment. Finish it only after a
//! separate local-owner decision and a fresh check of the remaining objects.
//! Never store a command, environment, key or arbitrary removal path here.
use super::*;
use crate::{
    runtime,
    util::{digest, text},
};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Resources,
    Files,
    Metadata,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    generation: uuid::Uuid,
    phase: Phase,
    delete_data: bool,
    has_data: bool,
    release: String,
    releases: BTreeSet<String>,
    created_uid: Option<u32>,
    containers: BTreeSet<String>,
    networks: BTreeMap<String, String>,
    tags: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
}

fn stamp(path: &Path) -> Result<String> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_dir() || m.is_file(),
        crate::language::Msg("server.deploy.foreign_object")
    );
    let file = m.is_file().then(|| (m.len(), m.ctime(), m.ctime_nsec()));
    Ok(digest(serde_json::to_vec(&(
        m.dev(),
        m.ino(),
        m.uid(),
        m.mode(),
        file,
    ))?))
}

// Store identities for comparison only. All paths used below come from the
// validated instance ID and the current directory walk, never from a receipt.
fn identities(
    dir: &Path,
    work: &Path,
    native: &Path,
    unit: &Path,
    log: &Path,
) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for (name, path) in [("unit", unit), ("log", log), ("state", native)] {
        if path.is_symlink() || path.try_exists()? {
            result.insert(name.into(), stamp(path)?);
        }
    }
    for (name, base) in [("control", dir), ("work", work)] {
        if !base.is_symlink() && !base.try_exists()? {
            continue;
        }
        result.insert(name.into(), stamp(base)?);
        for entry in fs::read_dir(base)? {
            let entry = entry?;
            let rel = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.deploy.files")))?;
            if name == "control"
                && matches!(rel.as_str(), "active.json" | "removed" | "retained.json")
            {
                continue;
            }
            result.insert(format!("{name}/{rel}"), stamp(&entry.path())?);
            if name == "control" && entry.file_type()?.is_dir() {
                ensure!(
                    release_name(&rel),
                    crate::language::Msg("server.deploy.release_directory")
                );
                for file in fs::read_dir(entry.path())? {
                    let file = file?;
                    ensure!(
                        file.file_type()?.is_file(),
                        crate::language::Msg("server.deploy.foreign_release")
                    );
                    let leaf = file.file_name().into_string().map_err(|_| {
                        anyhow::anyhow!(crate::language::Msg("server.deploy.files"))
                    })?;
                    result.insert(format!("{name}/{rel}/{leaf}"), stamp(&file.path())?);
                }
            }
        }
    }
    Ok(result)
}

fn subset(actual: &BTreeMap<String, String>, allowed: &BTreeMap<String, String>) -> bool {
    actual
        .iter()
        .all(|(name, token)| allowed.get(name) == Some(token))
}

impl Receipt {
    pub(super) fn capture(
        plan: &Removal,
        item: &Deployment,
        files: BTreeMap<String, String>,
    ) -> Self {
        Self {
            generation: uuid::Uuid::new_v4(),
            phase: Phase::Resources,
            release: item.runtime.release.clone(),
            releases: plan.app.releases.clone(),
            created_uid: plan.app.created_uid,
            delete_data: plan.purge,
            has_data: false,
            containers: plan.objects.containers.iter().cloned().collect(),
            networks: plan.objects.networks.clone(),
            tags: plan.objects.tags.clone(),
            files,
        }
    }

    fn verify(&self, fresh: &Self) -> Result<()> {
        ensure!(
            fresh.release == self.release
                && fresh.releases == self.releases
                && fresh.created_uid == self.created_uid
                && fresh.containers.is_subset(&self.containers)
                && subset(&fresh.networks, &self.networks)
                && subset(&fresh.tags, &self.tags)
                && subset(&fresh.files, &self.files),
            crate::language::Msg("server.deploy.resources_changed")
        );
        Ok(())
    }
}

fn locations(_root: &Path, key: &str) -> (PathBuf, PathBuf, PathBuf) {
    #[cfg(test)]
    return (
        _root.join("work").join(key),
        _root.join("data").join(key),
        _root.join("system").join(format!("{key}.service")),
    );
    #[cfg(not(test))]
    (
        Path::new(APPS).join(key),
        native_path(key),
        Path::new(SYSTEM).join(format!("{key}.service")),
    )
}

impl Removal {
    pub(super) fn recovery_files(&self, root: &Path) -> Result<BTreeMap<String, String>> {
        let (work, native, unit) = locations(root, &self.key);
        identities(
            &self.dir,
            &work,
            &native,
            &unit,
            &root.join(format!("{}.build.log", self.key)),
        )
    }

    pub(super) fn checkpoint(&mut self, phase: Phase, has_data: bool) -> Result<()> {
        let Some(receipt) = self.retained.removal.as_mut() else {
            return Ok(());
        };
        receipt.phase = phase;
        receipt.generation = uuid::Uuid::new_v4();
        receipt.has_data = has_data;
        let bytes = serde_json::to_vec(&self.retained)?;
        ensure!(
            bytes.len() <= 1024 * 1024,
            crate::language::Msg("server.deploy.object_count")
        );
        write_atomic(&self.dir.join("retained.json"), bytes, 0o600)
    }
}

fn read_pending(dir: &Path, key: &str) -> Result<Option<Retained>> {
    let path = dir.join("retained.json");
    if !regular(&path)? || regular(&dir.join("active.json"))? {
        return Ok(None);
    }
    ensure!(
        crate::routes::trusted_file(&path)?,
        crate::language::Msg("server.deploy.removal_file")
    );
    let kept = Retained::read(&path, key)?;
    if !kept.pending {
        return Ok(None);
    }
    ensure!(
        kept.id.split_once(':').is_some_and(
            |(project, instance)| crate::deploy::slug(project) && crate::deploy::slug(instance)
        ) && crate::routes::trusted_file(&dir.join("removed"))?
            && read_limited(&dir.join("removed"), 128)? == kept.id.as_bytes(),
        crate::language::Msg("server.deploy.detachment")
    );
    if let Some(r) = &kept.removal {
        ensure!(
            r.releases.contains(&r.release)
                && r.releases.iter().all(|id| release_name(id))
                && r.created_uid != Some(0),
            crate::language::Msg("server.deploy.removal_record")
        );
    }
    Ok(Some(kept))
}

fn legacy_release(dir: &Path) -> Result<String> {
    // Older receipts do not bind the operation to one release. Only an
    // unambiguous original manifest permits an explicit keep-data recovery.
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let rel = entry.file_name().to_string_lossy().to_string();
        if release_name(&rel)
            && entry.file_type()?.is_dir()
            && regular(&entry.path().join("manifest.json"))?
        {
            names.push(rel);
        }
    }
    ensure!(
        names.len() == 1,
        crate::language::Msg("server.deploy.legacy")
    );
    Ok(names.remove(0))
}

fn proposal(kept: &Retained, dir: &Path) -> Result<Value> {
    let receipt = kept.removal.as_ref();
    let legacy = receipt.is_none();
    let available = !legacy || legacy_release(dir).is_ok();
    let stage = match receipt.map(|r| r.phase) {
        Some(Phase::Resources) => crate::language::Msg("server.removal.stage_resources"),
        Some(Phase::Files) => crate::language::Msg("server.removal.stage_files"),
        Some(Phase::Metadata) => crate::language::Msg("server.removal.stage_metadata"),
        None => crate::language::Msg("server.removal.stage_legacy"),
    };
    Ok(
        json!({"id":kept.id,"method":kept.method,"template":kept.template,
        "stage":stage,"stage_key":stage.0,"delete_data":receipt.is_some_and(|r|r.delete_data),
        "legacy":legacy,"available":available,"expected": digest(serde_json::to_vec(kept)?)}),
    )
}

pub(crate) fn list(root: &Path) -> Result<Value> {
    let _guard = runtime::lock_raw(root)?;
    let base = root.join("instances");
    let mut items = Vec::new();
    if base.try_exists()? {
        ensure!(
            !base.is_symlink(),
            crate::language::Msg("server.deploy.instances_path")
        );
        for entry in fs::read_dir(&base)? {
            let entry = entry?;
            let key = entry.file_name().to_string_lossy().to_string();
            if generated_name(&key)
                && entry.file_type()?.is_dir()
                && let Some(kept) = read_pending(&entry.path(), &key)?
            {
                items.push(proposal(&kept, &entry.path())?);
            }
        }
    }
    items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    Ok(json!({"items":items}))
}

fn confirm(root: &Path, id: &str, expected: &str, delete_data: bool) -> Result<Retained> {
    let dir = runtime::state_dir(root, id);
    let kept = read_pending(&dir, &workload_id(id))?
        .ok_or(crate::language::Msg("server.deploy.removed_already"))?;
    let plan = proposal(&kept, &dir)?;
    ensure!(
        kept.id == id
            && plan["expected"] == expected
            && plan["delete_data"] == delete_data
            && plan["available"] == true,
        crate::language::Msg("server.deploy.removal_stale")
    );
    Ok(kept)
}

async fn finish_metadata(
    root: &Path,
    kept: Retained,
    record: &Receipt,
    check: impl AsyncFn(&mut Objects, &[PathBuf], bool) -> Result<()>,
) -> Result<()> {
    let key = workload_id(&kept.id);
    let dir = runtime::state_dir(root, &kept.id);
    let (work, native, _) = locations(root, &key);
    let app = App {
        label: kept.id.clone(),
        native: kept.method == Method::Systemd,
        releases: record.releases.clone(),
        created_uid: record.created_uid,
        ..Default::default()
    };
    let mut plan = Removal {
        key: key.clone(),
        dir,
        app,
        objects: Objects::default(),
        unit: None,
        purge: record.delete_data,
        retained: kept,
    };
    let files = plan.recovery_files(root)?;
    ensure!(
        subset(&files, &record.files) && !files.contains_key("unit"),
        crate::language::Msg("server.deploy.files_changed")
    );
    ensure!(
        record.has_data || (!work.try_exists()? && !native.try_exists()?),
        crate::language::Msg("server.deploy.new_data")
    );
    check_tree(&plan.dir)?;
    let protected = plan.removal_paths(root, &work, &native)?;
    check(&mut plan.objects, &protected, record.delete_data).await?;
    plan.checkpoint(Phase::Metadata, record.has_data)?;
    plan.finish_files(root, record.has_data).await
}

pub(crate) async fn finish(
    root: &Path,
    id: &str,
    expected: &str,
    delete_data: bool,
) -> Result<Value> {
    let _guard = runtime::lock(root)?;
    let kept = confirm(root, id, expected, delete_data)?;
    let dir = runtime::state_dir(root, id);
    require_reconciled(&dir)?;
    ensure!(
        !crate::routes::list(root)?
            .values()
            .any(|r| crate::bindings::belongs_to(r, id)),
        crate::language::Msg("server.deploy.routes_present")
    );
    let previous = kept.removal.clone();
    if let Some(record) = &previous
        && record.phase == Phase::Metadata
    {
        finish_metadata(root, kept, record, check_foreign_mounts).await?;
    } else {
        let release = if let Some(record) = &previous {
            record.release.clone()
        } else {
            legacy_release(&dir)?
        };
        let path = dir.join(&release).join("manifest.json");
        ensure!(
            crate::routes::trusted_file(&path)?,
            crate::language::Msg("server.deploy.manifest")
        );
        let mut item: Deployment = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)?;
        ensure!(
            item.config.id() == id
                && item.runtime.release == release
                && item.config.method == kept.method
                && item.config.template == kept.template,
            crate::language::Msg("server.deploy.owner")
        );
        item.runtime.running = false;
        let mut plan = Removal::prepare(root, &item, delete_data).await?;
        ensure!(
            plan.objects.running.is_empty()
                && !plan
                    .unit
                    .is_some_and(|(enabled, running)| enabled || running)
                && plan.retained.uid == kept.uid
                && subset(&plan.retained.volumes, &kept.volumes),
            crate::language::Msg("server.deploy.resource_replaced")
        );
        let fresh = plan
            .retained
            .removal
            .as_ref()
            .ok_or(crate::language::Msg("server.deploy.no_info"))?;
        if let Some(old) = previous {
            old.verify(fresh)?;
            if old.files.contains_key("unit") && plan.unit.is_none() {
                // A previous attempt could have stopped between unlink and reload.
                output(program("/usr/bin/systemctl").arg("daemon-reload"), 25, 8192).await?;
            }
        } else {
            ensure!(
                !delete_data
                    && fresh.containers.is_empty()
                    && fresh.networks.is_empty()
                    && plan.unit.is_none(),
                crate::language::Msg("server.deploy.legacy_missing")
            );
        }
        plan.checkpoint(Phase::Resources, false)?;
        plan.cleanup(root).await?;
    }
    if !runtime::reservations(root)?
        .iter()
        .any(|r| r.owner.split_once(':').map(|v| v.0) == id.split_once(':').map(|v| v.0))
    {
        crate::connections::purge(root, id.split_once(':').map(|v| v.0))?;
    }
    Ok(json!({"ok":true,"id":id,"delete_data":delete_data}))
}

pub(crate) async fn owner(node: &crate::node::Node, data: &Value) -> Result<Value> {
    let id = text(data, "id")?;
    ensure!(
        data["confirmation"] == id,
        crate::language::Msg("server.deploy.old_name")
    );
    let delete_data = data["delete_data"]
        .as_bool()
        .ok_or(crate::language::Msg("server.deploy.data_confirmation"))?;
    let _slot = node
        .jobs
        .try_acquire()
        .map_err(|error| crate::language::Msg("server.deploy.busy").because(error))?;
    let result = node
        .broker
        .run(crate::broker::Task::FinishRemoval {
            id: id.into(),
            expected: text(data, "expected")?.into(),
            delete_data,
        })
        .await?;
    ensure!(
        result["ok"] == true && result["id"] == id,
        crate::language::Msg("server.deploy.unfinished_removal")
    );
    let _ = node
        .db
        .record_text(
            "project",
            None,
            crate::language::Text {
                key: "server.removal.finished",
                args: serde_json::json!({"id":id}),
            },
        )
        .await;
    Ok(result)
}

#[cfg(test)]
#[path = "../tests/cases/removal_recovery.rs"]
mod tests;
