//! Materialize into fresh Docker volumes only after isolated recovery, then
//! register a normal, private Arivo deployment under the destination lock.
use super::{super::*, Source};
use crate::deploy::Config;
use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use uuid::Uuid;

// The comparison covers file data, permissions, numeric owners, directory
// entries and link text. Never follow a symlink supplied by a workload.
pub(in crate::backups) fn tree(root: &Path) -> Result<Vec<u8>> {
    crate::uninstall::check_tree(root)?;
    let mut hash = Sha256::new();
    let mut waiting = vec![root.to_owned()];
    let mut remaining = 1_000_000usize;
    while let Some(path) = waiting.pop() {
        let meta = fs::symlink_metadata(&path)?;
        let name = path.strip_prefix(root)?.as_os_str().as_bytes();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name);
        hash.update(meta.mode().to_le_bytes());
        hash.update(meta.uid().to_le_bytes());
        hash.update(meta.gid().to_le_bytes());
        if meta.is_dir() {
            let mut children = Vec::new();
            for entry in fs::read_dir(path)? {
                remaining = remaining
                    .checked_sub(1)
                    .context("Слишком много файлов тома")?;
                children.push(entry?.path());
            }
            children.sort_unstable();
            waiting.extend(children);
        } else if meta.is_symlink() {
            let target = fs::read_link(path)?;
            let target = target.as_os_str().as_bytes();
            hash.update((target.len() as u64).to_le_bytes());
            hash.update(target);
        } else {
            ensure!(meta.is_file(), "Обнаружено устройство, сокет или канал");
            hash.update(meta.len().to_le_bytes());
            let mut input = fs::File::open(path)?;
            ensure!(
                std::io::copy(&mut input, &mut hash)? == meta.len(),
                "Размер файла изменился"
            );
        }
    }
    Ok(hash.finalize().to_vec())
}

#[derive(Serialize)]
struct Created {
    name: String,
    stamp: String,
}

async fn copy(staging: &Path, key: &str, name: &str, created: &mut Vec<Created>) -> Result<()> {
    ident(name)?;
    let path = staging.join("volumes").join(name);
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_dir(),
        "Проверьте папку тома в копии"
    );
    let volume = format!("{key}_{name}");
    let marker = Uuid::new_v4().simple().to_string();
    data::docker(&[
        "volume",
        "create",
        "--driver",
        "local",
        "--label",
        &format!("com.docker.compose.project={key}"),
        "--label",
        &format!("com.docker.compose.volume={name}"),
        "--label",
        &format!("io.arivo.migration={marker}"),
        &volume,
    ])
    .await?;
    let record = crate::versions::inspect("volume", &volume).await?;
    let (stamp, target) = crate::uninstall::volume_identity(&record, key, &volume)?;
    ensure!(
        record["Labels"]["io.arivo.migration"] == marker
            && target.canonicalize()? == target
            && fs::read_dir(&target)?.next().is_none(),
        "Новый том уже занят"
    );
    crate::uninstall::check_tree(&target)?;
    data::assert_stopped(&volume).await?;
    created.push(Created {
        name: volume.clone(),
        stamp: stamp.clone(),
    });
    output(
        program("/usr/bin/cp")
            .args(["--archive", "--one-file-system", "--"])
            .arg(path.join("."))
            .arg(&target),
        3600,
        1024,
    )
    .await
    .context("Не удалось вернуть содержимое тома")?;
    let equal =
        tokio::task::spawn_blocking(move || Ok::<_, anyhow::Error>(tree(&path)? == tree(&target)?))
            .await??;
    ensure!(
        equal && crate::uninstall::volume_stamp(key, &volume).await?.0 == stamp,
        "Данные нового тома не совпадают с проверенной копией"
    );
    data::assert_stopped(&volume).await
}

async fn discard(key: &str, created: &[Created]) -> Result<()> {
    for record in created {
        let (stamp, _) = crate::uninstall::volume_stamp(key, &record.name).await?;
        ensure!(
            stamp == record.stamp,
            "Том заменён. Нужно проверить его вручную"
        );
        data::assert_stopped(&record.name).await?;
        data::docker(&["volume", "rm", &record.name]).await?;
    }
    Ok(())
}

pub(super) struct Prepared {
    pub cfg: Config,
    pub pins: crate::versions::Reviewed,
    pub checks: Value,
}

pub(super) async fn check(dir: &Path, info: &Source, row: &Snapshot) -> Result<Prepared> {
    let (item, _, images) =
        recovery::model(dir, row).context("Проверьте описание приложения в копии")?;
    let source = regular(dir, "source.yaml", 512 * 1024)?;
    info.validate_payload(&item, &source, &images)?;
    let cfg = info.request.private_config(&item.config, &source)?;
    let checks = recovery::verify(dir, row, false)
        .await
        .context("Пробная копия не прошла проверку служб, данных или HTTP")?;
    Ok(Prepared {
        cfg,
        pins: crate::versions::Reviewed {
            hash: digest(source),
            images,
        },
        checks,
    })
}

// A target process can commit new work before its neighbour is healthy. Mark
// the boundary on disk before handing control to the runtime, even if the
// broker or panel exits without returning a result.
fn begin_launch(root: &Path, info: &Source, release: &str, volumes: &[Created]) -> Result<PathBuf> {
    let id = &info.request.target;
    let dir = runtime::state_dir(root, id);
    let path = dir.join(super::PENDING);
    ensure!(!path.try_exists()?, "Требуется сверка предыдущего переноса");
    let row = json!({"id":id,"source":info.request.id,"release":release,"created":now(),"volumes":volumes});
    write_atomic(&path, serde_json::to_vec(&row)?, 0o600)?;
    Ok(path)
}

async fn activation_failure(
    pending: Option<&Path>,
    reason: &str,
    compensate: impl Future<Output = Result<bool>>,
) -> Result<Value> {
    if pending.is_some() {
        return Ok(json!({"committed":false,"requires_review":true}));
    }
    let clean = compensate.await?;
    Ok(json!({"committed":false,"before_start":true,"clean":clean,"reason":reason}))
}

// Only a definite failure before the launch boundary permits compensation.
pub(super) async fn activate(
    root: &Path,
    info: &Source,
    stage: &Path,
    prepared: Prepared,
) -> Result<Value> {
    let key = prepared.cfg.runtime();
    let mut created = Vec::new();
    let mut staged = None;
    let mut pending = None;
    let mut failed = "Параметры нового сервера изменились";
    let result: Result<Deployment> = async {
        super::model::ensure_empty(root, info).await?;
        failed = "Не удалось подготовить проверенные образы";
        let item = runtime::stage_received(root, prepared.cfg, &prepared.pins).await?;
        staged = Some(item.clone());
        failed = "Не удалось скопировать и сверить новые тома";
        for name in info.volumes.keys() {
            copy(stage, &key, name, &mut created).await?;
        }
        failed = "Рабочий запуск на новом сервере не прошёл проверку";
        let release = item.runtime.release.clone();
        runtime::launch_received(root, item, || {
            pending = Some(begin_launch(root, info, &release, &created)?);
            Ok(())
        })
        .await
    }
    .await;
    if let Ok(item) = result {
        let marker = pending.as_ref().context("Нет подтверждения запуска")?;
        fs::remove_file(marker)?;
        fs::File::open(runtime::state_dir(root, &item.config.id()))?.sync_all()?;
        return Ok(
            json!({"committed":true,"id":item.config.id(),"release":item.runtime.release,
            "checks":prepared.checks,"bind":info.local_port}),
        );
    }
    activation_failure(pending.as_deref(), failed, async {
        let mut clean = discard(&key, &created).await.is_ok();
        if let Some(item) = staged {
            let tags = crate::containers::release_images(
                &runtime::control_dir(root, &item),
                &key,
                &item.runtime.release,
            )?;
            clean &= crate::containers::remove_release_tags(&tags).await.is_ok();
        }
        Ok(clean)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_checks_cover_link_text_permissions_and_file_contents() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir()?;
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        for base in [&a, &b] {
            fs::create_dir(base)?;
            fs::write(base.join("data"), b"aaaa")?;
            symlink("/nonexistent", base.join("link"))?;
        }
        assert_eq!(tree(&a)?, tree(&b)?);
        fs::write(b.join("data"), b"bbbb")?;
        assert_ne!(tree(&a)?, tree(&b)?);
        fs::write(b.join("data"), b"aaaa")?;
        let mode = fs::metadata(b.join("data"))?.mode();
        fs::set_permissions(b.join("data"), fs::Permissions::from_mode(mode ^ 0o100))?;
        assert_ne!(tree(&a)?, tree(&b)?);
        fs::set_permissions(b.join("data"), fs::Permissions::from_mode(mode))?;
        fs::remove_file(b.join("link"))?;
        symlink("/unrelated", b.join("link"))?;
        assert_ne!(tree(&a)?, tree(&b)?);
        let _sock = std::os::unix::net::UnixListener::bind(b.join("sock"))?;
        assert!(tree(&b).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_destination_creation_cancels_without_overwrite_or_removal() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let id = "store:prod";
        let dir = runtime::state_dir(root, id);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("active.json"), "must stay unchanged")?;
        let mut meta: Source = serde_json::from_value(json!({
            "request":{"id":id,"target":id,"bind":0,"moving":true,"protected":true},"running":true,"arch":std::env::consts::ARCH,"docker":"27.0.0",
            "compose":"2.32.0","restic":"0.16.4","version":"1.0","service":"web","template":"",
            "vars":[],"domains":[],"original_ports":[],"publish":0,"port":8080,"local_port":0,"health":"",
            "git":false,"registries":0,"volumes":{"data":1024},"bytes":1024,"free":999999999u64,
            "databases":0,"release":"a".repeat(32),"identity":"b".repeat(64),"stamp":"c".repeat(64),"archive_hash":"d".repeat(64),
            "images":{"web":{"id":format!("sha256:{}","e".repeat(64)),"fetch":"","bytes":2048}}
        }))?;
        let cfg: Config = serde_json::from_value(
            json!({"project":"store","instance":"prod","service":"web","source":"app.yaml","method":"compose"}),
        )?;
        let pins = crate::versions::Reviewed {
            hash: "00".repeat(32),
            images: BTreeMap::new(),
        };
        let result = activate(
            root,
            &meta,
            root,
            Prepared {
                cfg,
                pins,
                checks: Value::Null,
            },
        )
        .await?;
        assert_eq!(result["committed"], false);
        assert_eq!(result["clean"], true);
        assert_eq!(result["before_start"], true);
        let release = "a".repeat(32);
        let volume = root.join("fixture-volume");
        fs::create_dir(&volume)?;
        let mounted = Created {
            name: format!("{}_data", runtime::workload_id(id)),
            stamp: "b".repeat(64),
        };
        let pending = begin_launch(root, &meta, &release, &[mounted])?;
        // Simulate a queue consumer acknowledging a write just before a
        // neighbour fails health and the containers disappear.
        fs::write(volume.join("accepted"), "do-not-discard")?;
        let failure = activation_failure(Some(&pending), "health", async {
            fs::remove_dir_all(&volume)?;
            Ok(true)
        })
        .await?;
        assert!(failure["requires_review"] == true && failure.get("before_start").is_none());
        assert_eq!(
            fs::read_to_string(volume.join("accepted"))?,
            "do-not-discard"
        );
        let saved: Value = serde_json::from_slice(&fs::read(pending)?)?;
        assert_eq!(saved["release"], release);
        assert_eq!(saved["volumes"][0]["stamp"], "b".repeat(64));
        assert!(begin_launch(root, &meta, &release, &[]).is_err());
        assert_eq!(
            fs::read_to_string(dir.join("active.json"))?,
            "must stay unchanged"
        );
        meta.arch = "other".into();
        assert!(
            super::super::model::destination(root, &meta, true)
                .await
                .is_err()
        );
        Ok(())
    }
}
