//! Restoration always runs as a new, temporary, non-routable Docker project.
//! Revalidate the source and build a fresh model, ignoring container names,
//! mount paths and host networking from the original server.
use super::*;
use data::docker;
use tokio::process::Command;

#[path = "recovery_cleanup.rs"]
mod cleanup;
#[path = "recovery_network.rs"]
mod network;

fn compose(dir: &Path, key: &str) -> Command {
    let mut cmd = program("/usr/bin/docker");
    cmd.current_dir(dir).args([
        "compose",
        "--project-name",
        key,
        "--file",
        "compose.json",
        "--env-file",
        "env",
    ]);
    cmd
}
struct Database<'a> {
    engine: &'a str,
    volumes: &'a Path,
    service: &'a Value,
}

impl Database<'_> {
    fn directory(&self, path: &str) -> Result<PathBuf> {
        let (volume, relative) = data::database_volume(self.service, path)?;
        let dir = self.volumes.join(volume).join(relative);
        ensure!(
            dir.canonicalize()? == dir && fs::symlink_metadata(&dir)?.is_dir(),
            crate::language::Msg("server.backup.db_path")
        );
        Ok(dir)
    }

    fn verify(&self, answer: &str) -> Result<()> {
        if self.engine == "postgres" {
            let (path, actual) = data::postgres_location(answer)?;
            let dir = self.directory(path)?;
            let info = regular(&dir, "global/pg_control", 1024 * 1024)?;
            // The first field of PostgreSQL ControlFileData is the native
            // 64-bit system identifier, preserved across recovery.
            let expected = u64::from_ne_bytes(
                info.get(..8)
                    .ok_or(crate::language::Msg("server.backup.cluster_missing"))?
                    .try_into()?,
            );
            ensure!(
                actual == expected && !regular(&dir, "PG_VERSION", 128)?.is_empty(),
                crate::language::Msg("server.backup.cluster_mismatch")
            );
        } else {
            ensure!(
                self.engine == "mariadb",
                crate::language::Msg("server.backup.database")
            );
            let system = self.directory(answer)?.join("mysql");
            ensure!(
                system.canonicalize()? == system
                    && fs::read_dir(&system)?
                        .flatten()
                        .any(|entry| entry.file_type().is_ok_and(|t| t.is_file())
                            && entry.metadata().is_ok_and(|m| m.len() > 0)),
                crate::language::Msg("server.backup.mariadb")
            );
        }
        Ok(())
    }
}

async fn probe(
    dir: &Path,
    key: &str,
    service: &str,
    db: Option<Database<'_>>,
    port: u16,
    health: &str,
    private: Option<(&network::Check, &str)>,
) -> Result<()> {
    let result = output(compose(dir, key).args(["ps", "--quiet", service]), 20, 2048).await?;
    let id = std::str::from_utf8(&result)?.trim();
    ensure!(
        valid_hash(id),
        crate::language::Msg("server.backup.restore_start")
    );
    if let Some(db) = db {
        let observed = data::database_check(db.engine, db.service, id, &docker).await?;
        db.verify(observed.trim())?;
    }
    if port > 0 {
        let addr = docker(&[
            "inspect",
            "--format",
            "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
            id,
        ])
        .await?
        .parse::<std::net::Ipv4Addr>()?;
        ensure!(
            addr.is_private(),
            crate::language::Msg("server.backup.private")
        );
        if let Some((check, pin)) = private {
            ensure!(
                docker(&["inspect", "--format", "{{.Image}}", id]).await? == pin
                    && docker(&["port", id]).await?.is_empty(),
                crate::language::Msg("server.backup.isolation")
            );
            return check.probe(addr, port).await;
        }
        if !health.is_empty() {
            return runtime::application_http(&format!("{addr}:{port}"), health).await;
        }
        let limit = tokio::time::Instant::now() + Duration::from_secs(90);
        loop {
            if let Ok(Ok(_)) = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect((addr, port)),
            )
            .await
            {
                break;
            }
            ensure!(
                tokio::time::Instant::now() < limit,
                crate::language::Msg("server.backup.port_check")
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    Ok(())
}

type Restored = (Deployment, Value, BTreeMap<String, String>);

fn deployment(raw: &[u8], row: &Snapshot) -> Result<Deployment> {
    let item: Deployment = serde_json::from_slice(raw)?;
    let cfg = &item.config;
    ensure!(
        cfg.id() == row.id
            && item.runtime.release == row.release
            && (row.lineage.is_empty() || row.lineage == item.runtime.lineage())
            && item.fingerprint()? == row.fingerprint
            && cfg.method == Method::Compose,
        crate::language::Msg("server.backup.settings_mismatch")
    );
    Ok(item)
}

pub(super) async fn keep_allowed(
    raw: &[u8],
    row: &Snapshot,
    archived_source: impl Future<Output = Result<Vec<u8>>>,
) -> Result<bool> {
    let mut item = deployment(raw, row)?;
    let cfg = &mut item.config;
    if !cfg.template.is_empty()
        && !cfg.template_hash.is_empty()
        && digest(crate::recipes::bytes(cfg)?) != cfg.template_hash
    {
        // A signed document must stand on its own. Only an older built-in
        // needs a second read, always from the same selected snapshot.
        ensure!(
            cfg.recipe.is_none(),
            Msg("server.deploy.installed_revision")
        );
        let source = archived_source.await?;
        crate::recipes::use_installed(cfg, &source)?;
        checked_model(cfg, &source, row)?;
    } else {
        cfg.validate()?;
    }
    Ok(network::Check::for_template(&item.config.template)?.is_none())
}

enum Archive {
    Local,
    Transfer,
}

fn payload(dir: &Path, row: &Snapshot) -> Result<Restored> {
    read_payload(dir, row, Archive::Local)
}

fn read_payload(dir: &Path, row: &Snapshot, origin: Archive) -> Result<Restored> {
    let mut item = deployment(&regular(dir, "deployment.json", 1024 * 1024)?, row)?;
    let source = regular(dir, "source.yaml", 512 * 1024)?;
    let images: BTreeMap<String, String> =
        serde_json::from_slice(&regular(dir, "images.json", 65536)?)?;
    data::check_template_receipt(&item, &source, &images)?;
    let cfg = &mut item.config;
    // Only the local repository's verified snapshot binds the original
    // deployment fingerprint to a former built-in recipe. A transfer carries
    // its own fingerprint and must match this host's catalog or a signature.
    if matches!(origin, Archive::Local)
        && !cfg.template.is_empty()
        && cfg.recipe.is_none()
        && crate::templates::source(&cfg.template)? != source
    {
        crate::recipes::use_installed(cfg, &source)?;
    }
    let model = checked_model(cfg, &source, row)?;
    Ok((item, model, images))
}

fn checked_model(cfg: &crate::deploy::Config, source: &[u8], row: &Snapshot) -> Result<Value> {
    cfg.validate()?;
    let model = crate::compose::plan(source, cfg, "recovery")?.model;
    let vols = model["volumes"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        vols == row.volumes.iter().cloned().collect(),
        crate::language::Msg("server.backup.restore_volumes")
    );
    Ok(model)
}

// Plans for migration always pass through the full generic quarantine.
pub(super) fn model(dir: &Path, row: &Snapshot) -> Result<Restored> {
    let (item, mut model, images) = read_payload(dir, row, Archive::Transfer)?;
    quarantine(&mut model, &row.volumes.iter().cloned().collect(), &images)?;
    Ok((item, model, images))
}

pub(super) fn quarantine(
    model: &mut Value,
    vols: &BTreeSet<String>,
    images: &BTreeMap<String, String>,
) -> Result<()> {
    let services = model["services"]
        .as_object_mut()
        .ok_or(crate::language::Msg("server.backup.no_services"))?;
    ensure!(
        images.len() == services.len(),
        crate::language::Msg("server.backup.image_mismatch")
    );
    for (name, svc) in services {
        ident(name)?;
        ensure!(
            images
                .get(name)
                .is_some_and(|id| crate::versions::image_id(id)),
            crate::language::Msg("server.backup.known_image")
        );
        let s = svc
            .as_object_mut()
            .ok_or(crate::language::Msg("server.backup.service"))?;
        for key in [
            "ports",
            "networks",
            "restart",
            "build",
            "labels",
            "container_name",
        ] {
            s.remove(key);
        }
        ensure!(
            [
                "privileged",
                "cap_add",
                "devices",
                "network_mode",
                "sysctls",
                "secrets",
                "configs",
                "extra_hosts"
            ]
            .iter()
            .all(|k| !s.contains_key(*k)),
            crate::language::Msg("server.backup.separate_lab")
        );
        for mount in s
            .get("volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            ensure!(
                mount
                    .as_str()
                    .and_then(|v| v.split_once(':'))
                    .is_some_and(|(k, _)| vols.contains(k)),
                crate::language::Msg("server.backup.file_mount")
            );
        }
        s.insert("restart".into(), json!("no"));
    }
    model["networks"] = json!({"default":{"internal":true}});
    Ok(())
}

async fn load_volume(dir: &Path, trial: &mut Trial, work: &Path, name: &str) -> Result<()> {
    let key = &trial.key;
    ident(name)?;
    let path = dir.join("volumes").join(name);
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_dir(),
        crate::language::Msg("server.backup.no_data")
    );
    let volume = format!("{key}_{name}");
    docker(&[
        "volume",
        "create",
        "--driver",
        "local",
        "--label",
        &format!("com.docker.compose.project={key}"),
        "--label",
        &format!("com.docker.compose.volume={name}"),
        "--label",
        &format!("io.arivo.trial={}", trial.marker),
        &volume,
    ])
    .await?;
    let record = crate::versions::inspect("volume", &volume).await?;
    let (stamp, target) = crate::uninstall::volume_identity(&record, key, &volume)?;
    ensure!(
        record["Labels"]["io.arivo.trial"] == trial.marker
            && target.canonicalize()? == target
            && fs::read_dir(&target)?.next().is_none(),
        crate::language::Msg("server.backup.trial_volume")
    );
    crate::uninstall::check_tree(&target)?;
    data::assert_stopped(&volume).await?;
    trial.stamps.insert(volume.clone(), stamp.clone());
    trial.save(work)?;
    output(
        program("/usr/bin/cp")
            .args(["--archive", "--one-file-system", "--"])
            .arg(path.join("."))
            .arg(&target),
        3600,
        1024,
    )
    .await
    .map_err(|e| crate::language::Msg("server.backup.temp_volume").because(e))?;
    let equal = tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>(migration::tree(&path)? == migration::tree(&target)?)
    })
    .await??;
    ensure!(
        equal && crate::uninstall::volume_stamp(key, &volume).await?.0 == stamp,
        crate::language::Msg("server.backup.archive_mismatch")
    );
    data::assert_stopped(&volume).await
}

pub(super) async fn verify(dir: &Path, row: &Snapshot, keep: bool) -> Result<Value> {
    launch(
        dir,
        row,
        keep,
        model(dir, row)?,
        None,
        &mut Verification::default(),
    )
    .await
}

pub(super) async fn verify_saved(
    root: &Path,
    dir: &Path,
    row: &Snapshot,
    keep: bool,
    proof: &mut Verification,
) -> Result<Value> {
    let (item, mut model, mut images) = payload(dir, row)?;
    proof.basis = data_state(&item, &regular(dir, "source.yaml", 512 * 1024)?, &images)?;
    let special = network::Check::for_template(&item.config.template)?;
    if let Some(kind) = &special {
        ensure!(!keep, crate::language::Msg("server.backup.trial_template"));
        kind.prepare(root, dir, &item, &mut model, &mut images)
            .await?;
    }
    quarantine(&mut model, &row.volumes.iter().cloned().collect(), &images)?;
    launch(dir, row, keep, (item, model, images), special, proof).await
}

pub(super) fn admit(base: &Path, keep: bool) -> Result<()> {
    ensure!(
        !keep || trials(base)?.len() < 5,
        crate::language::Msg("server.backup.trial_limit")
    );
    Ok(())
}

async fn launch(
    dir: &Path,
    row: &Snapshot,
    keep: bool,
    (item, mut model, images): Restored,
    special: Option<network::Check>,
    verified: &mut Verification,
) -> Result<Value> {
    let base = dir
        .parent()
        .ok_or(crate::language::Msg("server.backup.no_temp"))?;
    admit(base, keep)?;
    let mut trial = Trial::new(row, &images);
    let key = trial.key.clone();
    // Legacy archives may have omitted anonymous storage. Validate image
    // declarations even when the original instance no longer exists.
    data::check_storage(
        &key,
        &model,
        &images,
        &BTreeMap::new(),
        &item.config.template,
    )
    .await?;
    cleanup::ensure_empty(&key, docker).await?;
    let temp = tempfile::Builder::new()
        .prefix("rehearsal-")
        .tempdir_in(base)?;
    if let Some(kind) = &special {
        kind.mounts(temp.path(), &mut model)?;
    }
    // A crash from here on must leave a durable cleanup handle. Do not rely
    // on a TempDir destructor for the only copy of the receipt.
    trial.save(temp.path())?;
    let path = base.join(&key);
    ensure!(
        !path.try_exists()?,
        crate::language::Msg("server.backup.trial_name")
    );
    fs::rename(temp.path(), &path)?;
    fs::File::open(base)?.sync_all()?;
    let work = path.as_path();
    model["networks"]["default"]["labels"] = json!({"io.arivo.trial":trial.marker});
    let main_port = if matches!(special, Some(network::Check::Outline { .. })) {
        9091
    } else {
        item.config.port
    };
    let result:Result<Value>=async{
        for name in &row.volumes{
            load_volume(dir,&mut trial,work,name).await?;
            model["volumes"][name]=json!({"external":true,"name":format!("{key}_{name}")});
        }
        let mut engines=BTreeMap::new();
        for (index,(name,image)) in images.iter().enumerate(){
            let service=&mut model["services"][name];
            engines.insert(name.clone(),data::database(field(service,"image")));
            let tag=&trial.tags[index];
            docker(&["image","tag",image,tag]).await.map_err(|e| crate::language::Msg("server.backup.pin_missing").because(e))?;
            service["image"]=json!(tag);
            service["labels"]=json!({"io.arivo.trial":trial.marker});
        }
        write_atomic(&work.join("compose.json"),serde_json::to_vec(&model)?,0o600)?;
        let env=if special.is_some(){String::new()}else{item.config.env_text()};
        write_atomic(&work.join("env"),env,0o600)?;
        output(compose(work,&key).args(["up","--detach","--no-build","--pull","never","--wait","--wait-timeout","120"]),165,256*1024).await.map_err(|e| crate::language::Msg("server.backup.trial_compose").because(e))?;
        verified.services=now();
        for (service,db) in &engines{
            let port=if *service==item.config.service{main_port}else{0};
            let private=special.as_ref().map(|kind|(kind,images[service].as_str()));
            let volumes=dir.join("volumes");
            let db=db.map(|engine|Database{engine,volumes:&volumes,service:&model["services"][service]});
            probe(work,&key,service,db,port,&item.config.health,private).await?;
        }
        Ok(json!({"isolated":true,"data_verified":true,"services":images.len(),"databases":engines.values().flatten().count(),
            "volumes":row.volumes.len(),"port":main_port,"exports":row.exports.len()}))
    }.await;
    if result.is_ok() && keep {
        trial.cleanup_pending = false;
        trial
            .save(work)
            .map_err(|e| crate::language::Msg("server.backup.trial_review").because(e))?;
        let mut proof = result?;
        proof["trial"] = trial.public();
        return Ok(proof);
    }
    cleanup::cleanup(work, &mut trial, docker)
        .await
        .map_err(|e| {
            Text {
                key: "server.backup_event.cleanup_trial",
                args: json!({"project":key}),
            }
            .because(e)
        })?;
    result
}

#[derive(Serialize, Deserialize)]
struct Trial {
    key: String,
    id: String,
    snapshot: String,
    created: i64,
    volumes: Vec<String>,
    tags: Vec<String>,
    #[serde(default)]
    pins: BTreeMap<String, String>,
    #[serde(default)]
    stamps: BTreeMap<String, String>,
    #[serde(default)]
    marker: String,
    #[serde(default)]
    cleanup_pending: bool,
}
impl Trial {
    fn new(row: &Snapshot, images: &BTreeMap<String, String>) -> Self {
        let key = format!("arivo-check-{}", uuid::Uuid::new_v4().simple());
        let tags: Vec<_> = (0..images.len())
            .map(|n| format!("{key}:service{n}"))
            .collect();
        Self {
            volumes: row
                .volumes
                .iter()
                .map(|name| format!("{key}_{name}"))
                .collect(),
            pins: tags.iter().cloned().zip(images.values().cloned()).collect(),
            stamps: BTreeMap::new(),
            id: row.id.clone(),
            created: now(),
            snapshot: row.snapshot.clone(),
            key,
            tags,
            marker: uuid::Uuid::new_v4().simple().to_string(),
            cleanup_pending: true,
        }
    }

    fn save(&self, work: &Path) -> Result<()> {
        write_atomic(&work.join("trial.json"), serde_json::to_vec(self)?, 0o600)
    }

    fn public(&self) -> Value {
        json!({"key":self.key,"id":self.id,"snapshot":self.snapshot,"created":self.created,"cleanup_pending":self.cleanup_pending})
    }
    fn load(base: &Path, key: &str) -> Result<Self> {
        ensure!(
            key.strip_prefix("arivo-check-")
                .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            crate::language::Msg("server.backup.trial_unknown")
        );
        let value: Self =
            serde_json::from_slice(&regular(&base.join(key), "trial.json", 256 * 1024)?)?;
        valid_id(&value.id)?;
        ensure!(
            value.key == key
                && valid_hash(&value.snapshot)
                && value.volumes.iter().all(|v| v
                    .strip_prefix(&format!("{key}_"))
                    .is_some_and(|suffix| ident(suffix).is_ok()))
                && value
                    .tags
                    .iter()
                    .enumerate()
                    .all(|(i, t)| *t == format!("{key}:service{i}"))
                && value
                    .pins
                    .iter()
                    .all(|(tag, pin)| value.tags.contains(tag) && crate::versions::image_id(pin))
                && value
                    .stamps
                    .iter()
                    .all(|(name, stamp)| value.volumes.contains(name) && valid_hash(stamp))
                && (value.marker.is_empty()
                    || (value.marker.len() == 32
                        && value.marker.bytes().all(|b| b.is_ascii_hexdigit())
                        && value.pins.len() == value.tags.len())),
            crate::language::Msg("server.backup.trial_project")
        );
        Ok(value)
    }
}
pub(super) fn trials(base: &Path) -> Result<Vec<Value>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let key = entry.file_name();
        let name = key.to_string_lossy();
        if name.starts_with("arivo-check-") {
            list.push(Trial::load(base, &name)?.public());
        }
    }
    Ok(list)
}
pub(super) async fn discard(base: &Path, id: &str, key: &str) -> Result<Value> {
    let mut trial = Trial::load(base, key)?;
    ensure!(
        trial.id == id,
        crate::language::Msg("server.backup.selected_instance")
    );
    let work = base.join(key);
    cleanup::cleanup(&work, &mut trial, docker).await?;
    Ok(json!({"discarded":true}))
}

#[cfg(test)]
mod health_tests {
    use super::*;
    use axum::{Router, http::StatusCode, response::Redirect, routing::get};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn archived_template_preserves_selected_images_only_for_a_matching_local_snapshot()
    -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let current = crate::templates::source("n8n")?;
        let meta = crate::templates::metadata(current)?;
        let prior_port = meta.port + 1;
        let source = format!(
            "# Previous built-in revision\n{}",
            std::str::from_utf8(current)?
                .replace(&meta.version, "2.48.0")
                .replace(&meta.port.to_string(), &prior_port.to_string())
        );
        let mut cfg: crate::deploy::Config = serde_json::from_value(json!({
            "method":"compose","service":"app","project":"fixture","instance":"prod",
            "template":"n8n","source":"templates/n8n/compose.yaml","version":"2.48.0",
            "port":prior_port,"domains":["app.example.test"],"template_hash":digest(&source),
            "image_tag":"2.48.1"
        }))?;
        cfg.env.extend(meta.fields);
        for key in meta.secrets {
            cfg.env.insert(key, "a".repeat(32));
        }
        let pin = |digit: &str| format!("sha256:{}", digit.repeat(64));
        let images = BTreeMap::from([
            ("app".to_owned(), pin("a")),
            ("runner".to_owned(), pin("b")),
            ("db".to_owned(), pin("c")),
        ]);
        let mut item = Deployment {
            config: cfg,
            runtime: crate::deploy::Runtime {
                release: "1".repeat(32),
                template_image_id: Some(images["app"].clone()),
                ..Default::default()
            },
        };
        let mut row = Snapshot {
            id: item.config.id(),
            release: item.runtime.release.clone(),
            fingerprint: item.fingerprint()?,
            volumes: vec!["data".into(), "database".into()],
            ..Default::default()
        };
        let receipt = dir.join("deployment.json");
        let raw = serde_json::to_vec(&item)?;
        fs::write(&receipt, &raw)?;
        fs::write(dir.join("source.yaml"), &source)?;
        fs::write(dir.join("images.json"), serde_json::to_vec(&images)?)?;
        // The current bundle has a different port. The mode check and full
        // verification must both validate against the same archived file.
        assert!(item.config.validate().is_err());
        let archived = || async { Ok(source.as_bytes().to_vec()) };
        assert!(keep_allowed(&raw, &row, archived()).await?);
        assert!(
            keep_allowed(&raw, &row, async { Ok(current.to_vec()) })
                .await
                .is_err()
        );
        let mut wrong_volumes = row.clone();
        wrong_volumes.volumes.clear();
        assert!(
            keep_allowed(&raw, &wrong_volumes, archived())
                .await
                .is_err()
        );
        let (restored, plan, exact) = payload(dir, &row)?;
        assert_eq!(restored.config.port, prior_port);
        assert_eq!(restored.fingerprint()?, row.fingerprint);
        assert_eq!(
            crate::recipes::bytes(&restored.config)?.as_ref(),
            source.as_bytes()
        );
        assert_eq!(restored.config.image_tag.as_deref(), Some("2.48.1"));
        assert_eq!(plan["services"]["app"]["image"], "n8nio/n8n:2.48.1");
        assert_eq!(plan["services"]["runner"]["image"], "n8nio/runners:2.48.1");
        assert_eq!(exact, images);
        assert!(model(dir, &row).is_err());

        let mut stale = item.clone();
        stale.config.image_tag = Some("2.48.2".into());
        fs::write(&receipt, serde_json::to_vec(&stale)?)?;
        assert!(payload(dir, &row).is_err());
        fs::write(&receipt, serde_json::to_vec(&item)?)?;
        let mut changed = images.clone();
        changed.insert("app".to_owned(), pin("d"));
        fs::write(dir.join("images.json"), serde_json::to_vec(&changed)?)?;
        assert!(payload(dir, &row).is_err());
        fs::write(dir.join("images.json"), serde_json::to_vec(&images)?)?;
        fs::write(dir.join("source.yaml"), current)?;
        assert!(payload(dir, &row).is_err());
        item.config.template_hash = digest(current);
        item.config.port = meta.port;
        row.fingerprint = item.fingerprint()?;
        fs::write(&receipt, serde_json::to_vec(&item)?)?;
        let (received, _, exact) = model(dir, &row)?;
        assert!(received.config.installed_source.is_none());
        assert_eq!(received.config.image_tag, item.config.image_tag);
        assert_eq!(exact, images);
        Ok(())
    }

    #[test]
    fn postgres_probe_must_match_the_recovered_cluster_and_named_volume() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("pg/17/main");
        fs::create_dir_all(dir.join("global"))?;
        fs::write(dir.join("PG_VERSION"), b"17\n")?;
        fs::write(dir.join("global/pg_control"), 17345u64.to_ne_bytes())?;
        let service = json!({"volumes":["pg:/var/lib/postgresql:rw","upload:/srv"]});
        let postgres = Database {
            engine: "postgres",
            volumes: tmp.path(),
            service: &service,
        };
        postgres.verify("/var/lib/postgresql/17/main|17345")?;
        for reply in [
            "1",
            "/var/lib/postgresql/17/main|0",
            "/var/lib/postgresql/17/main|unavailable",
            "/var/lib/postgresql/17/main|54321",
            "/elsewhere|17345",
            "/var/lib/postgresql/../pg/17/main|17345",
            "/srv|17345",
        ] {
            assert!(postgres.verify(reply).is_err());
        }
        let service = json!({"volumes":["db:/var/lib/mysql"]});
        let maria = Database {
            engine: "mariadb",
            volumes: tmp.path(),
            service: &service,
        };
        fs::create_dir_all(tmp.path().join("db/mysql"))?;
        assert!(maria.verify("/var/lib/mysql/").is_err());
        fs::write(tmp.path().join("db/mysql/global_priv.MAD"), b"test")?;
        maria.verify("/var/lib/mysql/")?;
        assert!(maria.verify("/var/lib/another").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn live_and_trial_checks_require_the_same_successful_http_response() -> Result<()> {
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        let routes = Router::new()
            .route(
                "/ok",
                get(move || {
                    let hits = counted.clone();
                    async move {
                        hits.fetch_add(1, Ordering::Relaxed);
                        StatusCode::OK
                    }
                }),
            )
            .route("/signin", get(|| async { Redirect::temporary("/ok") }))
            .route(
                "/302",
                get(|| async { (StatusCode::FOUND, [("location", "/ok")]) }),
            )
            .route("/down", get(|| async { StatusCode::SERVICE_UNAVAILABLE }))
            .route(
                "/cold",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    StatusCode::OK
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = listener.local_addr()?.to_string();
        let app = tokio::spawn(async move { axum::serve(listener, routes).await });
        let (ok, moved, temporary, down, cold) = tokio::join!(
            runtime::application_http(&endpoint, "/ok"),
            runtime::application_http(&endpoint, "/302"),
            runtime::application_http(&endpoint, "/signin"),
            runtime::application_http(&endpoint, "/down"),
            runtime::application_http(&endpoint, "/cold")
        );
        app.abort();
        ok?;
        cold?;
        assert!(moved.is_err() && temporary.is_err() && down.is_err());
        assert_eq!(
            hits.load(Ordering::Relaxed),
            1,
            "redirects must not hit the target path"
        );
        Ok(())
    }
}
