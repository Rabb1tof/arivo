use super::*;
use crate::util::digest;
use ed25519_dalek::{Signer, SigningKey};
use flate2::{Compression, write::GzEncoder};

#[test]
fn settings_and_switch_commands_require_the_installed_build() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let installed = root.join("arivo");
    let running = root.join("settings");
    fs::write(&installed, b"build 19")?;
    fs::hard_link(&installed, &running)?;
    let check = || check_command(root, &installed, &running);
    check()?;
    // The menu keeps running from its original inode during a manual rollback.
    let replacement = root.join("previous");
    fs::write(&replacement, b"build 18")?;
    fs::rename(&replacement, &installed)?;
    assert!(
        check().is_err(),
        "a stale menu must not write new permissions"
    );
    fs::copy(&running, &installed)?;
    check()?; // an exact copy is also valid
    let marker = root.join(switching::FILE);
    fs::write(&marker, b"{}")?;
    assert!(
        check().is_err(),
        "reject writes while startup is unconfirmed"
    );
    fs::remove_file(marker)?;
    check()?;
    fs::remove_file(&installed)?;
    assert!(check().is_err());
    Ok(())
}

#[tokio::test]
async fn timed_out_stop_allows_a_healthy_new_binary_to_finish_only_with_its_predecessor()
-> Result<()> {
    for rollback in [false, true] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let working = tempfile::Builder::new()
            .prefix("update-")
            .tempdir_in(root)?;
        let stage = working.path().to_owned();
        let saved = stage.join("before");
        let binary = root.join("installed");
        let previous = root.join("previous");
        let db = root.join("arivo.sqlite");
        fs::write(&db, "A data")?;
        fs::write(&binary, "A")?;
        snapshot(&previous, &binary, root)?;
        mark_compatible(&previous)?;
        fs::write(&db, "B data")?;
        fs::write(&binary, "B")?;
        snapshot(&saved, &binary, root)?;
        mark_compatible(&saved)?;
        let next = if rollback {
            previous.join("arivo")
        } else {
            fs::write(stage.join("new"), "C")?;
            stage.join("new")
        };
        let id = Uuid::new_v4();
        switching::begin(root, &stage, id, &next, rollback)?;
        copy_binary(&next, &binary)?;
        fs::write(&db, "live changes")?;
        switching::promoting(root, &stage)?;
        let failure = recover(root, working, async { bail!("stop timeout") }, |_| {
            panic!("must not restore on timeout")
        })
        .await
        .unwrap_err();
        record_failure(root, id, &failure)?;
        assert!(format!("{failure:#}").contains("stop timeout"));
        assert!(!failure.to_string().contains("stop timeout"));
        assert!(check_target(&previous, None).is_err());
        assert_eq!(
            fs::read(root.join("update-recovery/arivo.sqlite"))?,
            b"B data"
        );
        let installed = fs::read(&binary)?;
        fs::write(&binary, "unrelated")?;
        assert!(switching::finish(root, &binary).is_err());
        fs::write(&binary, &installed)?;
        fs::write(root.join("update-recovery/arivo.sqlite"), "partial")?;
        assert!(switching::finish(root, &binary).is_err());
        assert!(switching::guard(root).is_err());
        assert_eq!(fs::read(&db)?, b"live changes");
        fs::write(root.join("update-recovery/arivo.sqlite"), "B data")?;
        // Simulate the later health probe succeeding. Reconciliation may
        // rotate the verified snapshot but must never touch a running DB.
        switching::finish(root, &binary)?;
        switching::guard(root)?;
        assert_eq!(
            status(root)?["last"]["state"],
            if rollback { "rolled_back" } else { "done" }
        );
        assert_eq!(check_target(&previous, None)?.0, VERSION);
        assert_eq!(fs::read(previous.join("arivo"))?, b"B");
        assert_eq!(fs::read(previous.join("arivo.sqlite"))?, b"B data");
        assert_eq!(fs::read(&db)?, b"live changes");
        assert_eq!(fs::read(&binary)?, installed);
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_emergency_move_finishes_only_the_verified_pair() -> Result<()> {
    for rollback in [false, true] {
        for restored in [false, true] {
            let home = tempfile::tempdir()?;
            let root = home.path();
            let stage = tempfile::Builder::new()
                .prefix("update-")
                .tempdir_in(root)?;
            let saved = stage.path().join("before");
            let previous = root.join("previous");
            let emergency = root.join("update-recovery");
            let binary = root.join("installed");
            let db = root.join("arivo.sqlite");
            for (name, dir) in [("A", &previous), ("B", &saved)] {
                fs::write(&binary, name)?;
                fs::write(&db, format!("data-{name}"))?;
                snapshot(dir, &binary, root)?;
                mark_compatible(dir)?;
            }
            let target = stage.path().join("new");
            fs::write(&target, if rollback { "A" } else { "C" })?;
            let id = Uuid::new_v4();
            switching::begin(root, stage.path(), id, &target, rollback)?;
            copy_binary(&target, &binary)?;
            fs::write(&db, "current users")?;
            switching::promoting(root, stage.path())?;
            // Power loss between promotion and the service stop.
            fs::rename(&saved, &emergency)?;
            let proof = emergency.join("arivo.sqlite");
            fs::write(&proof, "wrong")?;
            assert!(switching::finish(root, &binary).is_err());
            assert!(switching::guard(root).is_err());
            assert_eq!(fs::read(&db)?, b"current users");
            fs::write(&proof, "data-B")?;
            if restored {
                fs::write(emergency.join("arivo.sqlite-shm"), "not part of the proof")?;
                fs::write(root.join("arivo.sqlite-shm"), "old shared memory")?;
                switching::restore_stopped(root, &emergency, &binary, root)?;
                assert_eq!(root.join("arivo.sqlite-shm").exists(), rollback);
                assert_eq!(
                    fs::read_to_string(&db)?,
                    if rollback { "current users" } else { "data-B" }
                );
                assert_eq!(fs::read(&binary)?, b"B");
                drop(stage);
                fs::write(&db, "after restart")?;
            }
            switching::finish(root, &binary)?;
            switching::guard(root)?;
            let report = status(root)?;
            assert_eq!(report["last"]["request_id"], json!(id));
            let expected = if restored {
                "reverted"
            } else if rollback {
                "rolled_back"
            } else {
                "done"
            };
            assert_eq!(report["last"]["state"], expected);
            assert_eq!(
                fs::read_to_string(&db)?,
                if restored {
                    "after restart"
                } else {
                    "current users"
                }
            );
            assert_eq!(
                fs::read_to_string(previous.join("arivo"))?,
                if restored { "A" } else { "B" }
            );
            assert_eq!(check_target(&previous, None)?.0, VERSION);
        }
    }
    Ok(())
}

#[test]
fn legacy_rc2_promotion_requires_the_original_record_and_a_distinct_live_target() -> Result<()> {
    for (active, target, rollback, version, valid_format, succeeds) in [
        ("C", "C", false, "0.18.0-rc.2", true, true),
        ("C", "C", true, "0.18.0-rc.2", true, true),
        ("C", "C", false, "0.18.0-rc.1", true, false),
        ("C", "C", false, "0.18.0-rc.2", false, false),
        ("B", "B", false, "0.18.0-rc.2", true, false),
        ("B", "C", false, "0.18.0-rc.2", true, false),
        ("unknown", "C", false, "0.18.0-rc.2", true, false),
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = root.join("update-sample");
        fs::create_dir(&dir)?;
        let saved = dir.join("before");
        let emergency = root.join("update-recovery");
        let binary = root.join("bin");
        let candidate = dir.join("candidate");
        let db = root.join("arivo.sqlite");
        fs::write(&candidate, target)?;
        fs::write(&binary, "B")?;
        fs::write(&db, "db B")?;
        snapshot(&saved, &binary, root)?;
        let format = crate::util::digest(concat!(
            "arivo-grants-jobs-and-instances-v3-lineage-cleanup\n",
            include_str!("../../schema.sql"),
            include_str!("../../migrations/002-deliveries.sql"),
            include_str!("../../migrations/003-project-events.sql"),
            include_str!("../../migrations/004-audit.sql"),
            include_str!("../../migrations/005-requests.sql"),
            include_str!("../../migrations/006-changes.sql")
        ));
        write_atomic(
            &saved.join("compatibility.json"),
            serde_json::to_vec(&json!({
                "version":version,"format":if valid_format {format} else {data_format()},"proof":snapshot_proof(&saved)?
            }))?,
            0o600,
        )?;
        let id = Uuid::new_v4();
        switching::begin(root, &dir, id, &candidate, rollback)?;
        fs::rename(&saved, &emergency)?;
        fs::write(&binary, active)?;
        fs::write(&db, "live")?;
        fs::write(emergency.join("arivo.sqlite"), "damaged")?;
        assert!(switching::finish(root, &binary).is_err());
        fs::write(emergency.join("arivo.sqlite"), "db B")?;
        for path in [&saved, &dir.join("older"), &root.join("previous")] {
            std::os::unix::fs::symlink(root.join("missing"), path)?;
            assert!(switching::finish(root, &binary).is_err());
            fs::remove_file(path)?;
        }
        let result = switching::finish(root, &binary);
        if succeeds {
            result?;
            switching::guard(root)?;
            assert_eq!(fs::read(root.join("previous/arivo"))?, b"B");
            assert_eq!(status(root)?["rollback"], false);
            assert_eq!(status(root)?["last"]["request_id"], id.to_string());
            assert_eq!(
                status(root)?["last"]["state"],
                if rollback { "rolled_back" } else { "done" }
            );
        } else {
            assert!(result.is_err());
            assert!(switching::guard(root).is_err());
            assert!(
                crate::util::field(&status(root)?, "rollback_reason").contains("update-recovery")
                    && status(root)?["rollback_reason_key"] == "server.installer.emergency"
            );
            assert_eq!(fs::read(emergency.join("arivo"))?, b"B");
        }
        assert_eq!(fs::read(db)?, b"live");
    }
    Ok(())
}

#[test]
fn killed_timer_client_does_not_prove_a_refusal() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    assert!(
        confirm_timer(ExitStatus::from_raw(libc::SIGKILL))
            .unwrap_err()
            .is::<crate::broker::MissingMutationReply>()
    );
    assert!(
        !confirm_timer(ExitStatus::from_raw(1 << 8))
            .unwrap_err()
            .is::<crate::broker::MissingMutationReply>()
    );
    assert!(confirm_timer(ExitStatus::from_raw(0)).is_ok());
}

#[test]
fn incomplete_data_restore_never_unlocks_an_old_executable() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path();
    let stage = tempfile::Builder::new()
        .prefix("update-")
        .tempdir_in(root)?;
    let binary = root.join("installed");
    let db = root.join("arivo.sqlite");
    let saved = stage.path().join("before");
    let emergency = root.join("update-recovery");
    let target = stage.path().join("new");
    fs::write(&binary, "B")?;
    fs::write(&db, "before")?;
    snapshot(&saved, &binary, root)?;
    mark_compatible(&saved)?;
    fs::write(&target, "C")?;
    switching::begin(root, stage.path(), Uuid::new_v4(), &target, false)?;
    switching::promoting(root, stage.path())?;
    fs::rename(&saved, &emergency)?;
    // Simulate an interrupted write after the first checkpoint.
    fs::create_dir(root.join("arivo.sqlite-shm"))?;
    assert!(switching::restore_stopped(root, &emergency, &binary, root).is_err());
    for version in ["B", "C"] {
        fs::write(&binary, version)?;
        assert!(switching::finish(root, &binary).is_err());
        assert!(switching::guard(root).is_err());
    }
    assert_eq!(fs::read(emergency.join("arivo.sqlite"))?, b"before");
    Ok(())
}

#[tokio::test]
async fn late_agent_reconnect_checks_the_recovered_set_without_the_staging_directory() -> Result<()>
{
    for rollback in [false, true] {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let working = tempfile::Builder::new()
            .prefix("update-")
            .tempdir_in(root)?;
        let stage = working.path().to_owned();
        let saved = stage.join("before");
        let binary = root.join("installed");
        let next = stage.join("download");
        let live_db = root.join("arivo.sqlite");
        fs::write(&live_db, "current")?;
        fs::write(&binary, "B")?;
        snapshot(&saved, &binary, root)?;
        mark_compatible(&saved)?;
        fs::write(&next, "C")?;
        let id = Uuid::new_v4();
        switching::begin(root, &stage, id, &next, rollback)?;
        copy_binary(&next, &binary)?;
        fs::write(&live_db, "new state")?;
        switching::promoting(root, &stage)?;
        recover(root, working, async { Ok(()) }, |emergency| {
            switching::restore_stopped(root, emergency, &binary, root)
        })
        .await?;
        assert!(!stage.exists());
        assert_eq!(
            fs::read_to_string(&live_db)?,
            if rollback { "new state" } else { "current" }
        );
        // An offline agent timed out on both starts. After reconnect only
        // the saved proof and installed executable may be relied upon.
        record_failure(root, id, &anyhow::anyhow!("health timeout"))?;
        assert!(switching::guard(root).is_err());
        fs::write(&binary, "other")?;
        assert!(switching::finish(root, &binary).is_err());
        fs::write(&binary, "B")?;
        let backup = root.join("update-recovery/arivo.sqlite");
        fs::write(&backup, "incorrect")?;
        assert!(switching::finish(root, &binary).is_err());
        fs::write(&backup, "current")?;
        fs::write(&live_db, "newer owners")?;
        switching::finish(root, &binary)?;
        switching::guard(root)?;
        assert_eq!(status(root)?["last"]["state"], "reverted");
        assert_eq!(fs::read_to_string(live_db)?, "newer owners");
    }
    Ok(())
}

#[test]
fn legacy_rollback_waits_for_a_first_traefik_publication_even_without_a_dashboard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let prior = "0.20.0-rc.2";
    assert!(rollback_policy(root, prior).is_ok());
    let marker = root.join(crate::routes::REFRESH);
    crate::util::write_atomic(&marker, format!("start:{}\nbackup", "d".repeat(64)), 0o600)?;
    let reason = rollback_policy(root, prior).unwrap_err();
    assert_eq!(reason.0, crate::routes::START_PENDING.0);
    assert!(rollback_policy(root, "0.20.0-rc.3").is_ok());
    fs::remove_file(marker)?;
    assert!(rollback_policy(root, prior).is_ok());
    Ok(())
}

#[test]
fn rollback_rejects_unproven_versions_and_keeps_current_policies_and_agent() -> Result<()> {
    use rusqlite::Connection;
    let old = tempfile::tempdir()?;
    let live = tempfile::tempdir()?;
    fs::write(old.path().join("arivo"), b"version A")?;
    fs::write(old.path().join("agent.json"), b"old")?;
    fs::write(old.path().join("arivo.sqlite"), b"stale snapshot")?;
    fs::write(live.path().join("agent.json"), b"rotated")?;
    let dest = live.path().join("arivo");
    fs::write(&dest, b"version B")?;
    let db = live.path().join("arivo.sqlite");
    Connection::open(&db)?.execute_batch("CREATE TABLE state(k TEXT, v TEXT);INSERT INTO state VALUES ('key','revoked'),('group','viewer'),('window','cancelled')")?;
    assert!(rollback_binary(old.path(), &dest).is_err());
    assert_eq!(fs::read(&dest)?, b"version B");
    mark_compatible(old.path())?;
    rollback_binary(old.path(), &dest)?;
    assert_eq!(fs::read(&dest)?, b"version A");
    assert_eq!(fs::read(live.path().join("agent.json"))?, b"rotated");
    let db = Connection::open(db)?;
    for (name, expected) in [
        ("key", "revoked"),
        ("group", "viewer"),
        ("window", "cancelled"),
    ] {
        let value: String = db.query_row("SELECT v FROM state WHERE k=?", [name], |r| r.get(0))?;
        assert_eq!(value, expected);
    }
    fs::write(old.path().join("arivo"), b"substitution")?;
    assert!(rollback_binary(old.path(), &dest).is_err());
    assert_eq!(fs::read(&dest)?, b"version A");
    Ok(())
}

#[test]
fn interrupted_switch_never_offers_a_two_version_rollback() -> Result<()> {
    for step in 0..=3 {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let working = tempfile::Builder::new()
            .prefix("update-")
            .tempdir_in(root)?;
        let saved = working.path().join("before");
        let binary = root.join("installed");
        let previous = root.join("previous");
        let next = working.path().join("new");
        fs::write(root.join("arivo.sqlite"), b"before")?;
        fs::write(&binary, b"A")?;
        snapshot(&previous, &binary, root)?;
        mark_compatible(&previous)?;
        fs::write(&binary, b"B")?;
        snapshot(&saved, &binary, root)?;
        mark_compatible(&saved)?;
        fs::write(&next, b"C")?;
        let id = Uuid::new_v4();
        report(
            root,
            id,
            "switching",
            crate::language::Text::literal("switch"),
        )?;
        switching::begin(root, working.path(), id, &next, false)?;
        copy_binary(&next, &binary)?;
        fs::write(root.join("arivo.sqlite"), b"new rights")?;
        if step >= 1 {
            fs::rename(&previous, working.path().join("older"))?;
        }
        if step >= 2 {
            fs::rename(&saved, &previous)?;
        }
        assert!(status(root)?["rollback"] == false);
        assert!(check_target(&previous, None).is_err());
        // A later CLI call can change the progress message but cannot
        // invalidate the durable switch guard.
        report(
            root,
            Uuid::new_v4(),
            "failed",
            crate::language::Text::literal("busy"),
        )?;
        assert!(check_target(&previous, None).is_err());
        if step == 3 {
            fs::write(previous.join("arivo.sqlite"), b"mixed")?;
            assert!(switching::finish(root, &binary).is_err());
            assert!(status(root)?["rollback"] == false);
        } else {
            switching::finish(root, &binary)?;
            assert_eq!(fs::read(previous.join("arivo"))?, b"B");
            assert!(check_target(&previous, None).is_ok());
            assert_eq!(status(root)?["last"]["request_id"], json!(id));
        }
        assert_eq!(fs::read(root.join("arivo.sqlite"))?, b"new rights");
    }
    Ok(())
}

#[test]
fn terminal_status_keeps_the_attempt_and_does_not_hide_the_next_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    report(
        root,
        first,
        "reverted",
        crate::language::Text::literal("restored"),
    )?;
    let error = anyhow::anyhow!(crate::language::Text::literal("could not switch"));
    record_failure(root, first, &error)?;
    assert_eq!(status(root)?["last"]["state"], "reverted");
    record_failure(root, second, &error)?;
    let status = status(root)?;
    assert_eq!(status["last"]["state"], "failed");
    assert_eq!(status["last"]["request_id"], json!(second));
    assert_eq!(status["last"]["message"], "could not switch");
    Ok(())
}

#[test]
fn service_must_be_inactive_with_no_main_or_control_process() {
    let properties = "MainPID=0\nControlPID=0\nActiveState=inactive\n";
    assert!(quiescent(properties, "inactive"));
    let failed = "MainPID=0\nControlPID=0\nActiveState=failed\nSubState=failed\n";
    assert!(!quiescent(failed, "inactive"));
    assert!(quiescent(failed, "failed"));
    for (from, to) in [
        ("SubState=failed", "SubState=auto-restart"),
        ("SubState=failed", ""),
        ("MainPID=0", "MainPID=1"),
        ("ControlPID=0", "ControlPID=2"),
    ] {
        assert!(!quiescent(&failed.replace(from, to), "failed"));
    }
    for (from, to) in [
        ("inactive", "active"),
        ("inactive", "deactivating"),
        ("MainPID=0", "MainPID=42"),
        ("ControlPID=0", "ControlPID=22"),
        ("MainPID=0", ""),
    ] {
        assert!(!quiescent(&properties.replace(from, to), "inactive"));
    }
    assert!(!quiescent("", "inactive"));
}

#[tokio::test]
async fn before_replacement_restart_original_service_on_probe_or_backup_failure() -> Result<()> {
    use std::cell::Cell;
    for (probe_ok, backup_ok, start_ok) in [
        (false, true, true),
        (false, true, false),
        (true, false, true),
        (true, true, true),
    ] {
        let saved = Cell::new(false);
        let restarted = Cell::new(false);
        let result = prepare_switch(
            async {
                ensure!(probe_ok, "stop probe failed");
                Ok(())
            },
            || {
                saved.set(true);
                ensure!(backup_ok, "backup failed");
                Ok(())
            },
            async {
                restarted.set(true);
                ensure!(start_ok, "restart failed");
                Ok(())
            },
        )
        .await;
        assert_eq!(saved.get(), probe_ok);
        assert_eq!(restarted.get(), !probe_ok || !backup_ok);
        assert_eq!(result.is_ok(), probe_ok && backup_ok);
        if let Err(e) = result {
            let message = format!("{e:#}");
            assert!(message.contains(if probe_ok {
                "backup failed"
            } else {
                "stop probe failed"
            }));
            assert_eq!(message.contains("restart failed"), !start_ok);
        }
    }
    Ok(())
}

#[tokio::test]
async fn emergency_restore_preserves_a_copy_before_stop_and_never_writes_on_timeout() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = root.join("arivo.sqlite");
    let recovery = root.join("update-recovery/arivo.sqlite");
    let backups = root.join("recovery");
    fs::create_dir_all(backups.join("arivo-check-0123456789abcdef0123456789abcdef"))?;
    let markers = [
        "destination.json",
        "old-snapshots.json",
        "arivo-check-0123456789abcdef0123456789abcdef/trial.json",
        "arivo.sqlite",
    ];
    for file in markers {
        fs::write(backups.join(file), file)?;
    }
    for confirm in [false, true] {
        let mut held = fs::File::create(&db)?;
        held.write_all(b"live")?;
        let mut writer = (!confirm).then_some(held);
        let tmp = tempfile::tempdir_in(root)?;
        fs::create_dir(tmp.path().join("before"))?;
        fs::write(tmp.path().join("before/arivo.sqlite"), b"before")?;
        let result = recover(
            root,
            tmp,
            async {
                assert_eq!(fs::read(&recovery)?, b"before");
                ensure!(confirm, "stop timeout");
                Ok(())
            },
            |copy| {
                assert!(
                    confirm,
                    "restore called while the database was still in use"
                );
                fs::copy(copy.join("arivo.sqlite"), &db)?;
                Ok(())
            },
        )
        .await;
        for file in markers {
            assert_eq!(fs::read_to_string(backups.join(file))?, file);
        }
        if confirm {
            result?;
            assert_eq!(fs::read(&db)?, b"before");
        } else {
            let failure = result.unwrap_err();
            assert!(
                format!("{failure:#}").contains("stop timeout")
                    && failure.to_string().contains("recovery")
            );
            assert!(!failure.to_string().contains("stop timeout"));
            writer.as_mut().unwrap().write_all(b" write")?;
            assert_eq!(fs::read(&db)?, b"live write");
            assert_eq!(fs::read(&recovery)?, b"before");
        }
    }
    Ok(())
}

#[test]
fn release_key_accepts_the_published_v030_manifest() -> Result<()> {
    // Signed by the release pipeline before the ed25519-dalek 3 upgrade.
    let key = VerifyingKey::from_public_key_pem(include_str!("../../packaging/release.pub"))?;
    for (arch, manifest, signature) in [
        (
            "x86_64",
            r#"{"arch":"x86_64","version":"0.3.0","bytes":14594224,"sha256":"fa18edf6a660a321ffe4285e4f245bd191736227717f849f79014118fa792d58","archive_sha256":"ea9d985e63abaf5b8ad8444cc03d6ed9c8219f1d405b291de456550f36d9e016"}"#,
            "CG6T+6uAb1tY4BrV0NXF2OWjKx0OBQ/g79KjJv5fDgomasCkuINlvIFEZ8dXpk8SfsphyVjg49FZndEnEZpWDw==",
        ),
        (
            "aarch64",
            r#"{"arch":"aarch64","version":"0.3.0","bytes":12746264,"sha256":"6030b80eb68555b7bbeff4e8f3ea1cee6f450ec267a52c8829cb231cfee501be","archive_sha256":"ce13c5c5bee434ca581960c3b31445a4dc0bf5ec422c87e25645f5ca3e267bb5"}"#,
            "C9/lwasZkH67fE4fw+o0mQb7ZmvocIOR8+VEjcafXrPXajIPVFvIKtJT59bqsYoPVRE78ojM2Q3xgKcnQTU+Cg==",
        ),
    ] {
        let signature = data_encoding::BASE64.decode(signature.as_bytes())?;
        let signed = format!("{manifest}\n");
        key.verify_strict(signed.as_bytes(), &Signature::from_slice(&signature)?)?;
        if arch == std::env::consts::ARCH {
            assert_eq!(
                verify(signed.as_bytes(), &signature, &key)?.version,
                "0.3.0"
            );
        }
        assert!(verify(manifest.as_bytes(), &signature, &key).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn signed_release_notes_match_version_and_reject_tampering() -> Result<()> {
    let src = tempfile::tempdir()?;
    let dst = tempfile::tempdir()?;
    let signing = SigningKey::from_bytes(&rand::random());
    let channel = Channel {
        base: format!("file://{}", src.path().display()),
        key: signing.verifying_key(),
    };
    let text =
        "# History\n\n## v0.2.0\n\n- Update a single service\n\n## v0.1.3\n\n- Port mapping\n";
    let notes = src.path().join("CHANGELOG.md");
    fs::write(&notes, text)?;
    fs::write(
        src.path().join("CHANGELOG.sig"),
        signing.sign(text.as_bytes()).to_bytes(),
    )?;
    assert_eq!(
        channel.release_notes(dst.path(), "0.2.0").await?["changes"],
        json!(["Update a single service"])
    );
    assert!(channel.release_notes(dst.path(), "0.2.1").await.is_err());
    fs::write(&notes, text.replace("single", "different"))?;
    assert!(channel.release_notes(dst.path(), "0.2.0").await.is_err());
    assert_eq!(history()[0]["version"], VERSION);
    Ok(())
}

fn seal(data: &[u8]) -> Result<(Manifest, Vec<u8>)> {
    let mut z = GzEncoder::new(vec![], Compression::fast());
    z.write_all(data)?;
    let bytes = z.finish()?;
    Ok((
        Manifest {
            version: "1.2.3".into(),
            arch: std::env::consts::ARCH.into(),
            bytes: data.len() as u64,
            sha256: digest(data),
            archive_sha256: digest(&bytes),
        },
        bytes,
    ))
}

#[test]
fn signed_but_mismatched_metadata_is_rejected() -> Result<()> {
    let key = SigningKey::from_bytes(&rand::random());
    let other = SigningKey::from_bytes(&rand::random());
    let (meta, _) = seal(b"test")?;
    let mut good = serde_json::to_value(meta)?;
    let signed = serde_json::to_vec(&good)?;
    assert!(
        verify(
            &signed,
            &other.sign(&signed).to_bytes(),
            &key.verifying_key()
        )
        .is_err()
    );
    for (field, bad) in [
        ("arch", json!("unknown")),
        ("version", json!("not a release")),
        ("bytes", json!(0)),
        ("bytes", json!(64 * 1024 * 1024 + 1)),
        ("archive_sha256", json!("wrong")),
        ("sha256", json!("f".repeat(63))),
    ] {
        let mut v = good.clone();
        v[field] = bad;
        let payload = serde_json::to_vec(&v)?;
        assert!(
            verify(
                &payload,
                &key.sign(&payload).to_bytes(),
                &key.verifying_key()
            )
            .is_err(),
            "{field}"
        );
    }
    good["unrecognised"] = json!(true);
    let payload = serde_json::to_vec(&good)?;
    assert!(
        verify(
            &payload,
            &key.sign(&payload).to_bytes(),
            &key.verifying_key()
        )
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn archive_header_is_verified_before_decompression() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = SigningKey::from_bytes(&rand::random());
    let channel = Channel {
        base: format!("file://{}", dir.path().display()),
        key: key.verifying_key(),
    };
    let data = b"#!/bin/sh\nprintf 'arivo 1.2.3\\n'\n";
    let (meta, mut bytes) = seal(data)?;
    // MTIME has no effect on the executable so the payload digest alone cannot catch this.
    bytes[4] ^= 1;
    let mut same = vec![];
    flate2::read::GzDecoder::new(&bytes[..]).read_to_end(&mut same)?;
    assert_eq!(same, data);
    fs::write(
        dir.path()
            .join(format!("arivo-linux-{}.gz", std::env::consts::ARCH)),
        &bytes,
    )?;
    let temp = tempfile::tempdir()?;
    let err = channel.unpack(temp.path(), &meta).await.unwrap_err();
    assert_eq!(
        crate::problem::presentation(&err).unwrap().key,
        "server.installer.archive_checksum"
    );
    assert!(err.to_string().contains("Archive checksum"));
    assert!(!temp.path().join("arivo").exists());
    Ok(())
}

#[tokio::test]
async fn installer_checks_expanded_size_digest_and_reported_version() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = SigningKey::from_bytes(&rand::random());
    let channel = Channel {
        base: format!("file://{}", dir.path().display()),
        key: key.verifying_key(),
    };
    let (meta, bytes) = seal(b"#!/bin/sh\nprintf 'arivo 1.2.3\\n'\n")?;
    let stem = dir
        .path()
        .join(format!("arivo-linux-{}", std::env::consts::ARCH));
    fs::write(stem.with_extension("gz"), &bytes)?;
    let data = serde_json::to_vec(&meta)?;
    fs::write(stem.with_extension("json"), &data)?;
    fs::write(stem.with_extension("sig"), key.sign(&data).to_bytes())?;
    for fault in ["size", "digest", "version", "none"] {
        let stage = tempfile::tempdir()?;
        let mut checked = channel.verify(stage.path()).await?;
        match fault {
            "size" => checked.bytes -= 1,
            "digest" => checked.sha256 = digest(b"different"),
            "version" => checked.version = "1.2.4".into(),
            _ => (),
        }
        let result = channel.unpack(stage.path(), &checked).await;
        assert_eq!(result.is_ok(), fault == "none", "{fault}");
        if let Ok(path) = result {
            assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o755);
        }
    }
    Ok(())
}

#[test]
fn atomic_copy_preserves_installed_version_on_missing_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("arivo");
    fs::write(&old, b"original")?;
    assert!(copy_binary(&dir.path().join("missing"), &old).is_err());
    assert_eq!(fs::read(&old)?, b"original");
    let new = dir.path().join("new");
    fs::write(&new, b"next")?;
    copy_binary(&new, &old)?;
    assert_eq!(fs::read(old)?, b"next");
    Ok(())
}

#[test]
fn prereleases_require_matching_architecture_published_assets_and_semver() -> Result<()> {
    let entry = |tag: &str, arch: &str| {
        json!({
            "tag_name":tag,"draft":false,"prerelease":true,
            "assets":(["gz","json","sig"]).map(|ext|json!({"state":"uploaded","name":format!("arivo-linux-{arch}.{ext}")}))
        })
    };
    let mut list = vec![
        entry("v1.0.0-rc.2", "aarch64"),
        entry("v1.0.0-rc.12", "aarch64"),
        entry("v1.0.0", "aarch64"),
        entry("v2.0.0-rc.1", "x86_64"),
        entry("../../other", "aarch64"),
        entry("catalog-2099", "aarch64"),
    ];
    let mut draft = entry("v10.0.0-alpha", "aarch64");
    draft["draft"] = json!(true);
    list.push(draft);
    let mut invalid = entry("v10.0.0-alpha", "aarch64");
    invalid["prerelease"] = json!(false);
    list.push(invalid);
    let mut missing = entry("v10.0.0-alpha", "aarch64");
    missing["assets"][2]["state"] = json!("starter");
    list.push(missing);
    assert_eq!(candidate(&json!(list), "aarch64")?, "1.0.0-rc.12");
    assert_eq!(candidate(&json!(list), "x86_64")?, "2.0.0-rc.1");
    assert!(candidate(&json!(list), "unknown").is_err());
    assert!(official(
        "https://github.com/Rabb1tof/arivo/releases/latest/download"
    ));
    assert!(official(
        "https://github.com/Rabb1tof/arivo/releases/download/v1.0.0-rc.2"
    ));
    assert!(!official(
        "https://github.com/Rabb1tof/arivo/releases/download/v1.0.0/other"
    ));
    assert!(!official(
        "https://example.com/Rabb1tof/arivo/releases/latest/download"
    ));
    assert_eq!(Track::parse(&json!({}))?, Track::Installed);
    assert!(Track::parse(&json!({"track":"file:///tmp/other"})).is_err());
    assert!(preview("1.2.0-alpha.1+build"));
    assert!(!preview("1.2.0+build-1"));
    let mut r = json!({"checked_track":"prerelease","current":"1.0.0","available":"1.1.0-rc.1","checked":123,"notes":{"text":"preview"}});
    annotate(&mut r, Track::Prerelease);
    assert!(r["available_prerelease"] == true && r["prerelease"] == false);
    r["official"] = json!(true);
    assert!(release_page(&r).is_none());
    r["checked_official"] = json!(true);
    assert_eq!(
        release_page(&r).as_deref(),
        Some("https://github.com/Rabb1tof/arivo/releases/tag/v1.1.0-rc.1")
    );
    for invalid in ["1.0.0/../x", "https://example.invalid", "1.1.0+local"] {
        let mut candidate = r.clone();
        candidate["available"] = json!(invalid);
        assert!(release_page(&candidate).is_none());
    }
    annotate(&mut r, Track::Stable);
    assert!(release_page(&r).is_none());
    assert!(r["available"].is_null() && r["notes"].is_null() && r["checked"].is_null());
    Ok(())
}

#[tokio::test]
async fn prerelease_index_cannot_substitute_a_signed_build_or_url() -> Result<()> {
    let from = tempfile::tempdir()?;
    let tmp = tempfile::tempdir()?;
    let signing = SigningKey::from_bytes(&rand::random());
    let channel = || Channel {
        base: format!("file://{}", from.path().display()),
        key: signing.verifying_key(),
    };
    let arch = std::env::consts::ARCH;
    let version = "2.1.0-rc.1";
    assert!(!supports(&channel().base));
    fs::write(
        from.path().join("prereleases.json"),
        serde_json::to_vec(&json!([{
            "tag_name":format!("v{version}"),"draft":false,"prerelease":true,
            "assets":(["json","gz","sig"]).map(|ext|json!({"state":"uploaded","name":format!("arivo-linux-{arch}.{ext}"),"browser_download_url":"https://other.invalid/file"}))
        }]))?,
    )?;
    assert!(supports(&channel().base));
    let target = from.path().join("previews").join(format!("v{version}"));
    fs::create_dir_all(&target)?;
    let (mut manifest, _) = seal(b"test")?;
    let publish = |m: &Manifest| -> Result<()> {
        let raw = serde_json::to_vec(m)?;
        fs::write(target.join(format!("arivo-linux-{arch}.json")), &raw)?;
        fs::write(
            target.join(format!("arivo-linux-{arch}.sig")),
            signing.sign(&raw).to_bytes(),
        )?;
        Ok(())
    };
    publish(&manifest)?;
    assert!(
        channel()
            .checked(Track::Prerelease, tmp.path())
            .await
            .is_err()
    );
    manifest.version = version.into();
    publish(&manifest)?;
    assert_eq!(
        channel()
            .checked(Track::Prerelease, tmp.path())
            .await?
            .version,
        version
    );
    assert!(channel().checked(Track::Stable, tmp.path()).await.is_err());
    fs::write(target.join(format!("arivo-linux-{arch}.sig")), [0u8; 64])?;
    assert!(
        channel()
            .checked(Track::Prerelease, tmp.path())
            .await
            .is_err()
    );
    assert!(crate::fleet::Fleet::at_least("0.11.0-rc.1", (0, 11, 0)));
    assert!(!crate::fleet::Fleet::at_least("0.10.0-rc.1", (0, 11, 0)));
    Ok(())
}

#[tokio::test]
async fn invite_pins_published_release_for_both_architectures_or_shows_no_installer() {
    let v = "0.17.0-rc.1";
    let mut assets = vec![json!({"name":"install.sh","state":"uploaded"})];
    for arch in ["x86_64", "aarch64"] {
        for ext in ["json", "sig", "gz"] {
            assets.push(json!({"name":format!("arivo-linux-{arch}.{ext}"),"state":"uploaded"}));
        }
    }
    let mut release =
        json!({"tag_name":format!("v{v}"),"draft":false,"prerelease":true,"assets":assets});
    assert!(published_installer(&release, v));
    assert!(!published_installer(&release, "0.3.3"));
    release["draft"] = json!(true);
    assert!(!published_installer(&release, v));
    release["draft"] = json!(false);
    release["assets"][2]["state"] = json!("new");
    assert!(!published_installer(&release, v));
    let custom = installer_info(&json!({"configured":true,"official":false})).await;
    assert_eq!(custom["published"], false);
    assert_eq!(custom["source"], "custom");
    assert_eq!(installer_info(&json!({})).await["source"], "unknown");
}

#[test]
fn older_binary_cannot_rollback_a_mixed_index_with_adguard_dns() -> Result<()> {
    use crate::{
        deploy::{Config, Deployment, Runtime},
        runtime,
    };
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut config: Config = serde_json::from_value(json!({
        "method":"compose","service":"app","project":"dns","instance":"prod",
        "source":"templates/adguard-home/compose.yaml","template":"adguard-home","bind":13000,"port":3000,
        "dns":{"interface":"wg0","address":"10.70.0.1","clients":["10.70.0.2","192.168.1.0/24"],"confirm":true},
        "env":{"ADMIN_PASSWORD":"temporary-fixture-password"}
    }))?;
    config.validate()?;
    let yaml = crate::templates::source("adguard-home")?;
    let mut missing = config.clone();
    missing.env.remove("ADMIN_PASSWORD");
    let error = crate::templates::check_inputs(&missing, yaml).unwrap_err();
    let reply = crate::problem::executor_reply(&error);
    assert_eq!(
        reply["presentation"]["key"],
        "server.apps.template_parameter"
    );
    assert_eq!(reply["presentation"]["args"]["key"], "ADMIN_PASSWORD");
    assert!(!reply.to_string().contains("temporary-fixture-password"));
    crate::templates::check_inputs(&config, yaml)?;
    config.template_hash = digest(yaml);
    let simple: Config = serde_json::from_value(
        json!({"project":"ordinary","instance":"prod","source":"app","method":"docker"}),
    )?;
    for (i, cfg) in [simple, config].into_iter().enumerate() {
        let dir = runtime::state_dir(root, &cfg.id());
        let release = format!("{i:032x}");
        fs::create_dir_all(dir.join(&release))?;
        runtime::save(
            root,
            &Deployment {
                config: cfg,
                runtime: Runtime {
                    release,
                    ..Default::default()
                },
            },
        )?;
    }
    let previous = root.join("previous");
    fs::create_dir(&previous)?;
    fs::write(previous.join("arivo"), b"pre-DNS version")?;
    let live = root.join("arivo");
    fs::write(&live, b"current")?;
    let index = runtime::deployment_index(root)?;
    assert_eq!(index.len(), 2);
    assert!(rollback_binary(&previous, &live).is_err());
    assert_eq!(fs::read(&live)?, b"current");
    assert_eq!(runtime::deployment_index(root)?, index);
    Ok(())
}

#[tokio::test]
async fn update_messages_preserve_identity_across_languages_and_never_serialize_causes()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let id = Uuid::new_v4();
    let label = crate::language::Msg("server.update.reverted");
    crate::language::resolve("cli", "ru")
        .scope(async { report(root, id, "reverted", label) })
        .await?;
    let record = root.join("update-state.json");
    let bytes = fs::read(&record)?;
    let saved: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(saved["message"], label.english());
    for tag in ["en", "ru", "de"] {
        let locale = crate::language::resolve("cli", tag);
        let value = locale.scope(async { status(root) }).await?;
        assert_eq!(
            value["last"]["message"],
            label.presentation().render(locale)
        );
        for key in ["state", "request_id", "time", "labels"] {
            assert_eq!(value["last"][key], saved[key]);
        }
    }
    assert_eq!(bytes, fs::read(&record)?);
    let unknown = anyhow::anyhow!("private diagnostic");
    record_failure(root, Uuid::new_v4(), &unknown)?;
    assert!(!fs::read_to_string(&record)?.contains("private diagnostic"));
    let legacy = json!({"message":"Прежняя запись","request_id":id,"state":"failed"});
    fs::write(&record, serde_json::to_vec(&legacy)?)?;
    assert_eq!(status(root)?["last"], legacy);
    Ok(())
}
