//! The new installer may be the first program that understands the newer
//! schema. Keep the existing service and its closed SQLite files together.
use super::*;
use std::os::unix::fs::MetadataExt;
use tokio::process::Command;

const PANEL_FILES: &[&str] = &[
    "/etc/systemd/system/arivo.service",
    "/etc/arivo/panel.env",
    "/etc/systemd/system/arivo-broker@.service",
    "/etc/systemd/system/arivo-broker.socket",
    "/etc/arivo/panel-mode",
    "/etc/arivo/panel-container",
];
const AGENT_FILES: &[&str] = &[
    "/etc/systemd/system/arivo-agent.service",
    "/etc/arivo/agent.env",
    "/etc/systemd/system/arivo-broker@.service",
    "/etc/systemd/system/arivo-broker.socket",
];

fn same_binary(from: &Path, to: &Path) -> Result<bool> {
    let a = fs::metadata(from)?;
    let b = fs::symlink_metadata(to)?;
    ensure!(
        b.is_file() && b.uid() == 0 && b.mode() & 0o022 == 0,
        "Проверьте владельца установленного Arivo"
    );
    if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
        return Ok(true);
    }
    if a.len() != b.len() {
        return Ok(false);
    }
    let hash = |path: &Path| -> Result<_> {
        let mut h = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut h)?;
        Ok(h.finalize())
    };
    Ok(hash(from)? == hash(to)?)
}

fn separate(previous: &str, next: &str, same: bool) -> Result<()> {
    ensure!(
        previous == next || same,
        "Сначала обновите Arivo в текущем режиме (--{previous}). После проверки входа отдельно выполните sudo arivo install --{next}. Сервер не изменён."
    );
    Ok(())
}

fn capture(dir: &Path, files: &[&str], binary: &Path, home: &Path) -> Result<()> {
    snapshot(dir, binary, home)?;
    let trusted = fs::symlink_metadata(binary)?.uid();
    for (i, file) in files.iter().enumerate() {
        let path = Path::new(file);
        if !path.try_exists()? && i >= 4 {
            continue;
        }
        let info = fs::symlink_metadata(path)?;
        ensure!(
            info.is_file() && info.uid() == trusted && info.mode() & 0o022 == 0,
            "Нельзя сохранить настройки службы {file}"
        );
        let bytes = read_limited(path, 1024 * 1024)?;
        write_atomic(&dir.join(format!("system-{i}")), bytes, info.mode() & 0o777)?;
    }
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn put_back(dir: &Path, files: &[&str], binary: &Path, home: &Path) -> Result<()> {
    restore(dir, binary, home)?;
    for (i, file) in files.iter().enumerate() {
        let path = dir.join(format!("system-{i}"));
        if path.try_exists()? {
            let mode = fs::symlink_metadata(&path)?.mode() & 0o777;
            write_atomic(Path::new(file), read_limited(&path, 1024 * 1024)?, mode)?;
        }
    }
    Ok(())
}

async fn run(command: &mut Command, ready: Option<&Path>) -> Result<()> {
    command.arg(ready.unwrap_or(Path::new("")));
    let status = command.status().await?;
    ensure!(status.success(), "Не удалось завершить установку Arivo");
    Ok(())
}

// A reinstall changes the immediate predecessor, but has no proof that the
// previous program supports binary-only rollback. Retire the older proof
// before starting the new service. Put it back only with the original state.
fn retire_proof(root: &Path, before: &Path) -> Result<()> {
    let file = root.join("previous/compatibility.json");
    if file.try_exists()? {
        ensure!(fs::symlink_metadata(&file)?.is_file(), INCOMPATIBLE);
        fs::rename(file, before.join("former-compatibility.json"))?;
    }
    Ok(())
}
fn restore_proof(root: &Path, before: &Path) -> Result<()> {
    let from = before.join("former-compatibility.json");
    if from.try_exists()? {
        let file = root.join("previous/compatibility.json");
        ensure!(!file.try_exists()?, INCOMPATIBLE);
        fs::rename(from, file)?;
    }
    Ok(())
}

pub(crate) async fn execute(
    command: &mut Command,
    mode: &str,
    agent: bool,
    rights: &str,
    with_tools: bool,
) -> Result<()> {
    if !Path::new("/etc/arivo/role").try_exists()? {
        crate::install::tools::prepare(with_tools, false, mode == "docker").await?;
        return run(command, None).await;
    }
    let svc = service()?;
    ensure!(
        agent == (svc == "arivo-agent.service"),
        "На сервере уже установлена другая роль Arivo"
    );
    switching::guard(Path::new(ROOT))?;
    let old_mode = crate::install::installed_mode()?;
    let same = same_binary(&std::env::current_exe()?, Path::new(BIN))?;
    separate(&old_mode, mode, same)?;
    crate::install::tools::prepare(with_tools, true, mode == "docker").await?;
    if same {
        return run(command, None).await;
    }
    let root = Path::new(ROOT);
    let _hold =
        crate::runtime::lock(root).context("Дождитесь завершения операции перед переустановкой")?;
    switching::guard(root)?;
    let docker = old_mode == "docker";
    let files = if agent { AGENT_FILES } else { PANEL_FILES };
    let rights_path = Path::new("/etc/arivo/permissions.json");
    let existing_policy = rights_path.try_exists()?;
    let registered = !agent || Path::new(HOME).join("agent.json").is_file();
    let running = registered && control("is-active", svc).await.is_ok();
    let tmp = tempfile::Builder::new()
        .prefix("reinstall-")
        .tempdir_in(root)?;
    let before = tmp.path().join("before");
    let ready = tmp.path().join("ready");
    let resume = async {
        if running {
            control("start", svc).await?;
        }
        Ok(())
    };
    let (binary, home) = (Path::new(BIN), Path::new(HOME));
    prepare_switch(
        stop(svc, docker),
        || {
            capture(&before, files, binary, home)?;
            retire_proof(root, &before)
        },
        resume,
    )
    .await
    .context("Не удалось подготовить безопасную переустановку")?;
    let result = run(command, Some(&ready)).await;
    if result.is_ok() || ready.try_exists().unwrap_or(true) {
        // Once the new panel accepts requests, a later error printing the
        // instructions is not a reason to rewind its access decisions.
        return result;
    }
    let failure = result.unwrap_err();
    recover(root, tmp, stop(svc, docker), |dir| {
        put_back(dir, files, binary, home)?;
        restore_proof(root, dir)
    })
    .await
    .context("Автоматический возврат не завершён. Проверьте аварийную копию панели")?;
    // A previous installation has no policy file. Undo only the untouched
    // migrated defaults created by this attempt, never local admin changes.
    if !existing_policy && !rights.is_empty() {
        let lock = fs::File::open("/etc/arivo")?;
        lock.lock()?;
        if fs::read_to_string(rights_path).is_ok_and(|s| s.trim() == rights) {
            fs::remove_file(rights_path)?;
        }
    }
    output(program("/usr/bin/systemctl").arg("daemon-reload"), 30, 2048).await?;
    if running {
        control("start", svc).await?;
        if !agent {
            healthy(svc).await?;
        }
    }
    bail!(
        "Установка не завершена. Восстановлены предыдущая программа, данные и настройки службы. {failure:#}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reinstall_restores_configuration_and_closed_database_together() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        let snapshot = root.join("safe");
        let home = root.join("private");
        fs::create_dir(&home)?;
        let file = root.join("service");
        let binary = root.join("arivo");
        write_atomic(&file, "previous mode", 0o600)?;
        write_atomic(&binary, "previous program", 0o755)?;
        let paths = [file.to_str().unwrap()];
        let db = home.join("arivo.sqlite");
        let wal = home.join("arivo.sqlite-wal");
        let shm = home.join("arivo.sqlite-shm");
        fs::write(&db, "previous DB")?;
        fs::write(&wal, "previous WAL")?;
        capture(&snapshot, &paths, &binary, &home)?;
        assert!(!snapshot.join("compatibility.json").exists());
        for path in [&file, &binary, &db, &wal, &shm] {
            fs::write(path, "changed")?;
        }
        put_back(&snapshot, &paths, &binary, &home)?;
        assert_eq!(fs::read_to_string(&file)?, "previous mode");
        assert_eq!(fs::read_to_string(&binary)?, "previous program");
        assert_eq!(fs::read_to_string(&db)?, "previous DB");
        assert_eq!(fs::read_to_string(&wal)?, "previous WAL");
        assert!(!shm.exists());
        assert_eq!(fs::metadata(&file)?.mode() & 0o777, 0o600);
        Ok(())
    }
    #[test]
    fn installation_cannot_jump_over_a_release_or_lose_the_old_history_on_failure() -> Result<()> {
        let base = tempfile::tempdir()?;
        let root = base.path();
        let prior = root.join("previous");
        let before = root.join("before");
        fs::create_dir(&prior)?;
        fs::create_dir(&before)?;
        fs::write(prior.join("arivo"), b"version A")?;
        fs::write(prior.join("arivo.sqlite"), b"db A")?;
        mark_compatible(&prior)?;
        assert_eq!(status(root)?["rollback_version"], VERSION);
        assert!(check_target(&prior, Some("0.0.0")).is_err());
        retire_proof(root, &before)?;
        assert_eq!(status(root)?["rollback"], false);
        assert!(check_target(&prior, None).is_err());
        assert_eq!(fs::read(prior.join("arivo.sqlite"))?, b"db A");
        restore_proof(root, &before)?;
        assert_eq!(check_target(&prior, Some(VERSION))?, VERSION);
        fs::write(prior.join("arivo.sqlite"), b"db B")?;
        assert!(check_target(&prior, None).is_err());
        Ok(())
    }

    #[test]
    fn change_mode_and_binary_in_independent_steps_only() -> Result<()> {
        for (old, new) in [("native", "docker"), ("docker", "native")] {
            let refusal = separate(old, new, false).unwrap_err().to_string();
            assert!(refusal.contains(&format!("--{old}")) && refusal.contains(&format!("--{new}")));
            separate(old, old, false)?;
            separate(old, new, true)?;
        }
        Ok(())
    }
}
