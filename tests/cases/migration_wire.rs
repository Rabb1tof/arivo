//! Exercise the real restic stream, including its acknowledgement and data
//! checks. Use SQLite and a loopback HTTP handler instead of requiring a
//! Docker daemon, systemd or root privileges on a developer's machine.
use super::*;

pub(crate) fn enabled() -> bool {
    store::restic().is_file()
}

#[test]
fn temporary_migration_keeps_rc1_payloads_and_never_transfers_a_schedule_identity() -> Result<()> {
    let mut origin: Deployment = serde_json::from_value(json!({
        "config":{"project":"demo","instance":"prod","method":"compose","service":"web","source":"compose.yaml"},
        "runtime":{"release":"a".repeat(32),"running":true,"targets":["docker:web"],"revision":"","changed":42}
    }))?;
    let legacy = serde_json::to_value(&origin)?;
    assert!(legacy["runtime"].get("lineage").is_none());
    let fingerprint = origin.fingerprint()?;
    assert_eq!(origin.runtime.lineage(), origin.runtime.release);
    origin.runtime.lineage = "b".repeat(32);
    let copy = transfer_copy(origin.clone());
    assert_eq!(serde_json::to_value(&copy)?, legacy);
    assert_eq!(copy.fingerprint()?, fingerprint);
    assert_ne!(copy.fingerprint()?, origin.fingerprint()?);
    let empty: Snapshot =
        serde_json::from_value(json!({"id":"demo:prod","release":"a".repeat(32),
        "fingerprint":fingerprint,"created":42,"volumes":[],"exports":[],"bytes":42}))?;
    let ticket = serde_json::to_value(&empty)?;
    for key in ["lineage", "verification", "retention_pending"] {
        assert!(ticket.get(key).is_none());
    }
    Ok(())
}

#[test]
fn catalog_backup_and_transfer_match_the_legacy_fingerprint_without_losing_image_proof()
-> Result<()> {
    let source = crate::templates::source("filebrowser")?;
    let image = format!("sha256:{}", "a".repeat(64));
    let images = BTreeMap::from([("app".to_owned(), image.clone())]);
    let legacy: Deployment = serde_json::from_value(json!({
        "config":{"project":"site","instance":"prod","method":"compose","service":"app",
            "template":"filebrowser","template_hash":digest(source),
            "source":"templates/filebrowser/compose.yaml","port":8080},
        "runtime":{"release":"b".repeat(32),"lineage":"c".repeat(32),
            "registry_manifests":{"app":format!("sha256:{}", "d".repeat(64))},
            "targets":["docker:site-app"],"running":true,"changed":42,"revision":""}
    }))?;
    let mut active = legacy.clone();
    active.runtime.template_image_id = Some(image.clone());
    let original = active.fingerprint()?;
    let copy = data::archive_copy(&active, source, &images)?;
    let wire = serde_json::to_value(copy.as_ref())?;
    assert!(wire["runtime"].get("template_image_id").is_none());
    assert!(wire["config"].get("image_tag").is_none());
    assert_eq!(
        serde_json::to_vec(copy.as_ref())?,
        serde_json::to_vec(&legacy)?
    );
    assert_eq!(copy.fingerprint()?, legacy.fingerprint()?);
    assert_ne!(copy.fingerprint()?, original);
    let basis = data_state(&active, source, &images)?;
    assert_eq!(basis, data_state(&copy, source, &images)?);
    assert_eq!(basis, data_state(&legacy, source, &images)?);
    let wrong = BTreeMap::from([("app".to_owned(), format!("sha256:{}", "f".repeat(64)))]);
    assert_ne!(basis, data_state(&copy, source, &wrong)?);
    let mut group = images.clone();
    group.insert("companion".into(), format!("sha256:{}", "e".repeat(64)));
    assert_ne!(basis, data_state(&copy, source, &group)?);
    assert_ne!(basis, data_state(&copy, b"other recipe", &images)?);
    let moved = transfer_copy(copy.into_owned());
    assert_eq!(moved.fingerprint()?, transfer_copy(legacy).fingerprint()?);
    assert!(moved.runtime.lineage.is_empty());
    assert_eq!(
        moved.runtime.registry_manifests,
        active.runtime.registry_manifests
    );
    assert_eq!(active.fingerprint()?, original);

    for rejected in [&wrong, &BTreeMap::new()] {
        assert!(data::archive_copy(&active, source, rejected).is_err());
        assert!(data_state(&active, source, rejected).is_err());
    }
    assert!(data::archive_copy(&active, b"different recipe", &images).is_err());
    assert_eq!(active.fingerprint()?, original);

    active.config.image_tag = Some("latest".into());
    let selected = data::archive_copy(&active, source, &images)?;
    assert_eq!(selected.fingerprint()?, active.fingerprint()?);
    assert_ne!(data_state(&selected, source, &images)?, basis);
    let moved = transfer_copy(selected.into_owned());
    assert_eq!(moved.config.image_tag.as_deref(), Some("latest"));
    assert_eq!(moved.runtime.template_image_id, Some(image));
    assert_eq!(
        moved.runtime.registry_manifests,
        active.runtime.registry_manifests
    );
    assert!(moved.runtime.lineage.is_empty());
    assert!(data::archive_copy(&active, source, &wrong).is_err());
    Ok(())
}

pub(crate) async fn source(stream: &mut UnixStream, input: Value) -> Result<()> {
    let info: Source = serde_json::from_value(input)?;
    let server = tempfile::tempdir()?;
    let dir = stage(server.path())?;
    let data = dir.path().join("volumes/data");
    fs::create_dir_all(&data)?;
    {
        let db = rusqlite::Connection::open(data.join("store.sqlite"))?;
        db.execute_batch("CREATE TABLE sample(i INTEGER,v BLOB);INSERT INTO sample VALUES(42,randomblob(1048576));")?;
    }
    fs::write(data.join("auth"), "do-not-persist-application-key")?;
    let row = Snapshot {
        id: info.request.id.clone(),
        release: info.release.clone(),
        fingerprint: "a".repeat(64),
        created: now(),
        volumes: vec!["data".into()],
        bytes: info.bytes,
        ..Default::default()
    };
    let mut armed = false;
    let finished = upload(server.path(), &info, stream, &mut armed, dir, row).await?;
    ensure!(finished && armed, "No receipt");
    send(stream, json!({"finished":finished,"source_running":true})).await
}

pub(crate) async fn destination(stream: &mut UnixStream, mut input: Value) -> Result<()> {
    use axum::{Router, routing::get};
    let server = tempfile::tempdir()?;
    let info: Source = serde_json::from_value(input["source"].take())?;
    let ticket: Ticket = serde_json::from_value(input["ticket"].take())?;
    let dir = receive_snapshot(server.path(), stream, &info, &ticket)
        .await?
        .context("Interrupted")?;
    let files = dir.path().join("volumes/data");
    assert_eq!(
        fs::read_to_string(files.join("auth"))?,
        "do-not-persist-application-key"
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let app = Router::new().route(
        "/probe",
        get(move || async move {
            let db = rusqlite::Connection::open_with_flags(
                files.join("store.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .expect("fixture database");
            db.query_row("SELECT i || '/' || length(v) FROM sample", [], |row| {
                row.get::<_, String>(0)
            })
            .expect("fixture proof")
        }),
    );
    let service = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let result = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?
        .get(format!("http://{addr}/probe"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    service.abort();
    assert_eq!(result, "42/1048576");
    let checks = json!({"isolated":true,"volumes":1,"databases":1,"port":addr.port()});
    send(stream, json!({"ready":true,"checks":checks})).await?;
    ensure!(receive(stream).await?["op"] == "commit", "Missing commit");
    send(
        stream,
        json!({"committed":true,"id":info.request.target,"release":"a".repeat(32),"checks":checks}),
    )
    .await
}
