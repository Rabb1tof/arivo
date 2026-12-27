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
}
impl Snapshot {
    fn verified(&self) -> bool {
        self.created > 0 && self.checked >= self.created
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
        json!({"id":self.id,"release":self.release,"created":self.created,"checked":self.checked,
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
    repo.entries()?.into_iter().find(|r|r.id==item.config.id()&&r.fingerprint==hash&&r.checked>=r.created&&r.created>=now()-86400 && r.created<=now()).map(|r|r.snapshot)
        .context("Создайте копию текущего инстанса и проверьте восстановление. Подходит копия не старше суток")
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
    let repo = store::Repository::open(root)?;
    if op == "backup-refresh" {
        repo.sync().await?;
        return store::status(root, &json!({}));
    }
    let id = text(input, "id")?;
    valid_id(id)?;
    ensure!(input["confirm"] == true, "Подтвердите действие с копией");
    match op {
        "backup-create" => {
            let item = runtime::active(root, id)?;
            ensure!(
                item.runtime.release == text(input, "release")?,
                "Инстанс изменился. Откройте его заново"
            );
            let stage = stage(root)?;
            let deadline = input.get("start_before");
            data::check_window(deadline)?;
            let info = data::capture(root, &item, stage.path(), deadline).await?;
            let saved = repo.archive(stage.path(), info).await?;
            Ok(saved.public())
        }
        "backup-verify" => {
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
            repo.unpack(&row, stage.path()).await?;
            let result =
                recovery::verify_saved(root, stage.path(), &row, input["keep"] == true).await?;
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
