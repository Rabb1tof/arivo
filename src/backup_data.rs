//! Capture only after every writer to the selected Compose volumes has stopped.
//! Resume the original installation before encrypting or uploading the copy.
use super::*;
use std::borrow::Cow;
use std::io::Read;
use std::process::Stdio;

pub(super) fn database(image: &str) -> Option<&'static str> {
    match crate::software::canonical_repository(image).as_str() {
        "docker.io/library/postgres" | "ghcr.io/immich-app/postgres" => Some("postgres"),
        "docker.io/library/mariadb" => Some("mariadb"),
        _ => None,
    }
}

pub(super) fn database_volume<'a, 'b>(
    service: &'a Value,
    directory: &'b str,
) -> Result<(&'a str, &'b Path)> {
    let path = Path::new(directory);
    ensure!(
        path.is_absolute()
            && !directory.chars().any(char::is_control)
            && !path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir)),
        crate::language::Msg("server.backup.database_path")
    );
    let (volume, _, relative) = service["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let (name, spec) = m.as_str()?.split_once(':')?;
            let mount = Path::new(spec.split(':').next()?);
            Some((name, mount, path.strip_prefix(mount).ok()?))
        })
        .max_by_key(|(_, mount, _)| mount.components().count())
        .ok_or(crate::language::Msg("server.backup.database_volume"))?;
    Ok((ident(volume)?, relative))
}

pub(super) fn postgres_location(answer: &str) -> Result<(&str, u64)> {
    let (path, id) = answer
        .split_once('|')
        .ok_or(crate::language::Msg("server.backup.postgres"))?;
    let id = id
        .parse::<i64>()
        .map_err(|e| crate::language::Msg("server.backup.cluster").because(e))? as u64;
    ensure!(id != 0, crate::language::Msg("server.backup.cluster_id"));
    Ok((path, id))
}

// Neither the image VOLUME nor PGDATA proves where a running database
// actually writes. Query the local socket before stopping any service, and
// make the restored database pass the same check. Never expose the reply.
pub(super) async fn database_check(
    engine: &str,
    service: &Value,
    id: &str,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<String> {
    ensure!(
        valid_hash(id),
        crate::language::Msg("server.backup.db_container")
    );
    let script = match engine {
        // Keep configured database names, but never let libpq interpret an
        // environment value as a connection string or an alternate endpoint.
        "postgres" => {
            r#"unset PGHOST PGHOSTADDR PGSERVICE PGSERVICEFILE; db="${POSTGRES_DB:-postgres}"; case "$db" in *=*|*://*) exit 1 ;; esac; export PGPASSWORD="$POSTGRES_PASSWORD"; exec psql -X -w -U "${POSTGRES_USER:-postgres}" -d "$db" -Atc "SELECT current_setting('data_directory'),system_identifier FROM pg_control_system()""#
        }
        "mariadb" => {
            r#"export MYSQL_PWD="${MARIADB_ROOT_PASSWORD:-$MYSQL_ROOT_PASSWORD}"; exec mariadb --protocol=socket -uroot -Nse 'SELECT @@datadir'"#
        }
        _ => bail!(crate::language::Msg("server.backup.database")),
    };
    let result = run(&["exec", id, "sh", "-ec", script])
        .await
        .map_err(|e| crate::language::Msg("server.backup.query").because(e))?;
    let path = if engine == "postgres" {
        postgres_location(result.trim())?.0
    } else {
        result.trim()
    };
    database_volume(service, path)?;
    Ok(result)
}
pub(super) async fn docker(args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(
        output(program("/usr/bin/docker").args(args), 90, 2 * 1024 * 1024).await?,
    )?
    .trim()
    .to_owned())
}
pub(super) async fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    ensure!(
        from.canonicalize()? == from && fs::symlink_metadata(from)?.is_dir() && !to.try_exists()?,
        crate::language::Msg("server.backup.data_path")
    );
    crate::uninstall::check_tree(from)?;
    output(
        program("/usr/bin/cp")
            .args(["--archive", "--one-file-system", "--reflink=auto", "--"])
            .arg(from)
            .arg(to),
        3600,
        1024,
    )
    .await
    .map_err(|e| crate::language::Msg("server.backup.volume_copy").because(e))?;
    Ok(())
}
pub(super) fn validate_export(file: &str) -> Result<()> {
    // The limit applies to the service, not to the fixed suffix. Keep
    // SQLite and any older short names under the original validation.
    let name = file
        .strip_suffix("-postgres.sql")
        .or_else(|| file.strip_suffix("-mariadb.sql"))
        .unwrap_or(file);
    ident(name)?;
    Ok(())
}

pub(super) fn dump_name(service: &str, db: &str) -> Result<String> {
    ensure!(
        matches!(db, "postgres" | "mariadb"),
        crate::language::Msg("server.backup.database")
    );
    let file = format!("{service}-{db}.sql");
    validate_export(&file)?;
    Ok(file)
}

async fn dump(service: &str, id: &str, db: &str, dir: &Path) -> Result<String> {
    let file = dump_name(service, db)?;
    let dest = dir.join(&file);
    let stream = fs::File::create_new(&dest)?;
    let script = if db == "postgres" {
        r#"unset PGHOST PGHOSTADDR PGSERVICE PGSERVICEFILE; export PGPASSWORD="$POSTGRES_PASSWORD"; exec pg_dumpall --no-password -U "${POSTGRES_USER:-postgres}""#
    } else {
        r#"export MYSQL_PWD="${MARIADB_ROOT_PASSWORD:-$MYSQL_ROOT_PASSWORD}"; exec mariadb-dump --protocol=socket -uroot --all-databases --single-transaction --quick --events --routines --triggers"#
    };
    let status = tokio::time::timeout(
        Duration::from_secs(1800),
        program("/usr/bin/docker")
            .args(["exec", id, "sh", "-ec", script])
            .stdout(Stdio::from(stream))
            .stderr(Stdio::null())
            .status(),
    )
    .await
    .map_err(|e| crate::language::Msg("server.backup.dump").because(e))??;
    ensure!(
        status.success() && fs::metadata(dest)?.len() > 0,
        crate::language::Text {
            key: "server.checks.dump",
            args: serde_json::json!({"db": db.to_string(),"service": service.to_string()})
        }
    );
    Ok(file)
}

fn sqlite_copy(source: &Path, out: &Path) -> Result<()> {
    use rusqlite::{Connection, OpenFlags};
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut path = source.as_os_str().to_owned();
        path.push(suffix);
        match fs::symlink_metadata(path) {
            Ok(m) => ensure!(
                m.is_file(),
                crate::language::Msg("server.backup.sqlite_link")
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    let db = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let status: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    ensure!(status == "ok", crate::language::Msg("server.backup.sqlite"));
    db.backup("main", out, None::<fn(rusqlite::backup::Progress)>)?;
    Ok(())
}
fn sqlite_dumps(base: &Path, dest: &Path) -> Result<Vec<String>> {
    let mut list = Vec::new();
    let mut stack = vec![base.to_owned()];
    let mut mapping = BTreeMap::new();
    while let Some(dir) = stack.pop() {
        for file in fs::read_dir(dir)? {
            let file = file?;
            let ty = file.file_type()?;
            if ty.is_dir() {
                stack.push(file.path());
                continue;
            }
            if !ty.is_file() || file.metadata()?.len() < 100 {
                continue;
            }
            let mut magic = [0; 16];
            fs::File::open(file.path())?.read_exact(&mut magic)?;
            if magic != *b"SQLite format 3\0" {
                continue;
            }
            ensure!(
                list.len() < 480,
                crate::language::Msg("server.backup.sqlite_number")
            );
            let name = format!("sqlite-{}.db", list.len() + 1);
            let source = file.path();
            sqlite_copy(&source, &dest.join(&name))
                .map_err(|e| crate::language::Msg("server.backup.sqlite_consistent").because(e))?;
            mapping.insert(
                name.clone(),
                source.strip_prefix(base)?.to_string_lossy().to_string(),
            );
            list.push(name);
        }
    }
    write_atomic(
        &dest.join("sqlite.json"),
        serde_json::to_vec(&mapping)?,
        0o600,
    )?;
    Ok(list)
}

#[derive(PartialEq)]
enum SourceCheck {
    BeforeStop,
    BeforeCopy,
}

// Never stop an unrelated writer to make a backup work. A volume filter
// can still list our own container as the stop notification propagates.
// In that case check the full identity and final state, then require a fresh,
// empty list. After copying we always use the stricter single check below.
async fn source_writers(
    volume: &str,
    managed: &BTreeMap<String, String>,
    stage: SourceCheck,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<()> {
    let filter = format!("volume={volume}");
    let query = ["ps", "--no-trunc", "--filter", &filter, "--quiet"];
    let reported = run(&query).await?;
    if reported.is_empty() {
        return Ok(());
    }
    for id in reported.lines() {
        ensure!(
            valid_hash(id) && managed.values().any(|known| known == id),
            crate::language::Text {
                key: "server.checks.volume_foreign",
                args: serde_json::json!({"volume": volume.to_string()})
            }
        );
        if stage == SourceCheck::BeforeCopy {
            let state = run(&[
                "container",
                "inspect",
                "--format",
                "{{.Id}} {{.State.Status}} {{.State.Running}} {{.State.Restarting}} {{.State.Pid}}",
                "--",
                id,
            ])
            .await?;
            ensure!(
                state == format!("{id} exited false false 0"),
                crate::language::Text {
                    key: "server.checks.volume_stop",
                    args: serde_json::json!({"volume": volume.to_string()})
                }
            );
        }
    }
    if stage == SourceCheck::BeforeCopy {
        ensure!(
            run(&query).await?.is_empty(),
            crate::language::Text {
                key: "server.checks.volume_busy",
                args: serde_json::json!({"volume": volume.to_string()})
            }
        );
    }
    Ok(())
}

pub(super) async fn assert_stopped(volume: &str) -> Result<()> {
    let writers = docker(&["ps", "--filter", &format!("volume={volume}"), "--quiet"]).await?;
    ensure!(
        writers.is_empty(),
        crate::language::Text {
            key: "server.checks.volume_running",
            args: serde_json::json!({"volume": volume.to_string()})
        }
    );
    Ok(())
}

pub(super) async fn live(item: &Deployment, model: &Value) -> Result<BTreeMap<String, String>> {
    let key = item.config.runtime();
    let report=docker(&["ps","-a","--no-trunc","--filter",&format!("label=com.docker.compose.project={key}"),"--format",
        r#"{{.ID}} {{.State}} {{.Label "com.docker.compose.service"}} {{.Label "io.arivo.instance"}} {{.Label "io.arivo.release"}}"#]).await?;
    let mut running = BTreeMap::new();
    for line in report.lines() {
        let parts: Vec<_> = line.split_ascii_whitespace().collect();
        ensure!(
            parts.len() == 5
                && valid_hash(parts[0])
                && parts[3] == key
                && parts[4] == &item.runtime.release[..12]
                && model["services"].get(parts[2]).is_some(),
            crate::language::Msg("server.backup.container_owner")
        );
        ensure!(
            parts[1] == "running"
                && running
                    .insert(parts[2].to_owned(), parts[0].to_owned())
                    .is_none(),
            crate::language::Msg("server.backup.services_state")
        );
    }
    if item.runtime.running {
        ensure!(
            running.len()
                == model["services"]
                    .as_object()
                    .ok_or(crate::language::Msg("server.backup.services"))?
                    .len(),
            crate::language::Msg("server.backup.missing_services")
        );
    } else {
        ensure!(
            running.is_empty(),
            crate::language::Msg("server.backup.state")
        );
    }
    Ok(running)
}
async fn stop(ids: Vec<&str>) -> Result<()> {
    if !ids.is_empty() {
        output(
            program("/usr/bin/docker")
                .args(["stop", "--time", "40"])
                .args(ids),
            180,
            128 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.writes").because(e))?;
    }
    Ok(())
}

pub(super) fn check_template_receipt(
    item: &Deployment,
    source: &[u8],
    images: &BTreeMap<String, String>,
) -> Result<()> {
    if !item.config.template.is_empty() {
        ensure!(
            item.config.template_hash.is_empty() || item.config.template_hash == digest(source),
            Msg("server.deploy.installed_revision")
        );
        if let Some(id) = &item.runtime.template_image_id {
            ensure!(
                images.get("app") == Some(id) && crate::versions::image_id(id),
                Msg("server.backup.image_mismatch")
            );
        }
    }
    Ok(())
}

// Keep the exact pre-tag deployment format for catalog installations.
// Older readers discard the new Runtime field before recomputing the
// fingerprint. Omit only the verified duplicate, never an explicit choice
// or the image map that also participates in the backup and transfer proofs.
pub(super) fn archive_copy<'a>(
    item: &'a Deployment,
    source: &[u8],
    images: &BTreeMap<String, String>,
) -> Result<Cow<'a, Deployment>> {
    let mut archived = Cow::Borrowed(item);
    if !item.config.template.is_empty() && item.runtime.template_image_id.is_some() {
        check_template_receipt(item, source, images)?;
        if item.config.image_tag.is_none() {
            archived.to_mut().runtime.template_image_id = None;
        }
    }
    Ok(archived)
}

pub(super) fn frozen(
    root: &Path,
    item: &Deployment,
) -> Result<(Vec<u8>, crate::compose::Plan, BTreeMap<String, String>)> {
    let cfg = &item.config;
    ensure!(
        cfg.method == Method::Compose,
        crate::language::Msg("server.backup.compose")
    );
    ensure!(
        !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
        crate::language::Msg("server.backup.reconcile")
    );
    let frozen = runtime::control_dir(root, item);
    let file = if cfg.template.is_empty() {
        "compose-source.yaml"
    } else {
        "template.yaml"
    };
    let source = if frozen.join(file).try_exists()? {
        regular(&frozen, file, 512 * 1024)?
    } else {
        runtime::compose_source(item)?
    };
    let release = &item.runtime.release;
    ensure!(
        release.len() == 32 && release.bytes().all(|b| b.is_ascii_hexdigit()),
        crate::language::Msg("server.backup.version")
    );
    let plan = crate::compose::plan(&source, cfg, &release[..12])?;
    let model = &plan.model;
    let mut actual: Value =
        serde_json::from_slice(&regular(&frozen, "compose.json", 1024 * 1024)?)?;
    for (name, svc) in actual["services"]
        .as_object_mut()
        .ok_or(crate::language::Msg("server.backup.recorded_services"))?
    {
        svc["image"] = model["services"][name]["image"].clone();
        svc.as_object_mut()
            .ok_or(crate::language::Msg("server.backup.installed_service"))?
            .remove("labels");
    }
    let images = regular(&frozen, "compose-images.json", 65536)?;
    let recorded: BTreeMap<String, String> = serde_json::from_slice(&images)?;
    check_template_receipt(item, &source, &recorded)?;
    ensure!(
        &actual == model
            && model["services"].as_object().is_some_and(
                |s| s.len() == recorded.len() && s.keys().all(|k| recorded.contains_key(k))
            ),
        crate::language::Msg("server.backup.compose_changed")
    );
    Ok((source, plan, recorded))
}

// Only the first six exclusions are public. Keep the rendering limit
// independent of the check itself and never treat a formatting failure as success.
pub(super) fn mount_list(rows: &[Text]) -> Text {
    Text::list(rows).unwrap_or_else(|| Msg("server.transfer.unverified_mount").presentation())
}

// Compare every service with its recorded image before taking a backup or
// launching a restored stack. A usable logical dump alone is not evidence
// that the service will start on the restored data.
pub(super) async fn check_storage(
    key: &str,
    model: &Value,
    images: &BTreeMap<String, String>,
    running: &BTreeMap<String, String>,
    template: &str,
) -> Result<()> {
    for (name, pin) in images {
        ensure!(
            crate::versions::image_id(pin),
            crate::language::Text {
                key: "server.checks.service_image",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
        let image = crate::versions::inspect("image", pin)
            .await
            .map_err(|e| crate::language::Msg("server.backup.docker_image").because(e))?;
        ensure!(
            image["Id"] == *pin,
            crate::language::Text {
                key: "server.checks.image_changed",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
        let mut mounts = if let Some(id) = running.get(name) {
            let view = docker(&[
                "container",
                "inspect",
                "--format",
                r#"{{.Image}}|{{json .Mounts}}"#,
                "--",
                id,
            ])
            .await?;
            let (current, raw) = view
                .split_once('|')
                .ok_or(crate::language::Msg("server.backup.mount_info"))?;
            ensure!(
                current == pin,
                crate::language::Text {
                    key: "server.checks.running_image",
                    args: serde_json::json!({"name": name.to_string()})
                }
            );
            Some(serde_json::from_str::<Value>(raw)?)
        } else {
            None
        };
        let service = &model["services"][name];
        if let Some(rows) = mounts.as_mut().and_then(Value::as_array_mut) {
            rows.retain(|row| !managed_config(template, service, row));
        }
        let missing = migration::uncovered(key, service, &image, mounts.as_ref())?;
        ensure!(
            missing.is_empty(),
            crate::language::Text {
                key: "server.transfer.missing_volumes",
                args: json!({"name":name,"paths":mount_list(&missing)})
            }
        );
    }
    Ok(())
}

// Reuse the containers already matched to the reviewed images and mounts.
// A move removes these containers before capture, so the SQL data directory
// and every volume writer must be checked while they are still alive.
pub(super) async fn check_live_sources(
    key: &str,
    model: &Value,
    running: &BTreeMap<String, String>,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<()> {
    for (name, id) in running {
        let service = &model["services"][name];
        if let Some(engine) = database(field(service, "image")) {
            database_check(engine, service, id, run)
                .await
                .map_err(|e| {
                    crate::language::Text {
                        key: "server.checks.db_volumes",
                        args: json!({"service":name}),
                    }
                    .because(e)
                })?;
        }
    }
    for name in model["volumes"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
    {
        source_writers(
            &format!("{key}_{name}"),
            running,
            SourceCheck::BeforeStop,
            run,
        )
        .await?;
    }
    Ok(())
}

fn managed_config(template: &str, service: &Value, mount: &Value) -> bool {
    let target = field(mount, "Destination");
    mount["Type"] == "bind"
        && mount["RW"] == false
        && matches!(
            (template, target),
            ("headscale", "/etc/headscale/config.yaml")
                | ("adguard-home", "/etc/coredns/Corefile")
                | ("outline", "/run/outline.key" | "/run/outline.crt")
        )
        && service["configs"]
            .as_array()
            .is_some_and(|configs| configs.iter().any(|entry| entry["target"] == target))
}

pub(super) fn check_window(deadline: Option<&Value>) -> Result<()> {
    if let Some(end) = deadline {
        ensure!(
            end.as_i64().is_some_and(|at| now() <= at),
            crate::problem::BackupStop::WindowClosed
        );
    }
    Ok(())
}

// Require the original containers, not just reused names. The recovery
// inventory also checks immutable image IDs and the Compose release labels.
async fn original_services(
    root: &Path,
    item: &Deployment,
    running: &BTreeMap<String, String>,
    require_running: bool,
) -> Result<()> {
    let mut observed = item.clone();
    let state = crate::containers::recovery::inspect(root, &mut observed).await?;
    ensure!(
        state.ids.len() == running.len()
            && running.values().all(|id| state.ids.contains(id))
            && observed.runtime.targets.len() == item.runtime.targets.len()
            && observed
                .runtime
                .targets
                .iter()
                .all(|id| item.runtime.targets.contains(id)),
        crate::language::Msg("server.backup.containers_changed")
    );
    if require_running {
        ensure!(
            state.complete,
            crate::language::Msg("server.backup.containers")
        );
        state.verify_ports(&observed).await?;
    }
    Ok(())
}

async fn with_paused_routes(
    root: &Path,
    item: &Deployment,
    running: &BTreeMap<String, String>,
    deadline: Option<&Value>,
    copy: impl Future<Output = Result<()>>,
) -> Result<()> {
    check_window(deadline)?;
    if running.is_empty() {
        return copy.await;
    }
    // Fail while the original service is still reachable if its stored
    // identities or port bindings would prevent a verified restart.
    original_services(root, item, running, true).await?;
    check_window(deadline)?;
    let routes = crate::routes::list(root)?;
    let mut pending = item.clone();
    pending.runtime.publication_pending = true;
    pending.runtime.recovery = "publication".into();
    pending.runtime.changed = now();
    runtime::save(root, &pending)?;
    crate::routes::suspend_for_removal(root, &item.config.id(), crate::routes::apply)
        .await
        .map_err(|e| crate::language::Msg("server.backup.withdraw").because(e))?;
    // Withdrawal may take time. An expired window must not cause either a
    // docker stop or a compensating compose up.
    let window = check_window(deadline);
    let restart = window.is_ok();
    let captured = match window {
        Ok(()) => copy.await,
        Err(error) => Err(error),
    };
    let resumed: Result<()> = async {
        if restart {
            original_services(root, item, running, false).await?;
            // A lost response is inconclusive. Observe every original service
            // independently before deciding whether it is safe to republish.
            let _ = output(
                crate::containers::compose_cmd(root, item).args([
                    "up",
                    "--detach",
                    "--no-recreate",
                    "--no-build",
                    "--pull",
                    "never",
                    "--wait",
                    "--wait-timeout",
                    "120",
                ]),
                165,
                256 * 1024,
            )
            .await;
        }
        original_services(root, item, running, true).await?;
        let mut current = item.clone();
        crate::containers::resolve_endpoints(&mut current).await?;
        runtime::verify_running(&current).await?;
        original_services(root, item, running, true).await?;
        let mut checked = item.clone();
        crate::containers::resolve_endpoints(&mut checked).await?;
        ensure!(
            checked.runtime == current.runtime,
            crate::language::Msg("server.backup.address")
        );
        if current.runtime != item.runtime {
            current.runtime.changed = now();
        }
        crate::routes::resume_after_copy(root, &current, routes).await
    }
    .await;
    resumed.map_err(|e| crate::language::Msg("server.backup.publication").because(e))?;
    captured
}

pub(super) enum Purpose<'a> {
    Backup(Option<&'a Value>),
    Transfer,
}

pub(super) async fn capture(
    root: &Path,
    item: &Deployment,
    folder: &Path,
    purpose: Purpose<'_>,
) -> Result<Snapshot> {
    let cfg = &item.config;
    let frozen = runtime::control_dir(root, item);
    let release = &item.runtime.release;
    let (source, plan, recorded) = self::frozen(root, item)?;
    let model = plan.model;
    let images = serde_json::to_vec(&recorded)?;
    // A transfer strips the installation identity from the archived copy
    // only. Pausing and resuming always persist the real source manifest.
    let mut archived = archive_copy(item, &source, &recorded)?;
    let deadline = match purpose {
        Purpose::Backup(end) => end,
        Purpose::Transfer => {
            archived = Cow::Owned(super::migration::transfer_copy(archived.into_owned()));
            None
        }
    };
    write_atomic(
        &folder.join("deployment.json"),
        serde_json::to_vec(archived.as_ref())?,
        0o600,
    )?;
    write_atomic(&folder.join("source.yaml"), source, 0o600)?;
    write_atomic(&folder.join("images.json"), images, 0o600)?;
    for name in ["outline.crt", "outline.key"] {
        if frozen.join(name).try_exists()? {
            write_atomic(&folder.join(name), regular(&frozen, name, 65536)?, 0o600)?;
        }
    }
    let key = cfg.runtime();
    let volumes = folder.join("volumes");
    let dumps = folder.join("dumps");
    fs::create_dir(&volumes)?;
    fs::create_dir(&dumps)?;
    let mut sources = BTreeMap::new();
    for name in model["volumes"]
        .as_object()
        .into_iter()
        .flat_map(|v| v.keys())
    {
        let label = format!("{key}_{name}");
        let record = crate::uninstall::volume_stamp(&key, &label).await?;
        sources.insert(name.clone(), record);
    }
    let running = live(item, &model).await?;
    // Validate every service, including stopped databases which cannot
    // supply a logical dump. No stop or compensating start before this.
    check_storage(&key, &model, &recorded, &running, &cfg.template).await?;
    check_live_sources(&key, &model, &running, &docker).await?;
    let engine = |name: &str| database(field(&model["services"][name], "image"));
    // Validate all derived filenames before suspending any route or service.
    for name in running.keys() {
        if let Some(db) = engine(name) {
            dump_name(name, db)?;
        }
    }
    let mut exports = Vec::new();
    with_paused_routes(root, item, &running, deadline, async {
        stop(
            running
                .iter()
                .filter(|(k, _)| engine(k).is_none())
                .map(|(_, v)| v.as_str())
                .collect(),
        )
        .await?;
        for (name, container) in &running {
            if let Some(db) = engine(name) {
                exports.push(dump(name, container, db, &dumps).await?);
            }
        }
        stop(
            running
                .iter()
                .filter(|(k, _)| engine(k).is_some())
                .map(|(_, v)| v.as_str())
                .collect(),
        )
        .await?;
        for (name, (stamp, source)) in &sources {
            let label = format!("{key}_{name}");
            source_writers(&label, &running, SourceCheck::BeforeCopy, &docker).await?;
            ensure!(
                crate::uninstall::volume_stamp(&key, &label).await?.0 == *stamp,
                crate::language::Msg("server.backup.volume_replaced")
            );
            copy_tree(source, &volumes.join(name)).await?;
            assert_stopped(&label).await?;
        }
        Ok(())
    })
    .await?;
    exports.extend(tokio::task::spawn_blocking(move || sqlite_dumps(&volumes, &dumps)).await??);
    let raw = output(
        program("/usr/bin/du")
            .args(["--summarize", "--bytes", "--"])
            .arg(folder),
        300,
        4096,
    )
    .await?;
    let size = std::str::from_utf8(&raw)?
        .split_whitespace()
        .next()
        .ok_or(crate::language::Msg("server.backup.size"))?
        .parse::<u64>()?;
    Ok(Snapshot {
        id: cfg.id(),
        release: release.clone(),
        fingerprint: archived.fingerprint()?,
        created: now(),
        volumes: sources.into_keys().collect(),
        exports,
        bytes: size,
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "../tests/cases/backup_publication.rs"]
mod publication_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sql_export_keeps_the_complete_service_name_at_compose_boundaries() -> Result<()> {
        let mut files = BTreeSet::new();
        for db in ["postgres", "mariadb"] {
            for width in [51, 52, 53, 64] {
                let name = "s".repeat(width);
                let cfg: crate::deploy::Config = serde_json::from_value(json!({
                    "project":"site","instance":"prod","service":"web","method":"compose","source":"compose.yaml"
                }))?;
                let yaml = format!(
                    "services:\n  web: {{image: nginx:alpine}}\n  {name}: {{image: {db}:latest}}\n"
                );
                let plan = crate::compose::plan(yaml.as_bytes(), &cfg, "preview")?;
                assert_eq!(
                    database(field(&plan.model["services"][&name], "image")),
                    Some(db)
                );
                let file = dump_name(&name, db)?;
                assert_eq!(file, format!("{name}-{db}.sql"));
                assert!(files.insert(file.clone()));
                let row = Snapshot {
                    id: cfg.id(),
                    release: "d".repeat(32),
                    fingerprint: digest("deployment"),
                    created: 1,
                    exports: vec![file, "sqlite-1.db".into()],
                    ..Default::default()
                };
                serde_json::from_slice::<Snapshot>(&serde_json::to_vec(&row)?)?.validate()?;
            }
            for name in ["..", "../outside", "/absolute", "a/b", &"s".repeat(65)] {
                assert!(dump_name(name, db).is_err());
            }
        }
        assert!(validate_export(&format!("{}-other.sql", "x".repeat(64))).is_err());
        assert!(dump_name("site", "../path").is_err());
        Ok(())
    }

    #[test]
    fn backup_and_transfer_do_not_capture_an_unconfirmed_release() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let item = Deployment {
            config: serde_json::from_value(
                json!({"project":"foo","instance":"prod","method":"compose","source":"compose.yaml","service":"web"}),
            )?,
            runtime: crate::deploy::Runtime {
                publication_pending: true,
                recovery: "replace".into(),
                ..Default::default()
            },
        };
        let reason = frozen(temp.path(), &item)
            .err()
            .context("unexpected snapshot")?;
        assert_eq!(
            crate::problem::presentation(&reason).unwrap().key,
            "server.backup.reconcile"
        );
        assert!(reason.to_string().contains("Reconcile the source instance"));
        Ok(())
    }

    #[tokio::test]
    async fn stale_volume_filter_requires_exact_stop_and_a_fresh_empty_result() -> Result<()> {
        let own = "1".repeat(64);
        let other = "2".repeat(64);
        let managed = BTreeMap::from([("web".to_owned(), own.clone())]);
        for (stage, first, inspected, second, accepted, expected_reads) in [
            (SourceCheck::BeforeStop, own.as_str(), "", "", true, 1),
            (SourceCheck::BeforeStop, other.as_str(), "", "", false, 1),
            (SourceCheck::BeforeCopy, "", "", "", true, 1),
            (SourceCheck::BeforeCopy, &other, "", "", false, 1),
            (
                SourceCheck::BeforeCopy,
                &own,
                "running true false 235",
                "",
                false,
                2,
            ),
            (
                SourceCheck::BeforeCopy,
                &own,
                "restarting false true 0",
                "",
                false,
                2,
            ),
            (
                SourceCheck::BeforeCopy,
                &own,
                "exited false false 0",
                &own,
                false,
                3,
            ),
            (
                SourceCheck::BeforeCopy,
                &own,
                "exited false false 0",
                &other,
                false,
                3,
            ),
            (
                SourceCheck::BeforeCopy,
                &own,
                "exited false false 0",
                "",
                true,
                3,
            ),
        ] {
            let reads = std::cell::Cell::new(0);
            let run = async |args: &[&str]| {
                let n = reads.get() + 1;
                reads.set(n);
                if n == 2 {
                    assert_eq!(&args[..2], ["container", "inspect"]);
                    assert_eq!(args.last(), Some(&own.as_str()));
                    return Ok(format!("{own} {inspected}"));
                }
                assert_eq!(
                    args,
                    [
                        "ps",
                        "--no-trunc",
                        "--filter",
                        "volume=site_data",
                        "--quiet"
                    ]
                );
                Ok(if n == 1 { first } else { second }.to_owned())
            };
            assert_eq!(
                source_writers("site_data", &managed, stage, &run)
                    .await
                    .is_ok(),
                accepted
            );
            assert_eq!(reads.get(), expected_reads);
        }
        Ok(())
    }

    #[test]
    fn only_docker_hub_sql_aliases_and_the_known_immich_image_get_database_probes() {
        for engine in ["postgres", "mariadb"] {
            for name in [
                engine.to_owned(),
                format!("library/{engine}"),
                format!("docker.io/{engine}"),
                format!("docker.io/library/{engine}"),
                format!("index.docker.io/{engine}"),
                format!("index.docker.io/library/{engine}"),
            ] {
                for suffix in [
                    "",
                    ":17.2-alpine",
                    "@sha256:0123456789",
                    ":stable@sha256:aabbcc",
                ] {
                    let image = format!("{name}{suffix}");
                    assert_eq!(database(&image), Some(engine), "{image}");
                }
            }
            for other in [
                "team",
                "docker.io/team",
                "registry.example:5000/library",
                "localhost",
            ] {
                assert_eq!(database(&format!("{other}/{engine}:stable")), None);
            }
        }
        assert_eq!(database("ghcr.io/immich-app/postgres:17"), Some("postgres"));
        assert_eq!(database("ghcr.io/other/postgres:17"), None);
    }

    #[test]
    fn only_known_read_only_template_configs_are_exempt_from_the_volume_check() {
        let target = "/etc/headscale/config.yaml";
        let service = json!({"configs":[{"source":"control","target":target}]});
        let mut mount = json!({"Type":"bind","Destination":target,"RW":false});
        assert!(managed_config("headscale", &service, &mount));
        assert!(!managed_config("", &service, &mount));
        assert!(!managed_config("headscale", &json!({}), &mount));
        mount["RW"] = json!(true);
        assert!(!managed_config("headscale", &service, &mount));
        mount["RW"] = json!(false);
        mount["Destination"] = json!("/var/lib/headscale");
        assert!(!managed_config("headscale", &service, &mount));
    }
    #[tokio::test]
    async fn database_directory_is_checked_against_the_actual_server_before_stopping() -> Result<()>
    {
        let id = "d".repeat(64);
        for (engine, answer, wrong) in [
            (
                "postgres",
                "/var/lib/postgresql/18/docker|123",
                "/var/lib/postgresql-old|123",
            ),
            ("mariadb", "/var/lib/mysql/", "/opt/other/"),
        ] {
            let service = json!({"image":format!("docker.io/{engine}:latest"),
                "volumes":[format!("sql:/var/lib/{}:rw",if engine=="postgres" {"postgresql"}else{"mysql"})]});
            let probe = async |args: &[&str]| {
                assert_eq!(&args[..4], ["exec", id.as_str(), "sh", "-ec"]);
                assert!(args[4].contains(if engine == "postgres" {
                    "pg_control_system()"
                } else {
                    "SELECT @@datadir"
                }));
                Ok(answer.to_owned())
            };
            assert_eq!(database_check(engine, &service, &id, &probe).await?, answer);
            let result =
                database_check(engine, &service, &id, &async |_| Ok(wrong.to_owned())).await;
            assert!(result.is_err());
            assert!(!result.unwrap_err().to_string().contains(wrong));
            let failed =
                database_check(engine, &service, &id, &async |_| bail!("no connection")).await;
            assert!(failed.is_err());
        }
        let nested = json!({"volumes":["outer:/var/lib","cluster:/var/lib/postgresql"]});
        assert_eq!(
            database_volume(&nested, "/var/lib/postgresql/17/docker")?,
            ("cluster", Path::new("17/docker"))
        );
        assert!(database_volume(&nested, "/var/lib/../etc").is_err());
        Ok(())
    }
    #[test]
    fn scheduled_backup_does_not_start_outside_the_window() -> Result<()> {
        check_window(None)?;
        check_window(Some(&json!(now() + 300)))?;
        for invalid in [json!(now() - 1), json!(null), json!("300")] {
            assert_eq!(
                check_window(Some(&invalid)).unwrap_err().to_string(),
                "The backup start window has closed"
            );
        }
        Ok(())
    }

    #[test]
    fn read_sqlite_export_and_ignore_unrelated_links() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("files");
        let out = root.path().join("dumps");
        fs::create_dir(&dir)?;
        fs::create_dir(&out)?;
        let db = rusqlite::Connection::open(dir.join("app.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL;CREATE TABLE test(v TEXT);INSERT INTO test VALUES('from-volume');")?;
        std::os::unix::fs::symlink(dir.join("app.sqlite"), dir.join("linked"))?;
        let exports = sqlite_dumps(&dir, &out)?;
        assert_eq!(exports, vec!["sqlite-1.db"]);
        let restored = rusqlite::Connection::open(out.join(&exports[0]))?;
        assert_eq!(
            restored.query_row("SELECT v FROM test", [], |r| r.get::<_, String>(0))?,
            "from-volume"
        );
        assert_eq!(database("postgres:17.2-alpine"), Some("postgres"));
        assert_eq!(database("mariadb:11"), Some("mariadb"));
        assert_eq!(database("example.org/user/postgres:17"), None);
        Ok(())
    }
    #[tokio::test]
    async fn dump_target_is_validated_before_the_docker_call() -> Result<()> {
        let root = tempfile::tempdir()?;
        let error = dump("../foreign", "none", "postgres", root.path())
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.team.invalid_name"
        );
        for (tag, expected) in [
            ("en", "Invalid name"),
            ("ru", "Недопустимое имя"),
            ("de", "Ungültiger Name"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    assert_eq!(error.to_string(), expected);
                })
                .await;
        }
        Ok(())
    }
}
