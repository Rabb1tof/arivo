//! Only rotate the predecessor after a verified start. The marker is
//! independent of update-state.json: a second request may replace that report.
use super::*;

const FILE: &str = "update-switch.json";
pub(super) const PENDING: &str = "Переключение версии ещё не подтверждено. Ручной откат недоступен. Проверьте запуск службы и повторите проверку версии.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    id: Uuid,
    folder: String,
    rollback: bool,
    #[serde(default)]
    restored: bool,
    target: String,
    original: String,
    proof: String,
    record: String,
}

pub(super) fn guard(root: &Path) -> Result<()> {
    let path = root.join(FILE);
    ensure!(!path.is_symlink() && !path.try_exists()?, PENDING);
    Ok(())
}

pub(super) fn begin(
    root: &Path,
    stage: &Path,
    id: Uuid,
    target: &Path,
    rollback: bool,
) -> Result<()> {
    guard(root)?;
    let saved = stage.join("before");
    let change = Intent {
        id,
        folder: stage
            .file_name()
            .and_then(|v| v.to_str())
            .context(PENDING)?
            .into(),
        rollback,
        restored: false,
        target: file_digest(target)?,
        original: file_digest(&saved.join("arivo"))?,
        proof: snapshot_proof(&saved)?,
        record: file_digest(&saved.join("compatibility.json"))?,
    };
    fs::File::open(stage)?.sync_all()?;
    write_atomic(&root.join(FILE), serde_json::to_vec(&change)?, 0o600)
}

// Only record this phase after both the executable and (when applicable)
// the closed database have been restored. The temporary directory is now
// disposable even if the agent cannot reach the hub before the timeout.
pub(super) fn restored(root: &Path) -> Result<()> {
    let mut pending: Intent = serde_json::from_slice(&read_limited(&root.join(FILE), 4096)?)?;
    pending.restored = true;
    write_atomic(&root.join(FILE), serde_json::to_vec(&pending)?, 0o600)
}

fn clear(root: &Path) -> Result<()> {
    fs::remove_file(root.join(FILE))?;
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

// The caller holds deployment.lock. Check both file identities again even
// after a power loss between renames. Never change live data on this path.
pub(super) fn finish(root: &Path, binary: &Path) -> Result<()> {
    let change: Intent = serde_json::from_slice(&read_limited(&root.join(FILE), 4096)?)?;
    ensure!(
        change
            .folder
            .strip_prefix("update-")
            .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
        PENDING
    );
    if change.restored {
        let emergency = root.join("update-recovery");
        ensure!(
            fs::symlink_metadata(&emergency)?.is_dir()
                && change.record == file_digest(&emergency.join("compatibility.json"))?
                && change.proof == snapshot_proof(&emergency)?
                && file_digest(binary)? == change.original,
            PENDING
        );
        report(
            root,
            change.id,
            "reverted",
            if change.rollback {
                "Попытка отката не удалась. Прежняя версия запущена, данные сохранены"
            } else {
                "Сбой обновления. Восстановлены предыдущая версия и данные"
            },
        )?;
        return clear(root);
    }
    let stage = root.join(&change.folder);
    ensure!(fs::symlink_metadata(&stage)?.is_dir(), PENDING);
    let saved = stage.join("before");
    let previous = root.join("previous");
    let older = stage.join("older");
    let source = if saved.try_exists()? {
        &saved
    } else {
        &previous
    };
    ensure!(
        fs::symlink_metadata(source)?.is_dir()
            && change.record == file_digest(&source.join("compatibility.json"))?
            && change.proof == snapshot_proof(source)?,
        PENDING
    );
    let live = file_digest(binary)?;
    if live != change.target {
        // The switch was interrupted before replacing the executable.
        ensure!(
            live == change.original && source == &saved && !older.try_exists()?,
            PENDING
        );
        report(
            root,
            change.id,
            "failed",
            "Переключение прервано. Прежняя версия работает, снимок сохранён.",
        )?;
        return clear(root);
    }
    if source == &saved {
        if previous.try_exists()? {
            ensure!(
                !older.try_exists()? && fs::symlink_metadata(&previous)?.is_dir(),
                PENDING
            );
            fs::rename(&previous, &older)?;
            fs::File::open(&stage)?.sync_all()?;
            fs::File::open(root)?.sync_all()?;
        }
        fs::rename(&saved, &previous)?;
    }
    fs::File::open(&stage)?.sync_all()?;
    fs::File::open(root)?.sync_all()?;
    if change.rollback {
        report(
            root,
            change.id,
            "rolled_back",
            "Возвращена предыдущая версия. Права, задания и настройки сохранены",
        )?;
    } else {
        report(root, change.id, "done", "Проверка службы пройдена")?;
    }
    clear(root)
}

// Installed service and update worker can overlap. A reader must not
// complete the worker's rotation while it can still revert on a failed boot.
pub(super) async fn reconcile(root: &Path) -> Result<()> {
    if guard(root).is_ok() {
        return Ok(());
    }
    let _hold = crate::runtime::lock(root)?;
    if guard(root).is_ok() {
        return Ok(());
    }
    ensure!(healthy_now(service()?).await, PENDING);
    finish(root, Path::new(BIN))
}
