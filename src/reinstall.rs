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
    "/etc/systemd/system/arivo-cert.service",
    "/etc/systemd/system/arivo-cert.timer",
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
        crate::language::Msg("server.installer.installed_owner")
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
        crate::language::Text {
            key: "server.reinstall.separate",
            args: serde_json::json!({"previous":previous,"next":next})
        }
    );
    Ok(())
}

fn capture(dir: &Path, files: &[&str], binary: &Path, home: &Path) -> Result<()> {
    snapshot(dir, binary, home)?;
    let trusted = fs::symlink_metadata(binary)?.uid();
    for (i, file) in files.iter().enumerate() {
        let path = Path::new(file);
        if !path.is_symlink() && !path.try_exists()? && i >= 4 {
            continue;
        }
        let info = fs::symlink_metadata(path)?;
        ensure!(
            info.is_file()
                && info.uid() == trusted
                && info.mode() & 0o022 == 0
                && info.nlink() == 1,
            crate::language::Text {
                key: "server.reinstall.file",
                args: serde_json::json!({"file":file})
            }
        );
        let bytes = read_limited(path, 1024 * 1024)?;
        write_atomic(&dir.join(format!("system-{i}")), bytes, info.mode() & 0o777)?;
    }
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn put_back(dir: &Path, files: &[&str], binary: &Path, home: &Path) -> Result<()> {
    ensure!(fs::symlink_metadata(dir.join("arivo"))?.is_file(), PENDING);
    restore_data(dir, home)?;
    for (i, file) in files.iter().enumerate() {
        let path = dir.join(format!("system-{i}"));
        if i < 4 || path.try_exists()? {
            let mode = fs::symlink_metadata(&path)?.mode() & 0o777;
            write_atomic(Path::new(file), read_limited(&path, 1024 * 1024)?, mode)?;
        } else if Path::new(file).try_exists()? {
            // Optional files absent on an older installation must stay absent.
            ensure!(fs::symlink_metadata(file)?.is_file(), PENDING);
            fs::remove_file(file)?;
            fs::File::open(Path::new(file).parent().ok_or(PENDING)?)?.sync_all()?;
        }
    }
    copy_binary(&dir.join("arivo"), binary)
}

async fn run(command: &mut Command, ready: Option<&Path>) -> Result<()> {
    command.arg(ready.unwrap_or(Path::new("")));
    let status = command.status().await?;
    ensure!(
        status.success(),
        crate::language::Msg("server.installer.finish")
    );
    Ok(())
}

// A reinstall changes the immediate predecessor, but has no proof that the
// previous program supports binary-only rollback. Retire the older proof
// before starting the new service. Put it back only with the original state.
fn retire_proof(root: &Path, before: &Path) -> Result<()> {
    let file = root.join("previous/compatibility.json");
    if file.try_exists()? {
        ensure!(fs::symlink_metadata(&file)?.is_file(), INCOMPATIBLE);
        fs::rename(&file, before.join("former-compatibility.json"))?;
        fs::File::open(before)?.sync_all()?;
        fs::File::open(file.parent().ok_or(INCOMPATIBLE)?)?.sync_all()?;
    }
    Ok(())
}
fn restore_proof(root: &Path, before: &Path) -> Result<()> {
    let from = before.join("former-compatibility.json");
    if from.try_exists()? {
        let file = root.join("previous/compatibility.json");
        let record = read_limited(&from, 1024)?;
        if file.try_exists()? {
            ensure!(read_limited(&file, 1024)? == record, INCOMPATIBLE);
        } else {
            write_atomic(&file, record, 0o600)?;
        }
    }
    Ok(())
}

pub(super) const PENDING: crate::language::Msg =
    crate::language::Msg("server.installer.interrupted_reinstall");
const GUARD: &str = "[Unit]\nConditionPathExists=!/var/lib/arivo-executor/update-switch.json\n";

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Saved,
    Writing,
    Restored,
}

// This record intentionally cannot be mistaken for an ordinary update. An
// older worker still sees the same update-switch.json and refuses to switch.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Return {
    reinstall: String,
    agent: bool,
    docker: bool,
    running: bool,
    original_policy: Option<String>,
    migrated_policy: Option<String>,
    original: String,
    candidate: String,
    seal: String,
    phase: Phase,
    installed: Vec<Option<(u32, String)>>,
}

pub(crate) fn interrupted(root: &Path) -> bool {
    read_limited(&root.join(switching::FILE), 4096)
        .is_ok_and(|bytes| serde_json::from_slice::<Return>(&bytes).is_ok())
}

fn policy_fingerprint(path: &Path) -> Result<Option<String>> {
    if !path.is_symlink() && !path.try_exists()? {
        return Ok(None);
    }
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.is_file()
            && info.nlink() == 1
            && info.mode() & 0o077 == 0
            && info.uid() == fs::metadata(path.parent().ok_or(PENDING)?)?.uid(),
        PENDING
    );
    Ok(Some(crate::util::digest(read_limited(path, 8192)?)))
}

fn seal(dir: &Path, trusted: u32) -> Result<String> {
    let owner = fs::symlink_metadata(dir)?;
    ensure!(
        owner.is_dir() && owner.uid() == trusted && owner.mode() & 0o022 == 0,
        PENDING
    );
    let mut entries = std::collections::BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let info = fs::symlink_metadata(&path)?;
        ensure!(
            info.is_file()
                && info.uid() == trusted
                && info.mode() & 0o022 == 0
                && info.nlink() == 1,
            PENDING
        );
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(PENDING)?
            .to_owned();
        entries.insert(name, (info.mode() & 0o777, file_digest(&path)?));
    }
    Ok(crate::util::digest(serde_json::to_vec(&entries)?))
}

impl Return {
    // On a retry, an individual file can be the failed candidate's or the
    // already restored one. A third value may be an administrator's edit.
    fn check_settings(&mut self, saved: &Path, files: &[&str]) -> Result<()> {
        let owner = fs::symlink_metadata(saved)?.uid();
        let fingerprint = |file: &Path| -> Result<Option<(u32, String)>> {
            if !file.is_symlink() && !file.try_exists()? {
                return Ok(None);
            }
            let info = fs::symlink_metadata(file)?;
            ensure!(
                info.is_file()
                    && info.uid() == owner
                    && info.nlink() == 1
                    && info.mode() & 0o022 == 0,
                PENDING
            );
            Ok(Some((
                info.mode() & 0o777,
                crate::util::digest(read_limited(file, 1024 * 1024)?),
            )))
        };
        let current = files
            .iter()
            .map(|path| fingerprint(Path::new(path)))
            .collect::<Result<Vec<_>>>()?;
        if self.installed.is_empty() && self.phase == Phase::Saved {
            self.installed = current;
        } else {
            ensure!(self.installed.len() == files.len(), PENDING);
            for (i, state) in current.iter().enumerate() {
                ensure!(
                    *state == self.installed[i]
                        || *state == fingerprint(&saved.join(format!("system-{i}")))?,
                    crate::language::Text {
                        key: "server.reinstall.changed",
                        args: serde_json::json!({"file":files[i]})
                    }
                );
            }
        }
        Ok(())
    }

    fn record(&self, root: &Path) -> Result<()> {
        write_atomic(
            &root.join(switching::FILE),
            serde_json::to_vec(self)?,
            0o600,
        )
    }

    fn snapshot(&self, root: &Path) -> Result<PathBuf> {
        ensure!(
            self.reinstall
                .strip_prefix("reinstall-")
                .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric())),
            PENDING
        );
        let stage = root.join(&self.reinstall);
        let trusted = fs::symlink_metadata(root)?.uid();
        let meta = fs::symlink_metadata(&stage)?;
        ensure!(
            meta.is_dir() && meta.uid() == trusted && meta.mode() & 0o022 == 0,
            PENDING
        );
        let before = stage.join("before");
        let saved = root.join("update-recovery");
        if before.try_exists()? {
            ensure!(
                self.phase == Phase::Saved && seal(&before, trusted)? == self.seal,
                PENDING
            );
            promote_recovery(root, &before)?;
        }
        ensure!(
            !before.is_symlink()
                && seal(&saved, trusted)? == self.seal
                && file_digest(&saved.join("arivo"))? == self.original,
            PENDING
        );
        Ok(saved)
    }

    // Keep settings serialized with the actual replacement of the binary.
    // In particular a new schema could make the old worker unusable.
    fn policy_guard(&self, policy: &Path) -> Result<fs::File> {
        let dir = fs::File::open(policy.parent().ok_or(PENDING)?)?;
        dir.lock()?;
        let current = policy_fingerprint(policy)?;
        if self.original_policy.is_none() && current.is_some() && self.migrated_policy == current {
            fs::remove_file(policy)?;
            dir.sync_all()?;
        } else {
            ensure!(
                self.original_policy == current,
                crate::language::Msg("server.installer.permissions")
            );
        }
        Ok(dir)
    }

    async fn restore(&mut self, root: &Path, svc: &str, retry: bool) -> Result<()> {
        ensure!(self.agent == (svc == "arivo-agent.service"), PENDING);
        let binary = Path::new(BIN);
        let live = file_digest(binary)?;
        ensure!(live == self.candidate || live == self.original, PENDING);
        let guard = Path::new("/etc/systemd/system").join(format!("{svc}.d"));
        let saved = self.snapshot(root)?;
        if self.phase != Phase::Restored {
            if retry {
                let state = output(
                    program("/usr/bin/systemctl").args([
                        "show",
                        "--property=ActiveState",
                        "--value",
                        svc,
                    ]),
                    10,
                    256,
                )
                .await?;
                ensure!(
                    matches!(std::str::from_utf8(&state)?.trim(), "inactive" | "failed"),
                    crate::language::Text {
                        key: "server.reinstall.stop",
                        args: serde_json::json!({"svc":svc})
                    }
                );
            }
            // PID 1 enforces this even for an old executable and for the
            // container launcher, neither of which can read the executor root.
            service_guard(&guard, true)?;
            output(program("/usr/bin/systemctl").arg("daemon-reload"), 30, 2048).await?;
            stop(svc, self.docker).await?;
            let files = if self.agent { AGENT_FILES } else { PANEL_FILES };
            self.check_settings(&saved, files)?;
            self.phase = Phase::Writing;
            self.record(root)?;
            let _policy = self.policy_guard(Path::new("/etc/arivo/permissions.json"))?;
            restore_proof(root, &saved)?;
            put_back(&saved, files, binary, Path::new(HOME))?;
            self.phase = Phase::Restored;
            self.record(root)?;
        }
        // After Restored, retry only the control-plane steps. The restored
        // service may have already accepted fresh credentials and settings.
        ensure!(file_digest(binary)? == self.original, PENDING);
        service_guard(&guard, false)?;
        output(program("/usr/bin/systemctl").arg("daemon-reload"), 30, 2048).await?;
        switching::clear(root)?;
        let _ = fs::remove_dir(root.join(&self.reinstall));
        if self.running {
            control("start", svc).await.map_err(|e| {
                crate::language::Text {
                    key: "server.reinstall.start",
                    args: serde_json::json!({"svc":svc}),
                }
                .because(e)
            })?;
            if !self.agent {
                healthy(svc)
                    .await
                    .map_err(|e| crate::language::Msg("server.installer.restored").because(e))?;
            }
        }
        Ok(())
    }
}

fn service_guard(dir: &Path, install: bool) -> Result<()> {
    if !dir.try_exists()? {
        if !install {
            return Ok(());
        }
        fs::create_dir(dir)?;
        fs::File::open(dir.parent().ok_or(PENDING)?)?.sync_all()?;
    }
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == fs::metadata(dir.parent().ok_or(PENDING)?)?.uid()
            && meta.mode() & 0o022 == 0,
        PENDING
    );
    let path = dir.join("99-arivo-reinstall.conf");
    if path.try_exists()? || path.is_symlink() {
        ensure!(
            read_limited(&path, 1024)? == GUARD.as_bytes()
                && fs::symlink_metadata(&path)?.uid() == meta.uid(),
            PENDING
        );
        if !install {
            fs::remove_file(path)?;
            fs::File::open(dir)?.sync_all()?;
        }
    } else if install {
        write_atomic(&path, GUARD, 0o644)?;
    }
    Ok(())
}

pub(crate) async fn resume() -> Result<()> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.installer.restore_root")
    );
    let root = Path::new(ROOT);
    let _hold = crate::runtime::lock(root)?;
    let mut pending: Return =
        serde_json::from_slice(&read_limited(&root.join(switching::FILE), 4096)?)
            .map_err(|e| crate::language::Msg("server.installer.reinstall_receipt").because(e))?;
    pending.restore(root, service()?, true).await
}

pub(crate) async fn execute(
    command: &mut Command,
    mode: &str,
    agent: bool,
    rights: &str,
    with_tools: bool,
) -> Result<()> {
    switching::guard(Path::new(ROOT))?;
    if !Path::new("/etc/arivo/role").try_exists()? {
        crate::install::tools::prepare(with_tools, false, mode == "docker").await?;
        return run(command, None).await;
    }
    let svc = service()?;
    ensure!(
        agent == (svc == "arivo-agent.service"),
        crate::language::Msg("server.installer.role")
    );
    let old_mode = crate::install::installed_mode()?;
    let same = same_binary(&std::env::current_exe()?, Path::new(BIN))?;
    separate(&old_mode, mode, same)?;
    crate::install::tools::prepare(with_tools, true, mode == "docker").await?;
    if same {
        return run(command, None).await;
    }
    let root = Path::new(ROOT);
    let _hold = crate::runtime::lock(root)
        .map_err(|e| crate::language::Msg("server.installer.wait").because(e))?;
    switching::guard(root)?;
    let docker = old_mode == "docker";
    let files = if agent { AGENT_FILES } else { PANEL_FILES };
    let rights_path = Path::new("/etc/arivo/permissions.json");
    let original_policy = policy_fingerprint(rights_path)?;
    let registered = !agent || Path::new(HOME).join("agent.json").is_file();
    let running = registered && control("is-active", svc).await.is_ok();
    let tmp = tempfile::Builder::new()
        .prefix("reinstall-")
        .permissions(fs::Permissions::from_mode(0o700))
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
    let original = file_digest(binary)?;
    let candidate = file_digest(&std::env::current_exe()?)?;
    if !agent {
        crate::routes::dashboard_switch(root, false).await?;
    }
    let mut checksum = String::new();
    prepare_switch(
        stop(svc, docker),
        || {
            capture(&before, files, binary, home)?;
            ensure!(
                (agent && !running) || before.join("arivo.sqlite").is_file(),
                crate::language::Msg("server.installer.database")
            );
            let prepared = (|| {
                retire_proof(root, &before)?;
                checksum = seal(&before, fs::symlink_metadata(root)?.uid())?;
                fs::File::open(tmp.path())?.sync_all()?;
                Ok::<_, anyhow::Error>(())
            })();
            if prepared.is_err() {
                restore_proof(root, &before)?;
            }
            prepared
        },
        resume,
    )
    .await
    .map_err(|e| crate::language::Msg("server.installer.reinstall").because(e))?;
    let result = run(command, Some(&ready)).await;
    if result.is_ok() || ready.try_exists().unwrap_or(true) {
        // Once the new panel accepts requests, a later error printing the
        // instructions is not a reason to rewind its access decisions.
        return result;
    }
    let failure = result.unwrap_err();
    let folder = tmp.keep();
    let mut recovery = Return {
        reinstall: folder
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(PENDING)?
            .into(),
        agent,
        docker,
        running,
        original,
        candidate,
        seal: checksum,
        migrated_policy: (original_policy.is_none() && !rights.is_empty())
            .then(|| crate::util::digest(format!("{rights}\n"))),
        original_policy,
        phase: Phase::Saved,
        installed: Vec::new(),
    };
    // Capture the failed installation now. Even an interruption in the
    // initial promotion or stop must not turn later edits into a baseline.
    recovery
        .check_settings(&before, files)
        .and_then(|_| recovery.record(root))
        .map_err(|e| {
            crate::language::Text {
                key: "server.reinstall.saved",
                args: serde_json::json!({"path":before.display().to_string()}),
            }
            .because(e)
        })?;
    if let Err(e) = recovery.restore(root, svc, false).await {
        if interrupted(root) {
            return Err(PENDING.because(e));
        }
        return Err(e);
    }
    Err(crate::language::Msg("server.reinstall.restored").because(failure))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn recovery_marker_survives_interrupted_promotion_and_protects_the_old_service()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let stage = root.join("reinstall-sample");
        let before = stage.join("before");
        let home = root.join("home");
        let binary = root.join("arivo");
        let unit = root.join("unit");
        let paths = [unit.to_str().unwrap()];
        fs::create_dir(&stage)?;
        fs::create_dir(&home)?;
        write_atomic(&binary, b"program B", 0o755)?;
        write_atomic(&unit, b"service B", 0o644)?;
        fs::write(home.join("arivo.sqlite"), b"db B")?;
        capture(&before, &paths, &binary, &home)?;
        let prior = root.join("previous");
        fs::create_dir(&prior)?;
        let proof = prior.join("compatibility.json");
        write_atomic(&proof, b"previous A", 0o600)?;
        retire_proof(root, &before)?;
        let mut recovery = Return {
            reinstall: "reinstall-sample".into(),
            agent: false,
            docker: false,
            running: true,
            original: file_digest(&binary)?,
            candidate: crate::util::digest("program C"),
            migrated_policy: Some(crate::util::digest("defaults\n")),
            original_policy: None,
            seal: seal(&before, root.metadata()?.uid())?,
            phase: Phase::Saved,
            installed: Vec::new(),
        };
        write_atomic(&binary, b"program C", 0o755)?;
        write_atomic(&unit, b"service C", 0o644)?;
        fs::write(home.join("arivo.sqlite"), b"db C")?;
        recovery.check_settings(&before, &paths)?;
        recovery.record(root)?;
        write_atomic(&unit, "administrator edit before promoting", 0o644)?;
        let mut first: Return = serde_json::from_slice(&fs::read(root.join(switching::FILE))?)?;
        assert!(first.check_settings(&before, &paths).is_err());
        write_atomic(&unit, b"service C", 0o644)?;
        assert!(switching::guard(root).is_err());
        assert_eq!(status(root)?["rollback_reason"], PENDING.english());
        assert_eq!(status(root)?["rollback_reason_key"], PENDING.0);
        assert!(switching::finish(root, &binary).is_err());
        assert!(!proof.exists());
        let guard = root.join("arivo.service.d");
        service_guard(&guard, true)?;
        service_guard(&guard, true)?;
        let file = guard.join("99-arivo-reinstall.conf");
        assert_eq!(fs::read_to_string(&file)?, GUARD);
        assert!(
            recovery
                .restore(root, "arivo-agent.service", true)
                .await
                .is_err()
        );
        if !crate::install::root() {
            assert!(resume().await.is_err());
        }
        let saved = recovery.snapshot(root)?;
        assert_eq!(saved, root.join("update-recovery"));
        let mut resumed: Return = serde_json::from_slice(&fs::read(root.join(switching::FILE))?)?;
        assert_eq!(resumed.snapshot(root)?, saved);
        resumed.check_settings(&saved, &paths)?;
        resumed.phase = Phase::Writing;
        resumed.record(root)?;
        write_atomic(&unit, "administrator edit", 0o644)?;
        assert!(resumed.check_settings(&saved, &paths).is_err());
        write_atomic(&unit, "service C", 0o644)?;
        resumed.check_settings(&saved, &paths)?;
        let policy = root.join("permissions.json");
        write_atomic(&policy, "administrator updated", 0o600)?;
        assert!(resumed.policy_guard(&policy).is_err());
        assert_eq!(fs::read_to_string(&policy)?, "administrator updated");
        fs::write(&policy, "defaults\n")?;
        drop(resumed.policy_guard(&policy)?);
        assert!(!policy.exists());
        write_atomic(&policy, b"schema 3", 0o600)?;
        resumed.original_policy = policy_fingerprint(&policy)?;
        write_atomic(&policy, b"schema 4", 0o600)?;
        assert!(resumed.policy_guard(&policy).is_err());
        assert_eq!(fs::read(&policy)?, b"schema 4");
        write_atomic(&policy, b"schema 3", 0o600)?;
        drop(resumed.policy_guard(&policy)?);
        assert_eq!(fs::read(&policy)?, b"schema 3");
        write_atomic(&saved.join("system-0"), "wrong", 0o644)?;
        assert!(resumed.snapshot(root).is_err());
        write_atomic(&saved.join("system-0"), "service B", 0o644)?;
        assert_eq!(resumed.snapshot(root)?, saved);
        restore_proof(root, &saved)?;
        restore_proof(root, &saved)?;
        assert_eq!(fs::read(&proof)?, b"previous A");
        // A failed atomic replacement of a unit cannot publish B's binary.
        fs::remove_file(&unit)?;
        fs::create_dir(&unit)?;
        assert!(put_back(&saved, &paths, &binary, &home).is_err());
        assert_eq!(fs::read(&binary)?, b"program C");
        assert_eq!(fs::read(home.join("arivo.sqlite"))?, b"db B");
        assert!(file.is_file() && switching::guard(root).is_err());
        fs::remove_dir(&unit)?;
        put_back(&resumed.snapshot(root)?, &paths, &binary, &home)?;
        resumed.check_settings(&saved, &paths)?;
        assert_eq!(fs::read(&binary)?, b"program B");
        assert_eq!(fs::read(&unit)?, b"service B");
        resumed.phase = Phase::Restored;
        resumed.record(root)?;
        fs::write(&file, b"unrelated configuration")?;
        assert!(service_guard(&guard, false).is_err());
        assert_eq!(fs::read(&file)?, b"unrelated configuration");
        fs::write(&file, GUARD)?;
        service_guard(&guard, false)?;
        service_guard(&guard, false)?;
        switching::clear(root)?;
        switching::guard(root)?;
        Ok(())
    }

    #[test]
    fn reinstall_restores_absence_of_old_optional_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let home = root.join("data");
        fs::create_dir(&home)?;
        let binary = root.join("bin");
        write_atomic(&binary, b"original", 0o755)?;
        let names = [
            "unit",
            "env",
            "broker",
            "socket",
            "mode",
            "runner",
            "cert.service",
            "cert.timer",
        ]
        .map(|name| root.join(name));
        for file in &names[..4] {
            write_atomic(file, "old", 0o600)?;
        }
        let paths = names.each_ref().map(|p| p.to_str().unwrap());
        let saved = root.join("before");
        capture(&saved, &paths, &binary, &home)?;
        for file in &names {
            write_atomic(file, "new", 0o600)?;
        }
        for name in ["arivo.sqlite", "agent.json"] {
            let changed = home.join(name);
            fs::write(&changed, "unexpected data")?;
            assert!(put_back(&saved, &paths, &binary, &home).is_err());
            assert_eq!(fs::read(&changed)?, b"unexpected data");
            fs::remove_file(changed)?;
        }
        put_back(&saved, &paths, &binary, &home)?;
        for file in &names[..4] {
            assert_eq!(fs::read(file)?, b"old");
        }
        assert!(names[4..].iter().all(|file| !file.exists()));
        Ok(())
    }

    #[test]
    fn unavailable_data_never_installs_the_old_binary_or_service() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let home = root.join("home");
        let binary = root.join("arivo");
        let unit = root.join("arivo.service");
        let files = [unit.to_str().unwrap()];
        fs::create_dir(&home)?;
        write_atomic(&binary, "B", 0o755)?;
        write_atomic(&unit, "service B", 0o644)?;
        fs::write(home.join("arivo.sqlite"), "db B")?;
        let saved = root.join("update-recovery");
        capture(&saved, &files, &binary, &home)?;
        write_atomic(&binary, "C", 0o755)?;
        write_atomic(&unit, "service C", 0o644)?;
        fs::write(home.join("arivo.sqlite"), "db C")?;
        fs::rename(&home, root.join("offline"))?;
        assert!(put_back(&saved, &files, &binary, &home).is_err());
        assert_eq!(fs::read(&binary)?, b"C");
        assert_eq!(fs::read(&unit)?, b"service C");
        assert_eq!(fs::read(saved.join("arivo.sqlite"))?, b"db B");
        Ok(())
    }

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
        assert_eq!(check_target(&prior, Some(VERSION))?.0, VERSION);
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
