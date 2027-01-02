use super::*;
use std::os::unix::fs::symlink;

#[tokio::test]
async fn translate_the_traefik_start_warning_but_preserve_affected_addresses() {
    let action = Text {
        key: "server.node_routes.delete",
        args: json!({"target":"dash.example.org"}),
    };
    let warning = Text {
        key: "server.node_routes.start",
        args: json!({"action":action}),
    };
    let addresses = json!([
        ":18080",
        "app.example.org",
        "dash.example.org",
        "panel.example.org"
    ]);
    for tag in ["en", "ru", "de"] {
        let language = crate::language::resolve("panel", tag);
        let mut reply = json!({
            "summary":warning.english(),"labels":{"summary":warning},"affected":addresses
        });
        language
            .scope(async { present("traefik-plan", &mut reply) })
            .await;
        assert_eq!(reply["affected"], addresses);
        assert!(reply.get("affected_labels").is_none());
        assert_eq!(reply["summary"], warning.render(language));
        assert!(
            reply["summary"]
                .as_str()
                .unwrap()
                .contains(&action.render(language))
        );
    }
}

#[test]
fn audit_summary_preserves_the_confirmed_change_and_legacy_evidence() {
    let proxy = Text {
        key: "server.network.proxy",
        args: json!({"before":"caddy","after":"traefik"}),
    };
    let confirmed = Text {
        key: "server.network.confirmed",
        args: json!({"summary":proxy}),
    };
    let mut reply = json!({
        "summary":confirmed.english(), "labels":{"summary":confirmed},
        "pending":{"summary":proxy.english(), "labels":{"summary":proxy}},
    });
    let recorded = summary(&reply);
    assert_eq!(json!(recorded), json!(confirmed));
    for tag in ["en", "ru", "de"] {
        let language = crate::language::resolve("panel", tag);
        assert!(recorded.render(language).contains(&proxy.render(language)));
    }

    reply["summary"] = json!("");
    assert_eq!(json!(summary(&reply)), json!(proxy));
    let original = "Смена прокси · {before} → Traefik";
    reply["pending"]["summary"] = json!(original);
    reply["pending"]["labels"]["summary"]["args"]["after"] = json!({"private":"internal"});
    assert_eq!(json!(summary(&reply)), json!(Text::original(original)));
    assert_eq!(summary(&json!({})).key, "server.network.settings");
}

// The executor and the mock system share only this disposable directory.
// The stand-in logs arguments and never invokes the scheduled command.
struct Fixture {
    dir: tempfile::TempDir,
    binary: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for folder in ["systemd/system", "ufw", "arivo", "default"] {
            fs::create_dir_all(root.join(folder))?;
        }
        write_atomic(&root.join("default/ufw"), "IPV6=no\n", 0o600)?;
        write_atomic(&root.join("ufw/ufw.conf"), "ENABLED=yes\n", 0o600)?;
        write_atomic(&root.join("ufw/user.rules"), "original-v4", 0o640)?;
        write_atomic(&root.join("ufw/user6.rules"), "original-v6", 0o600)?;
        write_atomic(&root.join("arivo/ufw-route-443"), "owner", 0o600)?;
        let binary = root.join("mock");
        crate::ports::tests::script(
            &binary,
            r#"cd "$(dirname "$0")"
printf '%s\n' "$*" >> calls
case "$1" in
  --quiet) test ! -f fail-schedule && test ! -d pending-network ;;
  reload) test ! -f fail-reload ;;
  status) test "$2" = verbose
          if test -f inactive; then echo 'Status: inactive'; else echo 'Status: active'; echo 'Default: deny (incoming), allow (outgoing)'; fi ;;
  daemon-reload|enable|stop) ;;
  *) exit 2 ;;
esac
"#,
        )?;
        Ok(Self { dir, binary })
    }

    fn system(&self) -> System<'_> {
        let binary = self.binary.to_str().unwrap();
        System {
            etc: self.dir.path().to_str().unwrap(),
            systemctl: binary,
            systemd_run: binary,
            ufw: binary,
        }
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
    }

    fn change(&self, backup: &Path) -> Result<()> {
        let root = self.dir.path();
        write_atomic(&backup.join(EXPECTED[0]), "changed-v4", 0o600)?;
        if backup.join("ufw/user6.rules").is_file() {
            write_atomic(&backup.join(EXPECTED[1]), "changed-v6", 0o600)?;
        }
        fs::write(root.join("ufw/user.rules"), "changed-v4")?;
        fs::write(root.join("ufw/user6.rules"), "changed-v6")?;
        write_atomic(&backup.join("removed-receipt"), "ufw-route-443", 0o600)?;
        fs::remove_file(root.join("arivo/ufw-route-443"))?;
        fs::write(root.join("arivo/ufw-route-80"), "new")?;
        write_atomic(
            &backup.join("ufw-ready"),
            crate::util::digest(serde_json::to_vec(&(
                ["changed-v4", "changed-v6"],
                false,
                "deny",
            ))?),
            0o600,
        )?;
        Ok(())
    }
}

#[tokio::test]
async fn route_writes_wait_for_refresh_and_recheck_pending_network_state() -> Result<()> {
    for op in ["route-save", "route-delete"] {
        let fixture = Fixture::new()?;
        let root = fixture.dir.path();
        let sys = fixture.system();
        let refresh = NetworkLock(crate::runtime::lock_raw(root)?);
        let change = operation(root, op, json!({"host":"service.test"}), &sys);
        tokio::pin!(change);
        tokio::select! {
            biased;
            result = &mut change => panic!("{op} did not wait for route refresh: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        fs::create_dir(root.join(STATE))?;
        drop(refresh);
        let error = tokio::time::timeout(std::time::Duration::from_secs(2), change)
            .await?
            .unwrap_err();
        assert!(error.to_string().contains("Confirm or cancel"));
        for (tag, part) in [
            ("ru", "Подтвердите или отмените"),
            ("de", "Netzwerkänderung"),
        ] {
            let shown = crate::language::resolve("panel", tag)
                .scope(async { error.to_string() })
                .await;
            assert!(shown.contains(part), "{tag} · {shown}");
        }
        assert!(!root.join("routes.json").exists());
        assert!(fixture.calls().is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn route_write_never_runs_after_a_lock_timeout() -> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    let writer = NetworkLock(crate::runtime::lock_raw(root)?);
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        operation(root, "route-delete", json!({"host":"service.test"}), &sys),
    )
    .await?
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "A project operation is already in progress"
    );
    assert_eq!(crate::problem::code(&error), "busy_project");
    drop(writer);
    assert!(!root.join("routes.json").exists());
    assert!(fixture.calls().is_empty());
    Ok(())
}

#[tokio::test]
async fn other_network_operations_and_io_errors_do_not_wait_for_refresh() -> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let writer = NetworkLock(crate::runtime::lock_raw(root)?);
    tokio::select! {
        biased;
        result = NetworkLock::acquire(root, "ports-apply") => assert!(result.is_err()),
        _ = tokio::task::yield_now() => panic!("unrelated operation queued"),
    }
    drop(writer);
    let invalid = root.join("missing");
    tokio::select! {
        biased;
        result = NetworkLock::acquire(&invalid, "route-save") => {
            let err = result.err().expect("missing directory");
            assert_eq!(err.downcast::<std::io::Error>()?.kind(), std::io::ErrorKind::NotFound);
        }
        _ = tokio::task::yield_now() => panic!("I/O error was retried"),
    }
    Ok(())
}

#[test]
fn restores_present_families_modes_and_receipts_without_touching_other_files() -> Result<()> {
    for ipv6 in [true, false] {
        let fixture = Fixture::new()?;
        let root = fixture.dir.path();
        let backup = tempfile::tempdir()?;
        let v4 = root.join("ufw/user.rules");
        let v6 = root.join("ufw/user6.rules");
        let cfg = root.join("arivo");
        if !ipv6 {
            fs::remove_file(&v6)?;
        }
        fs::write(cfg.join("ufw-route-443.bak"), "not a receipt")?;
        fs::write(cfg.join("panel.env"), "untouched")?;
        assert_eq!(receipt_paths(&cfg)?, vec![cfg.join("ufw-route-443")]);
        snapshot_firewall(root, backup.path())?;
        fixture.change(backup.path())?;
        fs::set_permissions(&v4, fs::Permissions::from_mode(0o600))?;
        restore_firewall(root, backup.path())?;
        assert_eq!(fs::read_to_string(&v4)?, "original-v4");
        assert_eq!(fs::metadata(v4)?.mode() & 0o777, 0o640);
        assert_eq!(
            fs::read_to_string(v6)?,
            if ipv6 { "original-v6" } else { "changed-v6" }
        );
        assert_eq!(fs::read_to_string(cfg.join("ufw-route-443"))?, "owner");
        assert_eq!(fs::read_to_string(cfg.join("ufw-route-80"))?, "new");
        assert_eq!(
            fs::read_to_string(cfg.join("ufw-route-443.bak"))?,
            "not a receipt"
        );
        assert_eq!(fs::read_to_string(cfg.join("panel.env"))?, "untouched");
    }
    Ok(())
}

#[test]
fn missing_or_damaged_snapshot_never_removes_live_rules_or_receipts() -> Result<()> {
    for name in [
        "ufw/user.rules",
        "ufw/user6.rules",
        "ufw/ufw-route-443",
        "ufw.sha256",
        "truncated",
    ] {
        let fixture = Fixture::new()?;
        let root = fixture.dir.path();
        let backup = tempfile::tempdir()?;
        snapshot_firewall(root, backup.path())?;
        fixture.change(backup.path())?;
        fs::write(root.join("arivo/ufw-route-443"), "changed")?;
        if name == "truncated" {
            fs::write(backup.path().join("ufw/user6.rules"), "")?;
        } else {
            fs::remove_file(backup.path().join(name))?;
        }
        assert!(restore_firewall(root, backup.path()).is_err(), "{name}");
        for (path, expected) in [
            ("ufw/user.rules", "changed-v4"),
            ("ufw/user6.rules", "changed-v6"),
            ("arivo/ufw-route-443", "changed"),
            ("arivo/ufw-route-80", "new"),
        ] {
            assert_eq!(
                fs::read_to_string(root.join(path))?,
                expected,
                "{name} / {path}"
            );
        }
    }
    Ok(())
}

#[test]
fn rejects_missing_ufw_oversized_receipts_and_untrusted_links() -> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let cfg = root.join("arivo");
    assert!(receipt_paths(&root.join("missing"))?.is_empty());
    let link = cfg.join("ufw-https");
    symlink(cfg.join("ufw-route-443"), &link)?;
    assert!(receipt_paths(&cfg).is_err());
    fs::remove_file(&link)?;
    fs::write(&link, vec![0; 8193])?;
    assert!(snapshot_firewall(root, tempfile::tempdir()?.path()).is_err());
    fs::remove_file(link)?;
    let v4 = root.join("ufw/user.rules");
    fs::remove_file(&v4)?;
    assert!(snapshot_firewall(root, tempfile::tempdir()?.path()).is_err());
    symlink(root.join("ufw/user6.rules"), v4)?;
    assert!(snapshot_firewall(root, tempfile::tempdir()?.path()).is_err());
    Ok(())
}

#[tokio::test]
async fn refuses_foreign_recovery_units_and_does_not_publish_when_timer_fails() -> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    // Public entry points stop before any system operation on an empty root.
    assert!(
        begin(root, "unsupported", &Text::literal(""))
            .await
            .is_err()
    );
    assert!(
        dispatch(root, "ports-confirm", json!({"ticket":"stale"}))
            .await
            .is_err()
    );
    assert_eq!(
        recover(root, None, true).await.is_ok(),
        crate::install::root()
    );
    assert!(outcome(root).is_null());
    let unit = root.join(RECOVERY);
    fs::write(&unit, "another application")?;
    assert!(
        prepare(root, "ports", &Text::literal("test"), &sys)
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&unit)?, "another application");
    assert!(fixture.calls().is_empty());
    fs::remove_file(&unit)?;
    fs::write(root.join("fail-schedule"), "")?;
    assert!(
        prepare(root, "ports", &Text::literal("test"), &sys)
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(unit)?, UNIT);
    assert!(
        fixture
            .calls()
            .starts_with("daemon-reload\nenable arivo-network-recover.service\n")
    );
    assert!(pending(root)?.is_null());
    assert!(fs::read_dir(root)?.all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("prepare-network-")
    }));
    assert_eq!(
        fs::read_to_string(root.join("ufw/user.rules"))?,
        "original-v4"
    );
    guard(root)
}

#[tokio::test]
async fn wrong_tickets_and_expired_confirmations_cannot_commit_or_cancel_another_operation()
-> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    let before = crate::now();
    let mut state = prepare(root, "ports", &Text::literal("я".repeat(710)), &sys).await?;
    let ticket = text(&state, "ticket")?.to_owned();
    assert!((before + 150..=crate::now() + 150).contains(&state["deadline"].as_i64().unwrap()));
    assert_eq!(text(&state, "summary")?.chars().count(), 640);
    let initial = fixture.calls();
    assert!(initial.contains("--on-active=150s --timer-property=AccuracySec=1s"));
    assert!(initial.contains(&format!(
        "--unit {} /usr/local/bin/arivo network-recover --ticket {ticket}",
        timer(&ticket)
    )));
    assert!(guard(root).is_err());
    assert!(
        prepare(root, "ports", &Text::literal("next"), &sys)
            .await
            .is_err()
    );
    fixture.change(&root.join(STATE))?;
    for (op, key) in [
        ("ports-confirm", "old"),
        ("ports-cancel", "old"),
        ("proxy-confirm", &ticket),
        ("proxy-cancel", &ticket),
    ] {
        assert!(
            operation(root, op, json!({"ticket":key}), &sys)
                .await
                .is_err()
        );
    }
    recover_pending(root, Some("old"), false, &sys).await?;
    assert_eq!(pending(root)?, state);
    state["deadline"] = json!(crate::now());
    fs::write(
        root.join(STATE).join("state.json"),
        serde_json::to_vec(&state)?,
    )?;
    assert!(
        operation(root, "ports-confirm", json!({"ticket":ticket}), &sys)
            .await
            .unwrap_err()
            .to_string()
            .contains("expired")
    );
    assert_eq!(fixture.calls(), initial);
    assert_eq!(
        fs::read_to_string(root.join("ufw/user.rules"))?,
        "changed-v4"
    );
    recover_pending(root, Some(&ticket), false, &sys).await?;
    let calls = fixture.calls();
    assert!(calls.ends_with(&format!(
        "reload\nstatus verbose\nstop --no-block {}.timer\n",
        timer(&ticket)
    )));
    assert_eq!(
        fs::read_to_string(root.join("ufw/user.rules"))?,
        "original-v4"
    );
    assert_eq!(outcome(root)["confirmed"], false);
    assert!(text(&outcome(root), "summary")?.starts_with("Confirmation time expired"));
    guard(root)?;
    recover_pending(root, Some(&ticket), false, &sys).await?;
    assert_eq!(fixture.calls(), calls);
    Ok(())
}

#[tokio::test]
async fn confirmation_cancels_the_matching_timer_and_reboot_reverts_only_unconfirmed_changes()
-> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    let first = prepare(root, "ports", &Text::literal("first"), &sys).await?;
    fixture.change(&root.join(STATE))?;
    let commit = operation(
        root,
        "ports-confirm",
        json!({"ticket":first["ticket"]}),
        &sys,
    )
    .await?;
    assert_eq!(commit["confirmed"], true);
    assert_eq!(outcome(root), commit);
    assert!(!fixture.calls().lines().any(|line| line == "reload"));
    let next = prepare(root, "ports", &Text::literal("second"), &sys).await?;
    assert_ne!(first["ticket"], next["ticket"]);
    write_atomic(&root.join(STATE).join(EXPECTED[0]), "third version", 0o600)?;
    fs::write(root.join("ufw/user.rules"), "third version")?;
    recover_pending(root, first["ticket"].as_str(), false, &sys).await?;
    assert_eq!(pending(root)?, next);
    assert_eq!(
        fs::read_to_string(root.join("ufw/user.rules"))?,
        "third version"
    );
    recover_pending(root, None, true, &sys).await?;
    assert_eq!(
        fs::read_to_string(root.join("ufw/user.rules"))?,
        "changed-v4"
    );
    assert!(text(&outcome(root), "summary")?.starts_with("Rollback after reboot"));
    assert_eq!(
        fixture
            .calls()
            .lines()
            .filter(|l| *l == "daemon-reload")
            .count(),
        1
    );
    guard(root)
}

#[tokio::test]
async fn failed_recovery_keeps_backup_until_reload_and_status_both_succeed() -> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    let state = prepare(root, "ports", &Text::literal("test"), &sys).await?;
    let data = json!({"ticket":state["ticket"]});
    fixture.change(&root.join(STATE))?;
    let saved = root.join(STATE).join("ufw/user6.rules");
    let bytes = fs::read(&saved)?;
    fs::remove_file(&saved)?;
    assert!(
        operation(root, "ports-cancel", data.clone(), &sys)
            .await
            .is_err()
    );
    assert_eq!(pending(root)?, state);
    assert!(!fixture.calls().lines().any(|line| line == "reload"));
    assert_eq!(fs::read_to_string(root.join("arivo/ufw-route-80"))?, "new");
    write_atomic(&saved, bytes, 0o600)?;
    for flag in ["fail-reload", "inactive"] {
        fs::write(root.join(flag), "")?;
        assert!(
            operation(root, "ports-cancel", data.clone(), &sys)
                .await
                .is_err()
        );
        assert_eq!(pending(root)?, state);
        assert!(outcome(root).is_null());
        assert!(saved.exists());
        fs::remove_file(root.join(flag))?;
    }
    let event = operation(root, "ports-cancel", data, &sys).await?;
    assert_eq!(event["confirmed"], false);
    assert!(text(&event, "summary")?.starts_with("The owner cancelled the changes"));
    assert_eq!(
        fs::read_to_string(root.join("ufw/user6.rules"))?,
        "original-v6"
    );
    assert_eq!(
        fixture.calls().lines().filter(|l| *l == "reload").count(),
        3
    );
    guard(root)
}

const ORIGINAL: &str = "### tuple ### allow tcp 2244 0.0.0.0/0 any 0.0.0.0/0 in\n-A ufw-user-input -p tcp --dport 2244 -j ACCEPT";
const NARROW: &str = "### tuple ### allow tcp 2244 0.0.0.0/0 any 192.0.2.0/24 in\n-A ufw-user-input -p tcp --dport 2244 -s 192.0.2.0/24 -j ACCEPT";
const MANUAL: &str = "### tuple ### deny udp 9000 0.0.0.0/0 any 0.0.0.0/0 in\n-A ufw-user-input -p udp --dport 9000 -j DROP";

fn rules(rows: &[&str]) -> String {
    format!(
        "*filter\n### RULES ###\n\n{}\n\n### END RULES ###\nCOMMIT\n",
        rows.join("\n\n")
    )
}

#[tokio::test]
async fn stale_recheck_before_first_command_does_not_restore_over_an_administrator() -> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    let state = prepare(root, "ports", &Text::literal("pending"), &sys).await?;
    let manual = rules(&[MANUAL]);
    fs::write(root.join("ufw/user.rules"), &manual)?;
    fs::write(root.join("arivo/ufw-route-80"), "external")?;
    // The failed apply and the independent timer both use finish_locked.
    finish_locked(root, &state, false, "server.network.failed", &sys).await?;
    assert_eq!(fs::read_to_string(root.join("ufw/user.rules"))?, manual);
    assert_eq!(
        fs::read_to_string(root.join("arivo/ufw-route-80"))?,
        "external"
    );
    assert!(!fixture.calls().lines().any(|l| l == "reload"));
    guard(root)
}

#[tokio::test]
async fn interrupted_insert_before_delete_cannot_be_confirmed_and_boot_restores_access()
-> Result<()> {
    for second_started in [false, true] {
        let fixture = Fixture::new()?;
        let root = fixture.dir.path();
        let sys = fixture.system();
        let file = root.join("ufw/user.rules");
        let before = rules(&[ORIGINAL, MANUAL]);
        fs::write(&file, &before)?;
        let state = prepare(root, "ports", &Text::literal("narrow SSH"), &sys).await?;
        let partial = rules(&[NARROW, ORIGINAL, MANUAL]);
        let expected = if second_started {
            rules(&[NARROW, MANUAL])
        } else {
            partial.clone()
        };
        write_atomic(&root.join(STATE).join(EXPECTED[0]), expected, 0o600)?;
        fs::write(&file, &partial)?;
        let error = operation(
            root,
            "ports-confirm",
            json!({"ticket":state["ticket"]}),
            &sys,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("Some changes were not applied"));
        assert_eq!(pending(root)?, state);
        assert!(outcome(root).is_null());
        assert_eq!(fs::read_to_string(&file)?, partial);
        recover_pending(root, None, true, &sys).await?;
        assert_eq!(fs::read_to_string(file)?, before);
        guard(root)?;
    }
    assert!(UNIT.contains("Restart=on-failure\nRestartSec=10s"));
    Ok(())
}

#[tokio::test]
async fn unrelated_manual_rules_survive_rollback_and_conflicting_edits_are_not_overwritten()
-> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    let v4 = root.join("ufw/user.rules");
    let v6 = root.join("ufw/user6.rules");
    fs::write(&v4, rules(&[ORIGINAL]))?;
    let state = prepare(root, "ports", &Text::literal("SSH policy"), &sys).await?;
    let dir = root.join(STATE);
    let planned = rules(&[NARROW]);
    write_atomic(&dir.join(EXPECTED[0]), &planned, 0o600)?;
    let seal = crate::util::digest(serde_json::to_vec(&(
        [planned.as_str(), "original-v6"],
        false,
        "deny",
    ))?);
    write_atomic(&dir.join("ufw-ready"), seal, 0o600)?;
    let replacement = NARROW.replace("allow", "deny").replace("ACCEPT", "DROP");
    fs::write(&v4, rules(&[&replacement]))?;
    let data = json!({"ticket":state["ticket"]});
    assert!(
        operation(root, "ports-confirm", data.clone(), &sys)
            .await
            .is_err()
    );
    assert!(
        operation(root, "ports-cancel", data.clone(), &sys)
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(&v4)?, rules(&[&replacement]));
    assert_eq!(pending(root)?, state);
    fs::write(&v4, rules(&[MANUAL, NARROW]))?;
    fs::write(&v6, "administrator IPv6")?;
    fs::write(root.join("arivo/ufw-https"), "another receipt")?;
    operation(root, "ports-cancel", data, &sys).await?;
    assert_eq!(fs::read_to_string(v4)?, rules(&[MANUAL, ORIGINAL]));
    assert_eq!(fs::read_to_string(v6)?, "administrator IPv6");
    assert_eq!(
        fs::read_to_string(root.join("arivo/ufw-https"))?,
        "another receipt"
    );
    guard(root)
}

#[tokio::test]
async fn rollback_outbox_survives_later_commits_and_is_idempotent_without_reader_credentials()
-> Result<()> {
    let fixture = Fixture::new()?;
    let root = fixture.dir.path();
    let sys = fixture.system();
    assert_eq!(rollback_log(root, Value::Null)?, json!([]));
    let mut tickets = Vec::new();
    for action in ["ports-cancel", "ports-cancel", "ports-confirm"] {
        let state = prepare(root, "ports", &Text::literal("manual TCP 443"), &sys).await?;
        fixture.change(&root.join(STATE))?;
        tickets.push(text(&state, "ticket")?.to_owned());
        operation(root, action, json!({"ticket":state["ticket"]}), &sys).await?;
    }
    assert_eq!(outcome(root)["confirmed"], true);
    let first = dispatch(root, "network-rollback-log", Value::Null).await?;
    assert_eq!(first.as_array().unwrap().len(), 2);
    for secret in tickets {
        assert!(!first.to_string().contains(&secret));
    }
    let db = crate::store::Store::open(&root.join("events.db"))?;
    db.run(|db|{
        db.execute_batch("CREATE TEMP TRIGGER fail_write BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'busy'); END")?;
        Ok(())
    }).await?;
    assert!(
        db.import_rollbacks(serde_json::from_value(first.clone())?)
            .await
            .is_err()
    );
    db.run(|db| {
        db.execute_batch("DROP TRIGGER fail_write")?;
        Ok(())
    })
    .await?;
    assert!(
        first
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.as_object().unwrap().len() == 3)
    );
    let second = rollback_log(root, json!({"labels":true}))?;
    assert!(
        second
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["presentation"]["key"] == "server.network.cancelled")
    );
    assert_eq!(second.as_array().unwrap().len(), 2);
    let trace = crate::trace::Trace {
        login: Some("reader".into()),
        ip: Some("192.0.2.1".parse()?),
        client: Some("Browser".into()),
        ..Default::default()
    };
    let ids = trace
        .scope(db.import_rollbacks(serde_json::from_value(second)?))
        .await?;
    db.import_rollbacks(serde_json::from_value(first.clone())?)
        .await?;
    let node = crate::node::Node::new(db, root.into(), None);
    let events = node.call("events", json!({"kind":"network"})).await?;
    assert_eq!(events.as_array().unwrap().len(), 2);
    for row in events.as_array().unwrap() {
        assert_eq!(row["actor"], "system");
        assert_eq!(row["presentation"]["key"], "server.network.cancelled");
        assert_eq!(row["labels"]["method"], "server.trace.network_recovery");
        assert!(row["ip"].is_null() && row["login"].is_null() && row["client"].is_null());
        assert!(
            first
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["time"] == row["ts"] && r["summary"] == row["message"])
        );
    }
    assert!(rollback_log(root, json!(["../state.json"])).is_err());
    assert!(!crate::node::Node::read_only("network-rollback-log"));
    assert!(
        node.call(
            "network-rollback-log",
            json!({"request_id":uuid::Uuid::new_v4()})
        )
        .await
        .is_err()
    );
    assert_eq!(
        rollback_log(root, Value::Null)?.as_array().unwrap().len(),
        2
    );
    rollback_log(root, json!(ids))?;
    assert_eq!(fs::read_dir(root.join(AUDIT))?.count(), 0);
    assert_eq!(rollback_log(root, Value::Null)?, json!([]));
    Ok(())
}
