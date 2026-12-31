//! All files, including the restic repository, live below an isolated test root.
use super::*;

fn deployment() -> Result<Deployment> {
    Ok(Deployment {
        config: serde_json::from_value(json!({"project":"demo","instance":"prod","service":"web",
            "method":"compose","source":"compose.yaml","compose_yaml":"services: {web: {image: alpine:3}}"}))?,
        runtime: crate::deploy::Runtime {
            release: "a".repeat(32),
            endpoint: Some("172.18.0.4:8080".into()),
            running: true,
            ..Default::default()
        },
    })
}

fn row(item: &Deployment, n: i64, valid: bool) -> Result<Snapshot> {
    let created = now() - 90 + n;
    Ok(Snapshot {
        id: item.config.id(),
        release: item.runtime.release.clone(),
        lineage: item.runtime.lineage().into(),
        fingerprint: item.fingerprint()?,
        snapshot: digest(n.to_string()),
        created,
        checked: if valid { created + 1 } else { 0 },
        verification: valid.then_some(Verification {
            archive: created,
            services: created,
            data: created + 1,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn local_repo(root: &Path, keep: u16) -> Result<Repository> {
    let s = json!({"kind":"local","namespace":"sandbox","password":"isolated-test-password","keep":keep});
    write_atomic(&work(root)?.join(SETTINGS), serde_json::to_vec(&s)?, 0o600)?;
    Repository::open(root)
}

#[test]
fn retention_keeps_the_most_recent_success_even_after_a_failed_retry() -> Result<()> {
    let app = deployment()?;
    let mut rows = vec![
        row(&app, 4, false)?,
        row(&app, 3, false)?,
        row(&app, 2, true)?,
        row(&app, 1, true)?,
    ];
    rows[2].verification = None;
    for keep in [1, 2] {
        let old = expired(&rows, &rows[0], keep);
        assert!(!old.contains(rows[2].snapshot.as_str()));
    }
    Ok(())
}

#[tokio::test]
async fn retention_refuses_a_sixth_trial_before_invalidating_the_previous_proof() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let repo = local_repo(root, 1)?;
    let app = deployment()?;
    let good = row(&app, 1, true)?;
    repo.save(std::slice::from_ref(&good))?;
    for _ in 0..5 {
        let key = format!("arivo-check-{}", uuid::Uuid::new_v4().simple());
        let path = work(root)?.join(&key);
        fs::create_dir(&path)?;
        write_atomic(
            &path.join("trial.json"),
            serde_json::to_vec(&json!({"key":key,
            "id":good.id,"created":good.created,"snapshot":good.snapshot,"volumes":[],"tags":[]}))?,
            0o600,
        )?;
    }
    let request = json!({"id":good.id,"snapshot":good.snapshot,"keep":true,"confirm":true});
    let blocked = execute(root, "backup-verify", &request).await.unwrap_err();
    assert!(repo.select(&good.id, &good.snapshot)?.verified());
    assert_eq!(
        crate::problem::presentation(&blocked).unwrap().key,
        "server.backup.trial_limit"
    );
    for tag in ["en", "de", "ru"] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let error = execute(root, "backup-verify", &request).await.unwrap_err();
                assert_eq!(
                    error.to_string(),
                    crate::language::Msg("server.backup.trial_limit").to_string()
                );
                assert!(repo.select(&good.id, &good.snapshot)?.verified());
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn retention_failure_does_not_reverse_a_successful_restore() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let repo = local_repo(temp.path(), 1)?;
    let app = deployment()?;
    let mut next = row(&app, 2, true)?;
    next.checked = 0;
    next.verification.as_mut().unwrap().data = 0;
    repo.save(&[next.clone(), row(&app, 1, true)?])?;
    // No repository was initialized. The retention scan must fail after
    // recording success, without converting that success into an error.
    let reply = repo.verified(&mut next, true).await;
    assert!(repo.select(&next.id, &next.snapshot)?.verified());
    assert!(reply.is_ok());
    assert!(next.retention_pending && repo.select(&next.id, &next.snapshot)?.retention_pending);
    assert!(next.public()["warning"].is_string());
    assert_eq!(
        require_verified(temp.path(), &app, false).await?,
        next.snapshot
    );
    Ok(())
}

#[tokio::test]
async fn retention_ignores_only_changed_internal_addresses_in_applicability() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let repo = local_repo(root, 1)?;
    let mut app = deployment()?;
    let yaml = app.config.compose_yaml.clone();
    let images = BTreeMap::from([("web".to_string(), format!("sha256:{}", "1".repeat(64)))]);
    let control = runtime::control_dir(root, &app);
    fs::create_dir_all(&control)?;
    let plan = crate::compose::plan(yaml.as_bytes(), &app.config, &app.runtime.release[..12])?;
    write_atomic(&control.join("compose-source.yaml"), &yaml, 0o600)?;
    write_atomic(
        &control.join("compose.json"),
        serde_json::to_vec(&plan.model)?,
        0o600,
    )?;
    write_atomic(
        &control.join("compose-images.json"),
        serde_json::to_vec(&images)?,
        0o600,
    )?;
    let mut good = row(&app, 2, true)?;
    good.verification.as_mut().unwrap().basis = data_state(&app, yaml.as_bytes(), &images)?;
    repo.save(std::slice::from_ref(&good))?;
    require_verified(root, &app, false).await?;
    app.runtime.endpoint = Some("172.18.0.11:8080".into());
    app.runtime.changed += 1;
    assert_eq!(require_verified(root, &app, false).await?, good.snapshot);
    assert!(good.public()["verification"].get("basis").is_none());
    let mut changed = app.clone();
    changed.runtime.endpoint = Some("172.18.0.11:8081".into());
    assert!(require_verified(root, &changed, false).await.is_err());
    changed = app.clone();
    changed.config.env.insert("VALUE".into(), "new".into());
    assert!(require_verified(root, &changed, false).await.is_err());
    changed = app.clone();
    changed.runtime.lineage = "b".repeat(32);
    assert!(require_verified(root, &changed, false).await.is_err());
    let other = BTreeMap::from([("web".to_string(), format!("sha256:{}", "2".repeat(64)))]);
    write_atomic(
        &control.join("compose-images.json"),
        serde_json::to_vec(&other)?,
        0o600,
    )?;
    assert!(require_verified(root, &app, false).await.is_err());
    write_atomic(
        &control.join("compose-images.json"),
        serde_json::to_vec(&images)?,
        0o600,
    )?;
    let next = b"services: {web: {image: alpine:3, volumes: [pages:/data]}}\nvolumes: {pages: {}}";
    let plan = crate::compose::plan(next, &app.config, &app.runtime.release[..12])?;
    write_atomic(&control.join("compose-source.yaml"), next, 0o600)?;
    write_atomic(
        &control.join("compose.json"),
        serde_json::to_vec(&plan.model)?,
        0o600,
    )?;
    assert!(require_verified(root, &app, false).await.is_err());
    Ok(())
}

async fn put_marker(
    root: &Path,
    repo: &Repository,
    app: &Deployment,
    sequence: i64,
) -> Result<Snapshot> {
    let staging = stage(root)?;
    write_atomic(&staging.path().join("proof"), sequence.to_string(), 0o600)?;
    let mut entry = row(app, sequence, false)?;
    entry.snapshot.clear();
    repo.archive(staging.path(), entry).await
}

async fn read_marker(
    root: &Path,
    repo: &Repository,
    entry: &Snapshot,
    sequence: i64,
) -> Result<()> {
    let restored = stage(root)?;
    repo.unpack(entry, restored.path()).await?;
    assert_eq!(
        regular(restored.path(), "proof", 64)?,
        sequence.to_string().as_bytes()
    );
    Ok(())
}

#[tokio::test]
async fn project_update_review_survives_its_own_verified_copy_after_an_address_swap() -> Result<()>
{
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut app = deployment()?;
    let id = app.config.id();
    app.config.compose_yaml="services: {web: {image: web:local, pull_policy: never, volumes: [data:/data]}, api: {image: api:local, pull_policy: never}}\nvolumes: {data: {}}".into();
    app.runtime
        .path_targets
        .insert("/api".into(), "172.18.0.5:9000".into());
    let control = runtime::control_dir(root, &app);
    fs::create_dir_all(&control)?;
    let source = app.config.compose_yaml.as_bytes();
    let mut model = crate::compose::plan(source, &app.config, &app.runtime.release[..12])?.model;
    model["services"]["web"]["image"] = json!("installed-web");
    model["services"]["api"]["image"] = json!("installed-api");
    let image = |c: &str| format!("sha256:{}", c.repeat(64));
    let images = json!({"web":image("1"),"api":image("2")});
    write_atomic(
        &control.join("compose.json"),
        serde_json::to_vec(&model)?,
        0o600,
    )?;
    write_atomic(
        &control.join("compose-images.json"),
        serde_json::to_vec(&images)?,
        0o600,
    )?;
    runtime::save(root, &app)?;
    // Docker inspection is scoped to the task. The two preview calls, local
    // encrypted archive, marker read, verification receipt and update gate
    // are real. No system daemon or public registry is contacted.
    fs::write(
        root.join("docker.sh"),
        format!(
            r#"set -eu
case "$*" in
    "image inspect -- installed-web") echo '[{{"Id":"{}"}}]' ;;
    "image inspect -- web:local") echo '[{{"Id":"{}"}}]' ;;
    "image inspect -- installed-api"|"image inspect -- api:local"|"image inspect -- sha256:"*) echo '[{{"Id":"{}"}}]' ;;
    *) exit 2 ;;
esac
"#,
            image("1"),
            image("3"),
            image("2")
        ),
    )?;
    runtime::lifecycle_tests::SANDBOX
        .scope(root.into(), async {
            let draft = crate::versions::batch(root, &id, false, true).await?;
            assert!(draft["care_basis"].is_string() && draft["changed"] == true);
            assert_eq!(draft["backup"], "");
            assert!(!root.join("recovery").exists());
            let repo = local_repo(root, 2)?;
            output(
                repo.command().args(["init", "--repository-version", "2"]),
                180,
                16384,
            )
            .await?;
            let basis = recovery_basis(root, &app)?;
            let mut saved = put_marker(root, &repo, &app, 42).await?;
            app.runtime.endpoint = Some("172.18.0.5:8080".into());
            app.runtime
                .path_targets
                .insert("/api".into(), "172.18.0.4:9000".into());
            app.runtime.changed += 1;
            runtime::save(root, &app)?;
            assert!(
                crate::versions::batch(root, &id, false, false)
                    .await
                    .is_err()
            );
            read_marker(root, &repo, &saved, 42).await?;
            saved.verification = Some(Verification {
                archive: now(),
                services: now(),
                basis,
                ..Default::default()
            });
            repo.verified(&mut saved, true).await?;
            let apply = crate::versions::batch(root, &id, true, false).await?;
            assert_eq!(apply["backup"], saved.snapshot);
            assert_eq!(apply["check"], draft["check"]);
            assert_eq!(apply["care_basis"], draft["care_basis"]);
            assert_ne!(apply["basis"], draft["basis"]);
            app.runtime.endpoint = Some("172.18.0.5:8081".into());
            runtime::save(root, &app)?;
            assert!(
                crate::versions::batch(root, &id, false, false)
                    .await
                    .is_err()
            );
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn unreadable_neighbor_cannot_block_a_good_snapshot_or_allow_retention() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let repo = local_repo(root, 1)?;
    output(
        repo.command().args(["init", "--repository-version", "2"]),
        180,
        16384,
    )
    .await?;
    let app = deployment()?;
    let orphan = put_marker(root, &repo, &app, 0).await?;
    output(
        repo.command().args(["forget", "--quiet", &orphan.snapshot]),
        180,
        16384,
    )
    .await?;
    repo.sync().await?;
    let good = put_marker(root, &repo, &app, 1).await?;
    // A real snapshot with a valid owner tag, but no arivo-info.json.
    let fragment = stage(root)?;
    fs::write(fragment.path().join("unrelated"), b"incomplete")?;
    let other = "other:prod";
    let tag = runtime::workload_id(other);
    let output_bytes = output(
        repo.command().current_dir(fragment.path()).args([
            "backup",
            "--json",
            "--host",
            &repo.settings.namespace,
            "--tag",
            TAG,
            "--tag",
            &tag,
            ".",
        ]),
        180,
        1024 * 1024,
    )
    .await?;
    let summary = String::from_utf8_lossy(&output_bytes)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|row| row["message_type"] == "summary")
        .context("missing restic summary")?;
    let bad = text(&summary, "snapshot_id")?;
    repo.prepare_archive().await?;
    assert_eq!(status(root, &json!({}))?["unreadable_snapshot"], bad);
    let visible = status(
        root,
        &json!({"id":good.id,"_backup_scope":{"all":false,"projects":[],"instances":[good.id],"denied":[]}}),
    )?;
    assert_eq!(visible["total"], 1);
    assert!(!visible.to_string().contains(bad));
    let mut next = put_marker(root, &repo, &app, 2).await?;
    assert!(next.retention_pending && !next.index_pending);
    let mut reopened = Repository::open(root)?;
    assert!(reopened.retry_retention(&mut next).await.is_err());
    reopened.settings.keep = 90;
    assert!(reopened.retry_retention(&mut next).await.is_err());
    let blobs = output(repo.command().args(["list", "blobs"]), 90, 65536).await?;
    assert!(String::from_utf8_lossy(&blobs).contains(&digest("0")));
    read_marker(root, &repo, &good, 1).await?;
    let intact = fs::read(repo.cache())?;
    for legacy in [true, false] {
        if legacy {
            let mut previous = good.clone();
            previous.checked = now();
            let contents = serde_json::to_vec(&[previous])?;
            write_atomic(&repo.cache(), &contents, 0o600)?;
            let keep = json!({"id":good.id,"snapshot":good.snapshot,"destination":repo.settings.destination,
                "keep":true,"confirm":true});
            assert!(execute(root, "backup-verify", &keep).await.is_err());
            assert_eq!(fs::read(repo.cache())?, contents);
        } else {
            fs::remove_file(repo.cache())?;
        }
        assert!(
            repo.for_verify(&good.id, &good.snapshot, false)
                .await
                .is_err()
        );
        let selected = repo.for_verify(&good.id, &good.snapshot, true).await?;
        assert!(!selected.checked_before() && selected.history_uncertain());
        assert_eq!(repo.entries()?.len(), 1);
        assert!(repo.select(other, &good.snapshot).is_err());
        assert!(repo.select(&good.id, bad).is_err());
    }
    read_marker(root, &repo, &next, 2).await?;
    // A provider can omit the bad ID on a later pass. Until storage has
    // explicitly been refreshed, a valid-looking subset cannot allow prune.
    write_atomic(&repo.cache(), intact, 0o600)?;
    output(repo.command().args(["forget", "--quiet", bad]), 180, 16384).await?;
    reopened.prepare_archive().await?;
    assert!(reopened.retry_retention(&mut next).await.is_err());
    let blobs = output(repo.command().args(["list", "blobs"]), 90, 65536).await?;
    assert!(String::from_utf8_lossy(&blobs).contains(&digest("0")));
    assert_eq!(status(root, &json!({}))?["unreadable_snapshot"], bad);
    let refreshed = execute(root, "backup-refresh", &json!({})).await?;
    assert_eq!(refreshed["total"], 2);
    assert!(refreshed.get("unreadable_snapshot").is_none());
    Ok(())
}

#[tokio::test]
async fn damaged_or_missing_index_preserves_unknown_history_until_a_newer_restore() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let repo = local_repo(root, 1)?;
    output(
        repo.command().args(["init", "--repository-version", "2"]),
        180,
        16384,
    )
    .await?;
    let app = deployment()?;
    fs::create_dir_all(runtime::control_dir(root, &app))?;
    runtime::save(root, &app)?;
    let mut a = put_marker(root, &repo, &app, 1).await?;
    a.verification = Some(Verification {
        archive: now(),
        services: now(),
        ..Default::default()
    });
    repo.verified(&mut a, true).await?;
    let b = put_marker(root, &repo, &app, 2).await?;
    let intact = repo.entries()?;
    assert!(intact[1].verified());
    let indexed: Value = serde_json::from_slice(&fs::read(repo.cache())?)?;
    let original = serde_json::to_value(&intact)?;
    assert!(indexed[0]["index_proof"].is_string());
    assert!(original[0].get("index_proof").is_none());
    assert!(original[0].get("history_known").is_none());
    // Correct old marks can be imported only after re-reading arivo-info.
    write_atomic(&repo.cache(), serde_json::to_vec(&original)?, 0o600)?;
    assert_eq!(status(root, &json!({}))?["index_error"], true);
    repo.prepare_archive().await?;
    assert!(repo.select(&a.id, &a.snapshot)?.verified());
    assert!(!repo.select(&b.id, &b.snapshot)?.verified());
    let mut damaged = serde_json::to_value(&intact)?;
    damaged[0]["fingerprint"] = json!("invalid");
    write_atomic(&repo.cache(), serde_json::to_vec(&damaged)?, 0o600)?;
    assert!(repo.prepare_archive().await.is_err());
    assert_eq!(status(root, &json!({}))?["index_error"], true);
    repo.sync().await?;
    assert!(repo.select(&a.id, &a.snapshot)?.history_uncertain());
    // Both syntactically valid truncation and total loss of the file can
    // happen before a scheduled backup with no explicit refresh.
    for rows in [&intact[..1], &intact[..0]] {
        repo.save(rows)?;
        repo.prepare_archive().await?;
        assert!(repo.select(&a.id, &a.snapshot)?.history_uncertain());
    }
    fs::remove_file(repo.cache())?;
    assert_eq!(status(root, &json!({}))?["index_error"], true);
    repo.prepare_archive().await?;
    let listed = status(root, &json!({}))?;
    assert_eq!(listed["instances"][0]["history_uncertain"], true);
    assert_eq!(listed["items"][1]["protected"], true);
    assert_eq!(listed["items"][1]["checked"], 0);
    // rc.2 may already have published a valid, complete reconstructed
    // array. Absence of both local proof and provenance is not evidence
    // that the remote snapshot was never verified.
    let mut legacy = repo.entries()?;
    for row in &mut legacy {
        row.history_known = None;
        assert_eq!(row.checked, 0);
    }
    write_atomic(&repo.cache(), serde_json::to_vec(&legacy)?, 0o600)?;
    repo.prepare_archive().await?;
    assert!(repo.select(&a.id, &a.snapshot)?.history_uncertain());
    // A valid JSON array is insufficient proof. Exercise both the former
    // format and a checksummed row with a valid but unrelated ID/lineage.
    for mut damaged in [original, indexed] {
        let mut wrong_lineage = damaged.clone();
        wrong_lineage[1]["lineage"] = json!("d".repeat(32));
        damaged[0]["snapshot"] = json!(a.snapshot);
        damaged[1]["snapshot"] = json!(b.snapshot);
        for contents in [wrong_lineage, damaged] {
            write_atomic(&repo.cache(), serde_json::to_vec(&contents)?, 0o600)?;
            assert!(repo.select(&b.id, &b.snapshot).is_err());
            repo.prepare_archive().await?;
            let rows = repo.entries()?;
            assert!(
                rows.iter()
                    .all(|row| row.lineage == a.lineage && !row.verified())
            );
            let recovered = repo.select(&a.id, &a.snapshot)?;
            assert!(recovered.history_uncertain());
            assert!(!repo.select(&b.id, &b.snapshot)?.checked_before());
            assert!(expired(&rows, &b, 1).is_empty());
        }
    }
    let first = put_marker(root, &repo, &app, 3).await?;
    assert!(!first.index_pending && !first.retention_pending);
    read_marker(root, &repo, &a, 1).await?;
    // A restart / reconnect to the same repository and a failed restore
    // cannot remove the hold. Nor can an explicit retry of an old prune.
    let repo = local_repo(root, 1)?;
    repo.sync().await?;
    let mut retry = repo.select(&b.id, &b.snapshot)?;
    retry.retention_pending = true;
    repo.record(&retry)?;
    assert!(repo.retry_retention(&mut retry).await.is_err());
    assert!(execute(root, "backup-verify", &json!({
        "id":first.id,"snapshot":first.snapshot,"confirm":true,"destination":repo.settings.destination
    })).await.is_err());
    put_marker(root, &repo, &app, 4).await?;
    let mut newest = put_marker(root, &repo, &app, 5).await?;
    assert_eq!(repo.sync().await?.len(), 5);
    read_marker(root, &repo, &a, 1).await?;
    read_marker(root, &repo, &newest, 5).await?;
    newest.verification = Some(Verification {
        archive: now(),
        services: now(),
        ..Default::default()
    });
    repo.verified(&mut newest, true).await?;
    assert!(!newest.retention_pending && newest.verified());
    let after = repo.sync().await?;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].snapshot, newest.snapshot);
    read_marker(root, &repo, &newest, 5).await?;
    // Both old rows can describe identical metadata while containing
    // different bytes. A legacy verification is ambiguous in this case.
    let staging = stage(root)?;
    write_atomic(&staging.path().join("proof"), "6", 0o600)?;
    let mut same_second = newest.clone();
    same_second.snapshot.clear();
    same_second.checked = 0;
    same_second.verification = None;
    let twin = repo.archive(staging.path(), same_second).await?;
    assert_ne!(twin.snapshot, newest.snapshot);
    assert!(twin.same_archive(&newest));
    let mut legacy = repo.entries()?;
    assert_eq!(legacy.len(), 2);
    legacy[0].snapshot.clone_from(&newest.snapshot);
    legacy[1].snapshot.clone_from(&twin.snapshot);
    write_atomic(&repo.cache(), serde_json::to_vec(&legacy)?, 0o600)?;
    repo.prepare_archive().await?;
    assert!(
        repo.entries()?
            .iter()
            .all(|item| item.history_uncertain() && !item.checked_before())
    );
    read_marker(root, &repo, &newest, 5).await?;
    read_marker(root, &repo, &twin, 6).await?;
    Ok(())
}

#[tokio::test]
async fn recovered_protection_distinguishes_histories_and_equal_seconds() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let repo = local_repo(temp.path(), 1)?;
    let app = deployment()?;
    let mut old = row(&app, 1, false)?;
    old.history_known = Some(false);
    let mut other = row(&app, 2, false)?;
    other.lineage = "f".repeat(32);
    other.history_known = Some(false);
    let mut restored = row(&app, 3, true)?;
    restored.created = old.created;
    let mut later = row(&app, 4, true)?;
    later.verification = None;
    later.checked = 0;
    repo.save(&[later.clone(), other.clone(), restored.clone(), old.clone()])?;
    repo.verified(&mut restored, false).await?;
    assert!(repo.select(&old.id, &old.snapshot)?.history_uncertain());
    assert!(expired(&repo.entries()?, &restored, 1).is_empty());
    later.verification = Some(Verification {
        archive: now(),
        services: now(),
        ..Default::default()
    });
    let mut changed = later.clone();
    changed.fingerprint = digest("different-deployment");
    assert!(repo.verified(&mut changed, false).await.is_err());
    assert!(repo.select(&old.id, &old.snapshot)?.history_uncertain());
    repo.verified(&mut later, false).await?;
    assert!(!repo.select(&old.id, &old.snapshot)?.history_uncertain());
    assert!(repo.select(&other.id, &other.snapshot)?.history_uncertain());
    assert_eq!(
        expired(&repo.entries()?, &later, 1),
        BTreeSet::from([old.snapshot.as_str(), restored.snapshot.as_str()])
    );
    Ok(())
}

#[tokio::test]
async fn restic_receipt_survives_failed_index_publication_and_retries_only_the_same_snapshot()
-> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut repo = local_repo(root, 1)?;
    output(
        repo.command().args(["init", "--repository-version", "2"]),
        180,
        16384,
    )
    .await?;
    let app = deployment()?;
    let original = repo.dir.clone();
    // The restic password and archive remain available. Only the index
    // publication will fail after restic has returned the snapshot ID.
    repo.dir = root.join("missing");
    let saved = put_marker(root, &repo, &app, 1).await?;
    assert!(saved.index_pending && !saved.retention_pending);
    assert!(valid_hash(&saved.snapshot));
    let response = saved.public();
    assert_eq!(response["index_pending"], true);
    assert_eq!(response["snapshot"], saved.snapshot);
    repo.dir = original;
    assert!(repo.entries()?.is_empty());
    let stale = json!({"id":saved.id,"snapshot":saved.snapshot,"confirm":true,"destination":"0".repeat(64)});
    assert!(execute(root, "backup-verify", &stale).await.is_err());
    assert!(repo.entries()?.is_empty());
    assert!(
        repo.for_verify(&saved.id, &saved.snapshot, false)
            .await
            .is_err()
    );
    let found = repo.for_verify(&saved.id, &saved.snapshot, true).await?;
    assert_eq!(status(root, &json!({}))?["partial_index"], true);
    assert!(found.history_uncertain() && !found.index_pending);
    assert!(
        repo.for_verify("other:prod", &saved.snapshot, true)
            .await
            .is_err()
    );
    assert_eq!(repo.sync().await?.len(), 1);
    read_marker(root, &repo, &found, 1).await?;
    Ok(())
}

#[tokio::test]
async fn retry_after_forget_and_refresh_prunes_unreferenced_data() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let repo = local_repo(root, 2)?;
    output(
        repo.command().args(["init", "--repository-version", "2"]),
        180,
        16384,
    )
    .await?;
    let app = deployment()?;
    fs::create_dir_all(runtime::control_dir(root, &app))?;
    runtime::save(root, &app)?;
    let dropped = put_marker(root, &repo, &app, 1).await?;
    let mut saved = put_marker(root, &repo, &app, 2).await?;
    saved.retention_pending = true;
    repo.record(&saved)?;
    // Simulate process loss after snapshot deletion, before garbage collection.
    output(
        repo.command()
            .args(["forget", "--quiet", &dropped.snapshot]),
        180,
        16384,
    )
    .await?;
    let before = output(repo.command().args(["list", "blobs"]), 90, 65536).await?;
    let unused = digest("1");
    assert!(String::from_utf8_lossy(&before).contains(&unused));
    // The catalog is valid JSON but omits a locally trusted snapshot.
    // Until explicit refresh a retry must not run even just the prune.
    assert!(repo.prepare_archive().await.is_err());
    assert!(repo.retry_retention(&mut saved).await.is_err());
    assert_eq!(repo.entries()?.len(), 2);
    let unchanged = output(repo.command().args(["list", "blobs"]), 90, 65536).await?;
    assert!(String::from_utf8_lossy(&unchanged).contains(&unused));
    let held = runtime::lock_raw(root)?;
    let release = async {
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(held);
    };
    let query = json!({});
    let ((), refresh) = tokio::join!(release, execute(root, "backup-refresh", &query));
    let refreshed = refresh?;
    assert_eq!(refreshed["total"], 1);
    assert_eq!(refreshed["items"][0]["retention_pending"], true);
    let retry = json!({"id":app.config.id(),"snapshot":saved.snapshot,"destination":repo.settings.destination,"confirm":true});
    let path = local(root).join("sandbox");
    let offline = local(root).join("offline");
    fs::rename(&path, &offline)?;
    // Saving a fresh successful check must carry forward unfinished cleanup
    // even though the refreshed index no longer contains any expired rows.
    saved.verification = Some(Verification {
        archive: now(),
        services: now(),
        ..Default::default()
    });
    repo.verified(&mut saved, true).await?;
    assert!(saved.verified() && saved.retention_pending);
    let unavailable = execute(root, "backup-trim", &retry).await;
    fs::rename(&offline, &path)?;
    assert!(
        unavailable.is_err(),
        "a missing repository cannot confirm prune"
    );
    assert!(repo.select(&saved.id, &saved.snapshot)?.retention_pending);
    let trimmed = execute(root, "backup-trim", &retry).await?;
    assert_eq!(trimmed["item"]["retention_pending"], false);
    assert_eq!(trimmed["item"]["checked"], saved.checked);
    let after = output(repo.command().args(["list", "blobs"]), 90, 65536).await?;
    assert!(!String::from_utf8_lossy(&after).contains(&unused));
    assert!(execute(root, "backup-trim", &retry).await.is_err());
    read_marker(root, &repo, &saved, 2).await?;
    Ok(())
}

#[tokio::test]
async fn real_restic_retains_a_failed_recheck_then_retries_only_expiry() -> Result<()> {
    if !restic().is_file() {
        return Ok(());
    }
    for keep in [1, 2] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let repo = local_repo(root, keep)?;
        output(
            repo.command().args(["init", "--repository-version", "2"]),
            180,
            16384,
        )
        .await?;
        let app = deployment()?;
        fs::create_dir_all(runtime::control_dir(root, &app))?;
        runtime::save(root, &app)?;
        let id = app.config.id();
        // The archive and marker read are real. Stand in only for the final
        // Compose check; no Docker command is invoked in this test.
        for n in 1..=2 {
            let mut receipt = put_marker(root, &repo, &app, n).await?;
            read_marker(root, &repo, &receipt, n).await?;
            receipt.verification = Some(Verification {
                archive: now(),
                services: now(),
                ..Default::default()
            });
            repo.verified(&mut receipt, true).await?;
            assert!(receipt.verified() && !receipt.retention_pending);
        }
        let b = repo.entries()?.remove(0);
        let verify = json!({"id":id,"snapshot":b.snapshot,"destination":repo.settings.destination,"confirm":true});
        let path = local(root).join("sandbox");
        let offline = local(root).join("offline");
        fs::rename(&path, &offline)?;
        let failed = execute(root, "backup-verify", &verify).await;
        fs::rename(&offline, &path)?;
        assert!(failed.is_err());
        let failed = repo.select(&id, &b.snapshot)?;
        assert!(failed.checked_before() && !failed.verified());
        assert!(failed.verification.is_none());
        // A readable archive without a deployment is not a valid data proof.
        assert!(execute(root, "backup-verify", &verify).await.is_err());
        let failed = repo.select(&id, &b.snapshot)?;
        assert!(failed.checked_before() && !failed.verified());
        assert!(failed.verification.as_ref().unwrap().archive > 0);
        assert_ne!(
            require_verified(root, &app, false).await.ok(),
            Some(b.snapshot.clone())
        );
        put_marker(root, &repo, &app, 3).await?;
        let mut d = put_marker(root, &repo, &app, 4).await?;
        let protected = repo.select(&id, &b.snapshot)?;
        read_marker(root, &repo, &protected, 2).await?;
        let status = execute(root, "backup-status", &json!({"id":id})).await?;
        let listed = status["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["snapshot"] == b.snapshot)
            .unwrap();
        assert!(listed["protected"] == true && listed["recheck"] == true && listed["checked"] == 0);
        read_marker(root, &repo, &d, 4).await?;
        d.verification = Some(Verification {
            archive: now(),
            services: now(),
            ..Default::default()
        });
        // Make restic unreachable only after proof, before retention.
        fs::rename(&path, &offline)?;
        let confirmed = repo.verified(&mut d, true).await;
        fs::rename(&offline, &path)?;
        confirmed?;
        assert!(d.verified() && d.retention_pending);
        let retry = json!({"id":id,"snapshot":d.snapshot,"destination":repo.settings.destination,"confirm":true});
        let mut stale = retry.clone();
        stale["destination"] = json!("f".repeat(64));
        assert!(execute(root, "backup-trim", &stale).await.is_err());
        assert!(
            execute(root, "backup-refresh", &json!({"retry_cleanup":true}))
                .await
                .is_err()
        );
        let refreshed = execute(root, "backup-refresh", &json!({})).await?;
        assert_eq!(refreshed["items"][0]["retention_pending"], true);
        assert!(repo.select(&id, &b.snapshot).is_ok());
        assert_eq!(require_verified(root, &app, true).await?, d.snapshot);
        let done = execute(root, "backup-trim", &retry).await?;
        assert_eq!(done["trimmed"], true);
        assert_eq!(done["item"]["retention_pending"], false);
        assert_eq!(done["item"]["checked"], d.checked);
        assert!(execute(root, "backup-trim", &retry).await.is_err());
        assert_eq!(repo.sync().await?.len(), usize::from(keep));
        assert!(repo.select(&id, &b.snapshot).is_err());
        read_marker(root, &repo, &repo.select(&id, &d.snapshot)?, 4).await?;
        // A replacement may reuse the visible name. Its retention cannot
        // remove older installations, even after an independent success.
        let mut other = app.clone();
        other.runtime.release = "f".repeat(32);
        let mut fresh = put_marker(root, &repo, &other, 5).await?;
        fresh.verification = Some(Verification {
            archive: now(),
            services: now(),
            ..Default::default()
        });
        repo.verified(&mut fresh, true).await?;
        assert_eq!(repo.sync().await?.len(), usize::from(keep) + 1);
        read_marker(root, &repo, &repo.select(&id, &d.snapshot)?, 4).await?;
    }
    Ok(())
}

#[tokio::test]
async fn backup_refresh_handles_a_brief_competing_lock_without_repeating_the_operation()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let held = runtime::lock_raw(root)?;
    let input = json!({"retry_cleanup":true});
    // This guard is checked only after acquiring the real deployment lock.
    // Reaching it must not start retention or access a repository.
    let attempt = execute(root, "backup-refresh", &input);
    tokio::pin!(attempt);
    assert!(
        tokio::time::timeout(Duration::from_millis(40), &mut attempt)
            .await
            .is_err()
    );
    drop(held);
    let error = tokio::time::timeout(Duration::from_secs(3), attempt)
        .await?
        .unwrap_err();
    assert_eq!(
        crate::problem::presentation(&error).unwrap().key,
        "server.backup.owner"
    );
    assert!(error.to_string().contains("separate decision"));
    let _job = runtime::lock_raw(root)?;
    let refused = tokio::time::timeout(
        Duration::from_secs(4),
        execute(root, "backup-refresh", &input),
    )
    .await?
    .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "A project operation is already in progress"
    );
    assert_eq!(crate::problem::code(&refused), "busy_project");
    let no_delay = tokio::time::timeout(
        Duration::from_millis(150),
        execute(root, "backup-create", &json!({})),
    )
    .await?
    .unwrap_err();
    assert_eq!(
        no_delay.to_string(),
        "A project operation is already in progress"
    );
    assert_eq!(crate::problem::code(&no_delay), "busy_project");
    Ok(())
}

#[test]
fn original_release_history_is_readable_but_never_pruned_by_a_replacement() -> Result<()> {
    let app = deployment()?;
    let old: Snapshot = serde_json::from_value(json!({
        "id":app.config.id(),"release":app.runtime.release,"fingerprint":app.fingerprint()?,
        "snapshot":digest("old"),"created":1,"checked":2,"volumes":[],"exports":[],"bytes":42,
        "verification":{"archive":1,"services":2,"data":2}
    }))?;
    assert!(old.verified() && old.lineage.is_empty());
    let latest = row(&app, 6, true)?;
    let previous = row(&app, 5, true)?;
    let history = [latest.clone(), previous.clone(), old];
    let eligible = expired(&history, &latest, 1);
    assert_eq!(eligible, BTreeSet::from([previous.snapshot.as_str()]));
    assert!(expired(&history, &history[2], 1).is_empty());
    Ok(())
}
