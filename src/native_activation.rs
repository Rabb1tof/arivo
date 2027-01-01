//! Crash boundary between writing a persistent systemd unit and committing
//! its release. The receipt is as private as active.json and never leaves the
//! executor. No recovery path starts, stops or republishes a service.
use super::*;
use serde::{Deserialize, Serialize};

pub(crate) const PENDING: &str = "native-switch.json";

#[derive(Serialize, Deserialize)]
struct Intent {
    candidate: Deployment,
    unit: String,
    command: String,
    prior: Option<String>,
}

fn read(dir: &Path) -> Result<Intent> {
    let intent: Intent =
        serde_json::from_slice(&read_limited(&dir.join(PENDING), 2 * 1024 * 1024)?)?;
    let item = &intent.candidate;
    ensure!(
        item.config.method == Method::Systemd
            && item.runtime.release.len() == 32
            && item.runtime.release.bytes().all(|c| c.is_ascii_hexdigit())
            && dir.file_name().and_then(|v| v.to_str()) == Some(&item.config.runtime()),
        crate::language::Msg("server.installer.owner")
    );
    Ok(intent)
}

pub(super) fn begin(
    root: &Path,
    item: &Deployment,
    path: &Path,
    unit: &str,
    command: &str,
) -> Result<()> {
    let dir = state_dir(root, &item.config.id());
    ensure!(
        !dir.join(PENDING).try_exists()?,
        crate::language::Msg("server.installer.check_unit")
    );
    let prior = path
        .try_exists()?
        .then(|| read_limited(path, 128 * 1024))
        .transpose()?
        .map(String::from_utf8)
        .transpose()?;
    ensure!(
        prior.as_ref().is_none_or(|s| s.starts_with(HEADER)),
        crate::language::Msg("server.installer.foreign_service")
    );
    let mut candidate = item.clone();
    candidate.runtime.running = false;
    candidate.runtime.publication_pending = true;
    write_atomic(
        &dir.join(PENDING),
        serde_json::to_vec(&Intent {
            candidate,
            unit: digest(unit),
            command: digest(command),
            prior,
        })?,
        0o600,
    )
}

fn clear(dir: &Path) -> Result<()> {
    fs::remove_file(dir.join(PENDING))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub(super) fn committed(root: &Path, item: &Deployment) -> Result<()> {
    if item.config.method == Method::Systemd {
        clear(&state_dir(root, &item.config.id()))?;
    }
    Ok(())
}

/// Called only after systemctl confirmed disable --now. If the previous
/// release was intentionally stopped, its file must still name that release.
pub(super) async fn cancel(root: &Path, item: &Deployment) -> Result<()> {
    if item.config.method != Method::Systemd {
        return Ok(());
    }
    let dir = state_dir(root, &item.config.id());
    if !dir.join(PENDING).try_exists()? {
        return Ok(());
    }
    let intent = read(&dir)?;
    ensure!(
        intent.candidate.runtime.release == item.runtime.release,
        crate::language::Msg("server.installer.release")
    );
    let path = unit_file(item);
    if path.try_exists()? {
        let current = read_limited(&path, 128 * 1024)?;
        if digest(&current) == intent.unit {
            if let Some(prior) = intent.prior {
                write_atomic(&path, prior, 0o644)?;
            } else {
                fs::remove_file(path)?;
            }
            output(program("/usr/bin/systemctl").arg("daemon-reload"), 25, 8192).await?;
        } else {
            ensure!(
                intent
                    .prior
                    .as_ref()
                    .is_some_and(|s| s.as_bytes() == current),
                crate::language::Msg("server.installer.unit_changed")
            );
        }
    }
    clear(&dir)
}

pub(crate) fn selected(unit: &str, key: &str) -> Result<String> {
    ensure!(
        unit.starts_with(HEADER),
        crate::language::Msg("server.installer.unit_file")
    );
    let mut scripts = unit
        .lines()
        .filter_map(|line| line.strip_prefix("ExecStart="));
    let release = scripts
        .next()
        .and_then(|cmd| cmd.strip_prefix(&format!("/bin/sh {APPS}/{key}/")))
        .and_then(|script| script.strip_suffix(".sh"))
        .ok_or(crate::language::Msg("server.installer.command"))?;
    ensure!(
        scripts.next().is_none()
            && release.len() == 32
            && release.bytes().all(|c| c.is_ascii_hexdigit()),
        crate::language::Msg("server.installer.unit_release")
    );
    Ok(release.into())
}

pub(super) fn observed(report: &str, unit: &Path, key: &str, release: &str) -> Result<bool> {
    let field = |key| {
        report
            .lines()
            .filter_map(|s| s.split_once('='))
            .find_map(|(name, value)| (key == name).then_some(value))
    };
    let script = format!("argv[]=/bin/sh {APPS}/{key}/{release}.sh ;");
    let pid: u32 = field("MainPID")
        .ok_or(crate::language::Msg("server.installer.process"))?
        .parse()?;
    ensure!(
        field("FragmentPath") == unit.to_str()
            && field("LoadState") == Some("loaded")
            && field("NeedDaemonReload") == Some("no")
            && field("DropInPaths").is_none_or(str::is_empty)
            && matches!(field("UnitFileState"), Some("enabled" | "disabled"))
            && field("ExecStart").is_some_and(|s| s.contains(&script)),
        crate::language::Msg("server.installer.unit_command")
    );
    match (field("ActiveState"), pid) {
        (Some("active"), 1..) => Ok(true),
        (Some("inactive" | "failed"), 0) => Ok(false),
        _ => bail!(crate::language::Msg("server.installer.unit_state")),
    }
}

async fn reconcile(
    root: &Path,
    dir: &Path,
    units: &Path,
    apps: &Path,
    probe: impl AsyncFn(&str) -> Result<String>,
) -> Result<()> {
    let intent = read(dir)?;
    let mut candidate = intent.candidate;
    let key = candidate.config.runtime();
    let id = candidate.config.id();
    let name = native_unit(&candidate);
    let path = units.join(&name);
    let current = dir
        .join("active.json")
        .try_exists()?
        .then(|| active(root, &id))
        .transpose()?;
    if !path.try_exists()? && intent.prior.is_none() && current.is_none() {
        // The first unit was never installed. There is no previous release.
        return clear(dir);
    }
    let check = async {
        let contents = String::from_utf8(read_limited(&path, 128 * 1024)?)?;
        let release = selected(&contents, &key)?;
        let running = observed(&probe(&name).await?, &path, &key, &release)?;
        if digest(&contents) == intent.unit && release == candidate.runtime.release {
            ensure!(
                digest(read_limited(
                    &apps.join(&key).join(format!("{release}.sh")),
                    8192
                )?) == intent.command,
                crate::language::Msg("server.installer.unit_script")
            );
            Ok::<_, anyhow::Error>((true, running))
        } else {
            ensure!(
                intent.prior.as_ref() == Some(&contents)
                    && current
                        .as_ref()
                        .is_some_and(|old| old.runtime.release == release),
                crate::language::Msg("server.installer.unit_mismatch")
            );
            Ok((false, running))
        }
    }
    .await;
    match check {
        Ok((true, running)) => {
            if !current.as_ref().is_some_and(|old| {
                old.runtime.release == candidate.runtime.release
                    && old.runtime.running
                    && !old.runtime.publication_pending
            }) {
                if let Some(old) = &current
                    && old.runtime.release != candidate.runtime.release
                {
                    candidate.runtime.previous = Some(old.runtime.release.clone());
                }
                candidate.runtime.running = running;
                candidate.runtime.changed = now();
                // Only an explicit Start/Restart may republish this release.
                save(root, &candidate)?;
            }
        }
        Ok((false, _)) => {}
        Err(error) => {
            let mut item = current.unwrap_or(candidate);
            if !item.runtime.publication_pending || !dir.join("active.json").try_exists()? {
                item.runtime.publication_pending = true;
                save(root, &item)?;
            }
            return Err(error);
        }
    }
    clear(dir)
}

pub(super) async fn reconcile_one(root: &Path, dir: &Path) -> Result<()> {
    if dir.join(PENDING).try_exists()? {
        reconcile(root, dir, Path::new("/etc/systemd/system"), Path::new(APPS), async |name| {
            let result = output(program("/usr/bin/systemctl").args([
                "show","--no-pager","--property=FragmentPath,LoadState,NeedDaemonReload,ActiveState,MainPID,UnitFileState,DropInPaths,ExecStart",
                "--", name
            ]), 10, 32768).await?;
            Ok(String::from_utf8(result)?)
        })
            .await.map_err(|e| crate::language::Msg("server.installer.interrupted").because(e))?;
    }
    Ok(())
}

fn check_existing(root: &Path, dir: &Path, units: &Path) -> Result<()> {
    let path = dir.join("active.json");
    if !path.try_exists()? {
        return Ok(());
    }
    let mut current: Deployment = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)?;
    if current.config.method != Method::Systemd || current.runtime.publication_pending {
        return Ok(());
    }
    let key = current.config.runtime();
    ensure!(
        dir.file_name().and_then(|v| v.to_str()) == Some(&key)
            && current.runtime.release.len() == 32
            && current
                .runtime
                .release
                .bytes()
                .all(|c| c.is_ascii_hexdigit()),
        crate::language::Msg("server.installer.record")
    );
    let unit = units.join(native_unit(&current));
    let matches = read_limited(&unit, 128 * 1024)
        .and_then(|bytes| selected(std::str::from_utf8(&bytes)?, &key))
        .is_ok_and(|release| release == current.runtime.release);
    if !matches {
        // Old releases have no switch receipt. Keep the saved manifest and
        // signal uncertainty, never guess a replacement from the unit alone.
        current.runtime.publication_pending = true;
        save(root, &current)?;
    }
    Ok(())
}

pub(crate) async fn recover(root: &Path) -> Result<()> {
    let base = root.join("instances");
    if !base.try_exists()? {
        return Ok(());
    }
    let _guard = lock_raw(root)?;
    for folder in fs::read_dir(base)? {
        let folder = folder?;
        if !folder.file_type()?.is_dir() {
            continue;
        }
        let dir = folder.path();
        let checked = if dir.join(PENDING).try_exists()? {
            reconcile_one(root, &dir).await
        } else {
            #[cfg(test)]
            let units = root.join("system");
            #[cfg(not(test))]
            let units = PathBuf::from("/etc/systemd/system");
            check_existing(root, &dir, &units)
        };
        if let Err(error) = checked {
            eprintln!("Arivo: {error}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::Runtime;

    #[tokio::test]
    async fn unfinished_unit_reconciles_loaded_command_including_enabled_inactive_units()
    -> Result<()> {
        for running in [true, false] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path();
            let units = root.join("system");
            let apps = root.join("apps");
            let old = Deployment {
                config: serde_json::from_value(
                    json!({"project":"svc","instance":"prod","method":"systemd","source":"app"}),
                )?,
                runtime: Runtime {
                    release: "a".repeat(32),
                    ..Default::default()
                },
            };
            let id = old.config.id();
            let key = old.config.runtime();
            let mut next = old.clone();
            next.runtime.release = "b".repeat(32);
            let dir = state_dir(root, &id);
            let path = units.join(native_unit(&old));
            fs::create_dir_all(control_dir(root, &old))?;
            fs::create_dir_all(control_dir(root, &next))?;
            fs::create_dir_all(&units)?;
            fs::create_dir_all(apps.join(&key))?;
            save(root, &old)?;
            let script = format!("{APPS}/{key}/{}.sh", next.runtime.release);
            let command = "exec ./app";
            fs::write(
                apps.join(&key).join(format!("{}.sh", next.runtime.release)),
                command,
            )?;
            let unit = format!("{HEADER}[Service]\nExecStart=/bin/sh {script}\n");
            let old_unit = unit.replace(&next.runtime.release, &old.runtime.release);
            fs::write(&path, old_unit)?;
            begin(root, &next, &path, &unit, command)?;
            fs::write(&path, &unit)?;
            assert_eq!(active(root, &id)?.runtime.release, old.runtime.release);
            let report = format!(
                "FragmentPath={}\nLoadState=loaded\nNeedDaemonReload=no\nActiveState={}\nMainPID={}\nUnitFileState=enabled\nDropInPaths=\nExecStart={{ path=/bin/sh ; argv[]=/bin/sh {script} ; }}\n",
                path.display(),
                if running { "active" } else { "inactive" },
                if running { 100 } else { 0 }
            );
            let wrong = report.replace(&next.runtime.release, &old.runtime.release);
            assert!(
                reconcile(root, &dir, &units, &apps, async |_| Ok(wrong.clone()))
                    .await
                    .is_err()
            );
            assert!(dir.join(PENDING).is_file() && active(root, &id)?.runtime.publication_pending);
            assert_eq!(active(root, &id)?.runtime.release, old.runtime.release);
            reconcile(root, &dir, &units, &apps, async |_| Ok(report.clone())).await?;
            let current = active(root, &id)?;
            assert_eq!(current.runtime.release, next.runtime.release);
            assert_eq!(current.runtime.previous, Some(old.runtime.release));
            assert_eq!(current.runtime.running, running);
            assert!(current.runtime.publication_pending && !dir.join(PENDING).exists());
            recover(root).await?;
            assert_eq!(active(root, &id)?.fingerprint()?, current.fingerprint()?);
            // Legacy installations could have switched the unit without a
            // write-ahead receipt. Keep the known manifest, flag uncertainty.
            let mut legacy = current.clone();
            legacy.runtime.release = "a".repeat(32);
            legacy.runtime.previous = None;
            legacy.runtime.publication_pending = false;
            save(root, &legacy)?;
            recover(root).await?;
            let protected = active(root, &id)?;
            assert_eq!(protected.runtime.release, legacy.runtime.release);
            assert!(protected.runtime.publication_pending);
        }
        Ok(())
    }
}
