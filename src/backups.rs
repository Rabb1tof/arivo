//! Encrypted copies of one Arivo Compose deployment. All file and Docker
//! operations happen in the executor, under the same lock as deploy/rollback.
use crate::{
    broker::{output, program},
    deploy::{Deployment, Method},
    now, runtime,
    util::{digest, field, ident, text, write_atomic},
};
use anyhow::{Context, Result, bail, ensure};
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

pub(crate) const RECONFIRM: &str = "Изменились хранилище, релиз или состояние запуска. Заново проверьте назначение и допустимый простой";
pub(crate) const UPGRADE: &str =
    "Для проверки назначения и восстановления данных обновите агент Arivo до 0.18 или новее";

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
}

impl Approval {
    pub(crate) fn from_status(status: &Value, runtime: &Value) -> Result<Self> {
        ensure!(status["data_verification"] == true, UPGRADE);
        ensure!(
            status["installed"] == true && status["index_error"] != true,
            "Проверьте доступность хранилища и обновите список копий"
        );
        let destination = field(status, "destination");
        ensure!(
            valid_hash(destination),
            "Сначала подключите хранилище резервных копий"
        );
        ensure!(
            runtime["unknown"] != true,
            "Состояние инстанса не подтверждено"
        );
        let release = text(runtime, "release")?;
        ensure!(
            release.len() == 32 && release.bytes().all(|c| c.is_ascii_hexdigit()),
            RECONFIRM
        );
        Ok(Self {
            destination: destination.into(),
            release: release.into(),
            running: runtime["running"].as_bool().context(RECONFIRM)?,
        })
    }

    fn check(request: &Value, destination: &str, item: &Deployment) -> Result<()> {
        ensure!(
            valid_hash(destination)
                && request["destination"] == destination
                && request["release"] == item.runtime.release
                && request["running"] == item.runtime.running,
            RECONFIRM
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
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    id: String,
    release: String,
    fingerprint: String,
    created: i64,
    volumes: Vec<String>,
    exports: Vec<String>,
    bytes: u64,
    #[serde(default)]
    snapshot: String,
    #[serde(default)]
    checked: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    verification: Option<Verification>,
}
impl Snapshot {
    fn same_archive(&self, other: &Self) -> bool {
        self.id == other.id
            && self.release == other.release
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
                && self.release.len() == 32
                && self.release.bytes().all(|c| c.is_ascii_hexdigit())
                && self.created > 0
                && self.volumes.len() <= 128
                && self.exports.len() <= 500,
            "Некорректные данные копии"
        );
        for name in self.volumes.iter().chain(&self.exports) {
            ident(name)?;
        }
        Ok(())
    }
    fn public(&self) -> Value {
        json!({"id":self.id,"release":self.release,"created":self.created,"checked":if self.verified(){self.checked}else{0},
            "verification":self.verification,"recheck":self.checked_before()&&!self.verified(),
            "volumes":self.volumes,"exports":self.exports,"bytes":self.bytes,"snapshot":self.snapshot})
    }
}
fn valid_id(id: &str) -> Result<()> {
    ensure!(
        id.split_once(':')
            .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
        "Выберите проект и инстанс"
    );
    Ok(())
}
fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn regular(dir: &Path, file: &str, limit: u64) -> Result<Vec<u8>> {
    let path = dir.join(file);
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_file(),
        "Не удалось безопасно прочитать состав копии"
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
        "Проверьте папку тестового восстановления"
    );
    recovery::trials(&path)
}

pub(crate) async fn require_verified(
    root: &Path,
    item: &Deployment,
    refresh: bool,
) -> Result<String> {
    let repo = store::Repository::open(root)?;
    if refresh {
        repo.sync().await?;
    }
    let hash = item.fingerprint()?;
    let id = item.config.id();
    let clock = now();
    let mut verified = None;
    repo.scan(|row| {
        if verified.is_none()
            && row.id == id
            && row.fingerprint == hash
            && row.verified()
            && (clock - 86400..=clock).contains(&row.created)
            && row.checked <= clock
        {
            verified = Some(row.snapshot);
        }
        Ok(())
    })?;
    verified.context("Проверьте восстановление данных текущего инстанса из копии не старше суток. Ранее проверенные копии требуют повторной сверки данных")
}

pub(super) async fn execute(root: &Path, op: &str, input: &Value) -> Result<Value> {
    if op == "backup-status" {
        return store::status(root, input);
    }
    let _lock = runtime::lock(root)?;
    if op == "backup-save" {
        return store::configure(root, input).await;
    }
    if op == "backup-discard" {
        ensure!(
            input["confirm"] == true,
            "Подтвердите удаление тестового инстанса"
        );
        return recovery::discard(&store::work(root)?, text(input, "id")?, text(input, "key")?)
            .await;
    }
    if op == "backup-refresh" {
        store::Repository::open(root)?.sync().await?;
        return store::status(root, &json!({}));
    }
    let id = text(input, "id")?;
    valid_id(id)?;
    ensure!(input["confirm"] == true, "Подтвердите действие с копией");
    match op {
        "backup-create" => {
            let item = runtime::active(root, id)?;
            let settings = store::Settings::load(root)?;
            Approval::check(input, &settings.destination, &item)?;
            let repo = store::Repository::new(root, settings)?;
            repo.scan(|_| Ok(()))
                .context("Обновите список копий. Сначала нужно восстановить индекс")?;
            let stage = stage(root)?;
            let deadline = input.get("start_before");
            data::check_window(deadline)?;
            let info = data::capture(root, &item, stage.path(), deadline).await?;
            let saved = repo.archive(stage.path(), info).await?;
            Ok(saved.public())
        }
        "backup-verify" => {
            let repo = store::Repository::open(root)?;
            ensure!(
                input
                    .get("destination")
                    .is_none_or(|d| *d == repo.settings.destination),
                RECONFIRM
            );
            let mut row = repo.select(id, text(input, "snapshot")?)?;
            let stage = stage(root)?;
            let (_, _, free, _) = crate::metrics::space(stage.path())?;
            ensure!(
                free > row
                    .bytes
                    .saturating_mul(2)
                    .saturating_add(100 * 1024 * 1024),
                "Освободите место для восстановления и временных томов"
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
            let result =
                recovery::verify_saved(root, stage.path(), &row, input["keep"] == true, &mut proof)
                    .await;
            row.verification = Some(proof);
            if result.is_err() {
                repo.record(&row)?;
            }
            let result = result?;
            repo.verified(&mut row).await?;
            Ok(json!({"item":row.public(),"result":result}))
        }
        _ => bail!("Неизвестная операция резервного копирования"),
    }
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
    let result = node
        .broker
        .run(crate::broker::Task::Backup {
            action: action.into(),
            data,
        })
        .await;
    if action != "backup-status" {
        let label = match action {
            "backup-create" => "Создание копии",
            "backup-verify" => "Тестовое восстановление",
            "backup-discard" => "Удаление тестового инстанса",
            "backup-save" => "Подключение хранилища",
            _ => "Чтение хранилища",
        };
        node.db
            .record(
                "backup",
                Some((
                    &id,
                    "backup",
                    if result.is_ok() { "done" } else { "failed" },
                )),
                format!(
                    "{label} · {id} · {}",
                    if result.is_ok() {
                        "Готово"
                    } else {
                        "Ошибка"
                    }
                ),
            )
            .await?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn backup_approval_binds_destination_release_and_downtime_together() -> Result<()> {
        let deployment = item()?;
        let endpoint = "d".repeat(64);
        let status = json!({"installed":true,"data_verification":true,"destination":endpoint});
        let runtime = serde_json::to_value(&deployment.runtime)?;
        let approved = Approval::from_status(&status, &runtime)?;
        let request = serde_json::to_value(&approved)?;
        Approval::check(&request, &endpoint, &deployment)?;
        let legacy = json!({"id":deployment.config.id(),"release":deployment.runtime.release,
            "confirm":true,"request_id":uuid::Uuid::new_v4()});
        assert_eq!(
            Approval::check(&legacy, &endpoint, &deployment)
                .unwrap_err()
                .to_string(),
            RECONFIRM
        );
        assert_eq!(
            Approval::from_status(&json!({"installed":true,"backup_window":true}), &runtime)
                .err()
                .unwrap()
                .to_string(),
            UPGRADE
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
            assert_eq!(refused.to_string(), RECONFIRM);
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
