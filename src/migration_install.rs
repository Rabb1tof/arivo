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
                    .ok_or(crate::language::Msg("server.backup.file_count"))?;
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
            ensure!(
                meta.is_file(),
                crate::language::Msg("server.backup.special")
            );
            hash.update(meta.len().to_le_bytes());
            let mut input = fs::File::open(path)?;
            ensure!(
                std::io::copy(&mut input, &mut hash)? == meta.len(),
                crate::language::Msg("server.backup.file_size")
            );
        }
    }
    Ok(hash.finalize().to_vec())
}

#[derive(Serialize)]
struct Created {
    name: String,
    marker: String,
    stamp: Option<String>,
}

// A durable exclusion from ordinary deployment, removal and cleanup. Store
// the intent and marker before Docker can allocate a volume, then its actual
// identity before the first byte is copied. A crash never implies emptiness.
#[derive(Serialize)]
struct Pending {
    #[serde(skip)]
    path: PathBuf,
    id: String,
    source: String,
    release: String,
    created: i64,
    phase: &'static str,
    volumes: Vec<Created>,
}

impl Pending {
    fn reserve(root: &Path, info: &Source, release: &str) -> Result<Self> {
        let id = &info.request.target;
        let path = runtime::state_dir(root, id).join(super::PENDING);
        ensure!(
            !path.try_exists()?,
            crate::language::Msg("server.backup.previous")
        );
        let pending = Self {
            path,
            id: id.clone(),
            source: info.request.id.clone(),
            release: release.into(),
            created: now(),
            phase: "copying",
            volumes: Vec::new(),
        };
        pending.save()?;
        Ok(pending)
    }

    fn save(&self) -> Result<()> {
        write_atomic(&self.path, serde_json::to_vec(self)?, 0o600)
    }

    fn intent(&mut self, name: &str) -> Result<String> {
        let marker = Uuid::new_v4().simple().to_string();
        self.volumes.push(Created {
            name: name.into(),
            marker: marker.clone(),
            stamp: None,
        });
        self.save()?;
        Ok(marker)
    }

    fn identify(&mut self, stamp: &str) -> Result<()> {
        let entry = self
            .volumes
            .last_mut()
            .ok_or(crate::language::Msg("server.backup.volume_record"))?;
        entry.stamp = Some(stamp.into());
        self.save()
    }

    fn launching(&mut self) -> Result<()> {
        ensure!(
            self.volumes.iter().all(|v| v.stamp.is_some()),
            crate::language::Msg("server.backup.unverified_volumes")
        );
        self.phase = "launching";
        self.save()
    }

    fn retire(&self) -> Result<()> {
        ensure!(
            runtime::read_limited(&self.path, 128 * 1024)? == serde_json::to_vec(self)?,
            crate::language::Msg("server.backup.receipt")
        );
        fs::remove_file(&self.path)?;
        fs::File::open(
            self.path
                .parent()
                .ok_or(crate::language::Msg("server.backup.instance_directory"))?,
        )?
        .sync_all()?;
        Ok(())
    }
}

async fn copy(staging: &Path, key: &str, name: &str, pending: &mut Pending) -> Result<()> {
    ident(name)?;
    let path = staging.join("volumes").join(name);
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_dir(),
        crate::language::Msg("server.backup.volume_path")
    );
    let volume = format!("{key}_{name}");
    let marker = pending.intent(&volume)?;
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
        crate::language::Msg("server.backup.new_volume")
    );
    crate::uninstall::check_tree(&target)?;
    data::assert_stopped(&volume).await?;
    pending.identify(&stamp)?;
    output(
        program("/usr/bin/cp")
            .args(["--archive", "--one-file-system", "--"])
            .arg(path.join("."))
            .arg(&target),
        3600,
        1024,
    )
    .await
    .map_err(|e| crate::language::Msg("server.backup.restore_volume").because(e))?;
    let equal =
        tokio::task::spawn_blocking(move || Ok::<_, anyhow::Error>(tree(&path)? == tree(&target)?))
            .await??;
    ensure!(
        equal && crate::uninstall::volume_stamp(key, &volume).await?.0 == stamp,
        crate::language::Msg("server.backup.volume_data")
    );
    data::assert_stopped(&volume).await
}

async fn discard(key: &str, created: &[Created]) -> Result<()> {
    ensure!(
        created.iter().all(|record| record.stamp.is_some()),
        crate::language::Msg("server.backup.volume_pending")
    );
    for record in created {
        let (stamp, _) = crate::uninstall::volume_stamp(key, &record.name).await?;
        ensure!(
            record.stamp.as_ref() == Some(&stamp),
            crate::language::Msg("server.backup.volume_manual")
        );
        data::assert_stopped(&record.name).await?;
        data::docker(&["volume", "rm", &record.name]).await?;
    }
    Ok(())
}

pub(super) struct Prepared {
    pub cfg: Config,
    pub pins: crate::versions::Reviewed,
    pub manifests: BTreeMap<String, String>,
    pub checks: Value,
}

fn from_snapshot(dir: &Path, info: &Source, row: &Snapshot) -> Result<Prepared> {
    let (item, _, images) = recovery::model(dir, row)
        .map_err(|e| crate::language::Msg("server.backup.application").because(e))?;
    let source = regular(dir, "source.yaml", 512 * 1024)?;
    let manifests = info.validate_payload(&item, &source, &images)?;
    let cfg = info.request.private_config(&item.config, &source)?;
    Ok(Prepared {
        cfg,
        manifests,
        pins: crate::versions::Reviewed {
            hash: digest(source),
            images,
        },
        checks: Value::Null,
    })
}

pub(super) async fn check(dir: &Path, info: &Source, row: &Snapshot) -> Result<Prepared> {
    let mut prepared = from_snapshot(dir, info, row)?;
    prepared.checks = recovery::verify(dir, row, false)
        .await
        .map_err(|e| crate::language::Msg("server.backup.trial_failed").because(e))?;
    Ok(prepared)
}

fn apply_manifests(
    root: &Path,
    item: &mut Deployment,
    pins: &crate::versions::Reviewed,
    manifests: BTreeMap<String, String>,
) -> Result<()> {
    if !manifests.is_empty() {
        let (source, plan, installed) = data::frozen(root, item)?;
        ensure!(
            digest(&source) == pins.hash && installed == pins.images,
            crate::language::Msg("server.backup.images_changed")
        );
        item.runtime.registry_manifests = manifests;
        ensure!(
            super::model::registry_manifests(item, &plan, &installed)?
                == item.runtime.registry_manifests,
            crate::language::Msg("server.backup.sources_changed")
        );
    }
    Ok(())
}

async fn activation_failure(
    pending: Option<&Pending>,
    started: bool,
    reason: Msg,
    compensate: impl Future<Output = Result<()>>,
) -> Result<Value> {
    if started {
        return Ok(json!({"committed":false,"requires_review":true}));
    }
    let clean = compensate.await.is_ok() && pending.is_none_or(|p| p.retire().is_ok());
    Ok(
        json!({"committed":false,"before_start":true,"clean":clean,"reason":reason.english(),"labels":{"reason":reason.presentation()}}),
    )
}

// Only a definite failure before the launch boundary permits compensation.
pub(super) async fn activate(
    root: &Path,
    info: &Source,
    stage: &Path,
    prepared: Prepared,
) -> Result<Value> {
    let key = prepared.cfg.runtime();
    let mut staged = None;
    let mut pending = None;
    let mut started = false;
    let mut failed = Msg("server.transfer.target_changed");
    let result: Result<Deployment> = async {
        super::model::ensure_empty(root, info).await?;
        failed = Msg("server.transfer.images_failed");
        let mut item = runtime::stage_received(root, prepared.cfg, &prepared.pins).await?;
        staged = Some(item.clone());
        apply_manifests(root, &mut item, &prepared.pins, prepared.manifests)?;
        let release = item.runtime.release.clone();
        runtime::launch_received(root, item, async || {
            failed = Msg("server.transfer.volumes_failed");
            let record = pending.insert(Pending::reserve(root, info, &release)?);
            for name in info.volumes.keys() {
                copy(stage, &key, name, record).await?;
            }
            failed = Msg("server.transfer.launch_failed");
            // A healthy neighbour may accept writes before a failing service
            // has answered. Never compensate once launch becomes possible.
            record.launching()?;
            started = true;
            Ok(())
        })
        .await
    }
    .await;
    if let Ok(item) = result {
        let marker = pending
            .as_ref()
            .ok_or(crate::language::Msg("server.backup.launch_ack"))?;
        marker.retire()?;
        return Ok(
            json!({"committed":true,"id":item.config.id(),"release":item.runtime.release,
            "checks":prepared.checks,"bind":info.local_port}),
        );
    }
    activation_failure(pending.as_ref(), started, failed, async {
        if let Some(record) = &pending {
            discard(&key, &record.volumes).await?;
        }
        if let Some(item) = staged {
            let tags = crate::containers::release_images(
                &runtime::control_dir(root, &item),
                &key,
                &item.runtime.release,
            )?;
            crate::containers::remove_release_tags(&tags).await?;
        }
        Ok(())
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

    fn fixture() -> Result<(Source, Config)> {
        let id = "store:prod";
        let meta: Source = serde_json::from_value(json!({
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
        Ok((meta, cfg))
    }

    #[tokio::test]
    async fn copied_registry_pin_never_offers_an_older_local_tag() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        crate::runtime::lifecycle_tests::SANDBOX.scope(root.into(), async {
            let (meta, cfg) = fixture()?;
            let yaml = b"services:\n  web:\n    image: site:stable\n    pull_policy: missing\n    volumes: [data:/data]\nvolumes:\n  data: {}\n";
            let sha = |key:&str| format!("sha256:{}",key.repeat(64));
            let (old, installed, manifest)=(sha("a"),sha("b"),sha("f"));
            let app = Deployment {
                config:cfg,
                runtime:crate::deploy::Runtime{
                    release:meta.release.clone(),
                    registry_manifests:BTreeMap::from([("web".to_owned(),manifest.clone())]),
                    ..Default::default()
                }
            };
            let row = Snapshot{id:app.config.id(),release:app.runtime.release.clone(),fingerprint:app.fingerprint()?,
                volumes:vec!["data".into()],..Default::default()};
            let dir = root.join("archive");
            fs::create_dir(&dir)?;
            let pins=BTreeMap::from([("web".to_owned(),installed.clone())]);
            fs::write(dir.join("deployment.json"),serde_json::to_vec(&app)?)?;
            fs::write(dir.join("images.json"),serde_json::to_vec(&pins)?)?;
            fs::write(dir.join("source.yaml"),yaml)?;
            let mut reviewed = json!(meta);
            reviewed["request"]["target"]=json!("store:copy");
            reviewed["images"]["web"]["id"]=json!(installed);
            reviewed["registry_manifests"]=json!(app.runtime.registry_manifests);
            reviewed["archive_hash"]=json!(digest(serde_json::to_vec(&(&app.config,digest(yaml),&pins))?));
            let info:Source=serde_json::from_value(reviewed.clone())?;
            info.validate()?;
            let prepared=from_snapshot(&dir,&info,&row)?;
            for wrong in [json!({"web":sha("1")}),json!({"foreign":manifest}),json!({"web":"bad"})] {
                reviewed["registry_manifests"]=wrong;
                let info:Source=serde_json::from_value(reviewed.clone())?;
                assert!(from_snapshot(&dir,&info,&row).is_err());
            }
            let mut next=Deployment {config:prepared.cfg,runtime:crate::deploy::Runtime{
                release:"2".repeat(32),..Default::default()}};
            assert_eq!(next.config.id(),"store:copy");
            fs::create_dir_all(runtime::control_dir(root,&next))?;
            fs::write(root.join("docker.sh"),r#"set -eu
cd "$FIXTURE"
case "$1" in
  tag) printf '%s' "$2" > "$3" ;;
  compose) [ "$8 $9" = "config -q" ] || exit 3 ;;
  manifest) cat manifest ;;
  image)
    [ "$2" = "inspect" ] && [ "$3" = "--" ] || exit 4
    case "$4" in
      sha256:*) value="$4" ;;
      *) value=$(cat "$4") ;;
    esac
    printf '[{"Id":"%s","RepoDigests":[],"Architecture":"amd64"}]\n' "$value" ;;
  *) exit 2 ;;
esac
"#)?;
            fs::write(root.join("site:stable"),&old)?;
            crate::containers::prepare(root,&mut next,Some(&prepared.pins.hash),Some(&prepared.pins),None).await?;
            let mut wrong=crate::versions::Reviewed{hash:prepared.pins.hash.clone(),images:pins};
            wrong.images.insert("web".into(),old.clone());
            assert!(apply_manifests(root,&mut next,&wrong,prepared.manifests.clone()).is_err());
            apply_manifests(root,&mut next,&prepared.pins,prepared.manifests)?;
            runtime::save(root,&next)?;
            let id=next.config.id();
            let unknown=crate::versions::project(root,&id).await?;
            assert_eq!(unknown["items"][0]["source"],"unknown");
            assert_eq!(unknown["available"],false);
            for (current,image,changed) in [(manifest.clone(),installed.clone(),false),(sha("c"),sha("d"),true)] {
                fs::write(root.join("manifest"),serde_json::to_vec(&json!({
                    "Descriptor":{"digest":current},"OCIManifest":{"config":{"digest":image}}
                }))?)?;
                for _ in 0..2 {
                    let summary=crate::versions::project(root,&id).await?;
                    let web=&summary["items"][0];
                    assert_eq!(web["current"],installed);
                    assert_eq!(web["source"],"registry");
                    assert_eq!(web["available"],changed);
                    assert_ne!(web["latest"],old);
                }
            }
            let never=std::str::from_utf8(yaml)?.replace("missing","never");
            let local=crate::compose::plan(never.as_bytes(),&app.config,"migration")?;
            assert!(super::super::model::registry_manifests(&app,&local,&prepared.pins.images)?.is_empty());
            Ok(())
        }).await
    }

    #[tokio::test]
    async fn incomplete_volumes_block_reuse_across_interruptions_and_discard_errors() -> Result<()>
    {
        let (meta, cfg) = fixture()?;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = runtime::state_dir(root, &cfg.id());
        fs::create_dir_all(&dir)?;
        crate::uninstall::check_reuse(root, &cfg, false)?;
        let release = "c".repeat(32);
        let mut record = Pending::reserve(root, &meta, &release)?;
        assert!(crate::uninstall::check_reuse(root, &cfg, false).is_err());
        let first = format!("{}_data", cfg.runtime());
        let second = format!("{}_uploads", cfg.runtime());
        let first_marker = record.intent(&first)?;
        record.identify(&"a".repeat(64))?;
        let second_marker = record.intent(&second)?;
        assert!(record.launching().is_err());
        let read = || -> Result<Value> {
            Ok(serde_json::from_slice(&fs::read(
                dir.join(super::super::PENDING),
            )?)?)
        };
        let copying = read()?;
        assert_eq!(copying["phase"], "copying");
        assert_eq!(copying["volumes"][0]["marker"], first_marker);
        assert_eq!(copying["volumes"][1]["marker"], second_marker);
        assert_eq!(copying["volumes"][1]["name"], second);
        assert!(copying["volumes"][1]["stamp"].is_null());
        // A missing create response cannot justify even deleting the first volume.
        let failed = activation_failure(
            Some(&record),
            false,
            Msg("server.transfer.volumes_failed"),
            discard(&cfg.runtime(), &record.volumes),
        )
        .await?;
        assert!(failed["before_start"] == true && failed["clean"] == false);
        assert_eq!(read()?, copying);
        record.identify(&"b".repeat(64))?;
        // A crash in cp after both allocations also leaves a durable receipt.
        let failed = activation_failure(
            Some(&record),
            false,
            Msg("server.transfer.volumes_failed"),
            async { bail!("discard unavailable") },
        )
        .await?;
        assert!(failed["before_start"] == true && failed["clean"] == false);
        drop(record);
        assert_eq!(read()?["volumes"][1]["stamp"], "b".repeat(64));
        assert!(crate::uninstall::check_reuse(root, &cfg, false).is_err());
        assert!(crate::uninstall::check_reuse(root, &cfg, true).is_err());
        assert!(Pending::reserve(root, &meta, &release).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn confirmed_prelaunch_compensation_releases_only_its_own_reservation() -> Result<()> {
        let (meta, cfg) = fixture()?;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = runtime::state_dir(root, &cfg.id());
        fs::create_dir_all(&dir)?;
        let release = "c".repeat(32);
        let record = Pending::reserve(root, &meta, &release)?;
        let clean = activation_failure(
            Some(&record),
            false,
            Msg("server.transfer.volumes_failed"),
            async { Ok(()) },
        )
        .await?;
        assert!(clean["before_start"] == true && clean["clean"] == true);
        let reason = Text::from_server(&clean["labels"]["reason"]).unwrap();
        assert_eq!(reason.english(), clean["reason"]);
        assert!(
            reason
                .render(crate::language::resolve("panel", "de"))
                .contains("Volumes")
        );
        crate::uninstall::check_reuse(root, &cfg, false)?;
        let other = Pending::reserve(root, &meta, &"d".repeat(32))?;
        assert!(record.retire().is_err());
        assert!(other.path.exists());
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_destination_creation_cancels_without_overwrite_or_removal() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let (mut meta, cfg) = fixture()?;
        let id = "store:prod";
        let dir = runtime::state_dir(root, id);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("active.json"), "must stay unchanged")?;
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
                manifests: Default::default(),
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
        let mut pending = Pending::reserve(root, &meta, &release)?;
        pending.intent(&format!("{}_data", runtime::workload_id(id)))?;
        pending.identify(&"b".repeat(64))?;
        pending.launching()?;
        // Simulate a queue consumer acknowledging a write just before a
        // neighbour fails health and the containers disappear.
        fs::write(volume.join("accepted"), "do-not-discard")?;
        let failure = activation_failure(
            Some(&pending),
            true,
            Msg("server.transfer.launch_failed"),
            async { panic!("post-launch writes must never be discarded") },
        )
        .await?;
        assert_eq!(failure, json!({"committed":false,"requires_review":true}));
        assert_eq!(
            fs::read_to_string(volume.join("accepted"))?,
            "do-not-discard"
        );
        let saved: Value = serde_json::from_slice(&fs::read(pending.path)?)?;
        assert_eq!(saved["phase"], "launching");
        assert_eq!(saved["release"], release);
        assert_eq!(saved["volumes"][0]["stamp"], "b".repeat(64));
        assert!(Pending::reserve(root, &meta, &release).is_err());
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
