//! Only rotate the predecessor after a verified start. The marker is
//! independent of update-state.json: a second request may replace that report.
use super::*;

pub(super) const FILE: &str = "update-switch.json";
pub(super) const PENDING: &str = "Переключение версии ещё не подтверждено. Проверьте запуск службы и выполните sudo arivo update status. Если блокировка осталась, сохраните аварийную копию и сверьте программу и данные перед продолжением.";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Recovery {
    Promoting,
    WritingData,
    DataReady,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    id: Uuid,
    folder: String,
    rollback: bool,
    #[serde(default)]
    restored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery: Option<Recovery>,
    target: String,
    original: String,
    proof: String,
    record: String,
}

impl Intent {
    fn read(root: &Path) -> Result<Self> {
        let change: Self = serde_json::from_slice(&read_limited(&root.join(FILE), 4096)?)?;
        ensure!(
            change
                .folder
                .strip_prefix("update-")
                .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
            PENDING
        );
        Ok(change)
    }

    fn verify(&self, dir: &Path) -> Result<()> {
        ensure!(
            fs::symlink_metadata(dir)?.is_dir()
                && self.record == file_digest(&dir.join("compatibility.json"))?
                && self.proof == snapshot_proof(dir)?,
            PENDING
        );
        Ok(())
    }

    fn phase(&mut self, root: &Path, phase: Recovery) -> Result<()> {
        self.recovery = Some(phase);
        write_atomic(&root.join(FILE), serde_json::to_vec(self)?, 0o600)
    }
}

pub(super) fn pending_reason(root: &Path) -> &'static str {
    if reinstall::interrupted(root) {
        return reinstall::PENDING;
    }
    if let Ok(change) = Intent::read(root)
        && !change.restored
        && change.recovery.is_none()
        && !root.join(change.folder).join("before").exists()
        && root.join("update-recovery").is_dir()
    {
        return "Не подтверждена фаза аварийного возврата старой версии. Сохраните update-switch.json и update-recovery. Сверьте установленную программу, состояние службы, базу и WAL. Не удаляйте блокировку вручную. После проверки запуска выполните sudo arivo update status.";
    }
    PENDING
}

pub(super) fn guard(root: &Path) -> Result<()> {
    let path = root.join(FILE);
    ensure!(
        !path.is_symlink() && !path.try_exists()?,
        pending_reason(root)
    );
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
        recovery: None,
        target: file_digest(target)?,
        original: file_digest(&saved.join("arivo"))?,
        proof: snapshot_proof(&saved)?,
        record: file_digest(&saved.join("compatibility.json"))?,
    };
    fs::File::open(stage)?.sync_all()?;
    write_atomic(&root.join(FILE), serde_json::to_vec(&change)?, 0o600)
}

pub(super) fn promoting(root: &Path, stage: &Path) -> Result<()> {
    let mut change = Intent::read(root)?;
    ensure!(
        stage == root.join(&change.folder) && change.recovery.is_none() && !change.restored,
        PENDING
    );
    change.verify(&stage.join("before"))?;
    change.phase(root, Recovery::Promoting)
}

// The service has stopped. Commit the closed data set before switching the
// executable. If power is lost after the final rename, the installed hash
// and DataReady together suffice. Never restore a live DB during reconcile.
pub(super) fn restore_stopped(root: &Path, dir: &Path, binary: &Path, home: &Path) -> Result<()> {
    let mut change = Intent::read(root)?;
    ensure!(
        change.recovery == Some(Recovery::Promoting) && dir == root.join("update-recovery"),
        PENDING
    );
    change.verify(dir)?;
    if !change.rollback {
        change.phase(root, Recovery::WritingData)?;
        restore_data(dir, home)?;
    }
    change.phase(root, Recovery::DataReady)?;
    copy_binary(&dir.join("arivo"), binary)
}

pub(super) fn clear(root: &Path) -> Result<()> {
    fs::remove_file(root.join(FILE))?;
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

// The caller holds deployment.lock. Check both file identities again even
// after a power loss between renames. Never change live data on this path.
pub(super) fn finish(root: &Path, binary: &Path) -> Result<()> {
    let change = Intent::read(root)?;
    ensure!(change.recovery != Some(Recovery::WritingData), PENDING);
    let emergency = root.join("update-recovery");
    let live = file_digest(binary)?;
    if change.restored || change.recovery == Some(Recovery::DataReady) {
        change.verify(&emergency)?;
        ensure!(live == change.original, PENDING);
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
    ensure!(
        !saved.is_symlink() && !older.is_symlink() && !previous.is_symlink(),
        PENDING
    );
    // The failed-start path promoted the snapshot but never began restoring
    // data. A later healthy start can finish the normal rotation. Reattach
    // only this intent's verified set. Never substitute an older predecessor.
    if !saved.try_exists()? && change.verify(&previous).is_err() {
        ensure!(
            !older.try_exists()? && (live == change.target || live == change.original),
            PENDING
        );
        change.verify(&emergency)?;
        ensure!(
            file_digest(&emergency.join("arivo"))? == change.original,
            PENDING
        );
        if change.recovery.is_none() {
            // rc.2 promoted the closed snapshot, then restored the old
            // executable *before* touching any live data. A distinct,
            // healthy target proves that the latter step never started.
            // This exception is not valid for workers with any other order.
            let record: Value = serde_json::from_slice(&read_limited(
                &emergency.join("compatibility.json"),
                1024,
            )?)?;
            ensure!(
                live == change.target
                    && change.target != change.original
                    && record["version"] == "0.18.0-rc.2"
                    && record["format"]
                        == format_digest("arivo-grants-jobs-and-instances-v3-lineage-cleanup")
                    && record["proof"] == change.proof,
                pending_reason(root)
            );
        }
        fs::rename(&emergency, &saved)?;
        fs::File::open(&stage)?.sync_all()?;
        fs::File::open(root)?.sync_all()?;
    }
    let source = if saved.try_exists()? {
        &saved
    } else {
        &previous
    };
    change.verify(source)?;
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
    let svc = service()?;
    ensure!(healthy_now(svc).await, PENDING);
    // A surviving process can still be executing the inode replaced on disk.
    // The Docker unit's MainPID is its CLI, not the panel inside the container.
    use std::os::unix::fs::MetadataExt;
    let id = if svc == "arivo.service" && crate::install::installed_mode()? == "docker" {
        crate::versions::docker(
            &[
                "container",
                "inspect",
                "--format",
                "{{.State.Pid}}",
                "arivo-panel",
            ],
            10,
        )
        .await?
    } else {
        let output = output(
            program("/usr/bin/systemctl").args(["show", "--property=MainPID", "--value", svc]),
            10,
            64,
        )
        .await?;
        std::str::from_utf8(&output)?.trim().to_owned()
    };
    let pid: u32 = id.parse()?;
    ensure!(pid > 1, PENDING);
    let process = fs::metadata(format!("/proc/{pid}/exe"))?;
    let installed = fs::symlink_metadata(BIN)?;
    ensure!(
        installed.is_file() && installed.dev() == process.dev() && installed.ino() == process.ino(),
        PENDING
    );
    finish(root, Path::new(BIN))
}
