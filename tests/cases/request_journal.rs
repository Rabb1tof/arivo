//! Temporary SQLite and local broker transcripts only. Never start a proxy.
use super::*;

fn sample() -> Event {
    Event {
        ts: now(),
        origin: "panel".into(),
        client: "192.0.2.9".into(),
        actor: "sample-owner".into(),
        user_agent: "sample-client".into(),
        ..Event::default()
    }
}

async fn loaded() -> Result<(Journal, Store, Value)> {
    let log = Journal::default();
    let db = Store::open(std::path::Path::new(":memory:"))?;
    log.call(&db,&Client(None),"access-log-save",json!({
        "settings":{"enabled":true,"identify":true,"user_agent":true,"full_ip":true},"confirm":true
    })).await?;
    log.accept(sample());
    log.flush(&db).await?;
    log.accept(sample());
    let view = log
        .call(&db, &Client(None), "access-log-settings", json!({}))
        .await?;
    let reset = json!({"settings":{"enabled":true},"confirm":true,"revision":view["revision"],"clear_history":true});
    Ok((log, db, reset))
}

async fn block_deletion(db: &Store) -> Result<()> {
    db.run(|c| {
        Ok(c.execute_batch(
            "CREATE TEMP TRIGGER fail_delete BEFORE DELETE ON requests
        BEGIN SELECT RAISE(FAIL,'controlled'); END;",
        )?)
    })
    .await
}

#[tokio::test]
async fn headers_only_purge_preserves_events_through_rollback_and_delayed_proxy_records()
-> Result<()> {
    let (log, db, _) = loaded().await?;
    let client = Client(None);
    let status = log
        .call(&db, &client, "access-log-settings", json!({}))
        .await?;
    let mut policy: Settings = serde_json::from_value(status["settings"].clone())?;
    policy.user_agent_raw = true;
    policy.proxy = true;
    let journal = log.clone();
    let next = policy.clone();
    db.run(move |tx| journal.persist(tx, Some(&next), false))
        .await?;
    let boundary = log.active.read().unwrap().header_since;
    assert!(boundary > 0);
    for ts in [boundary, boundary + 1] {
        let mut row = sample();
        row.ts = ts;
        row.origin = "traefik".into();
        row.read_agent("curl/8.5.0", true);
        log.accept(row);
    }
    let include = json!({"include_user_agent_raw":true});
    let view = log
        .call(&db, &client, "access-log", include.clone())
        .await?;
    let rows = view["items"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["user_agent_raw"], "curl/8.5.0");
    assert!(rows[1].get("user_agent_raw").is_none());
    assert_eq!(rows[1]["agent_details"]["version"], "8.5.0");
    let mut pending = sample();
    pending.read_agent("Wget/1.2", true);
    log.accept(pending);
    let first = log.active.read().unwrap().settings.clone();
    policy.user_agent_raw = false;
    db.run(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER fail_scrub BEFORE UPDATE ON requests
            BEGIN SELECT RAISE(FAIL,'controlled'); END;",
        )?;
        Ok(())
    })
    .await?;
    let journal = log.clone();
    let next = policy.clone();
    assert!(
        db.run(move |tx| journal.persist(tx, Some(&next), false))
            .await
            .is_err()
    );
    assert_eq!(log.buffer.lock().unwrap()[0].user_agent_raw, "Wget/1.2");
    assert!(log.active.read().unwrap().settings == first);
    db.run(|db| {
        db.execute_batch("DROP TRIGGER fail_scrub")?;
        Ok(())
    })
    .await?;
    let journal = log.clone();
    db.run(move |tx| journal.persist(tx, Some(&policy), false))
        .await?;
    let list = log.call(&db, &client, "access-log", include).await?;
    assert_eq!(list["items"].as_array().unwrap().len(), 5);
    assert_eq!(list["items"][0]["user_agent"], "Wget");
    db.run(|db|{
        let n:i64=db.query_row("SELECT COUNT(*) FROM requests WHERE body LIKE '%user_agent_raw%' OR body LIKE '%user_agent_hidden%'",[],|r|r.get(0))?;
        assert_eq!(n,0);
        Ok(())
    }).await?;
    Ok(())
}

#[tokio::test]
async fn privacy_reset_rolls_back_policy_and_buffer_together_on_failed_delete() -> Result<()> {
    let (log, db, reset) = loaded().await?;
    let client = Client(None);
    block_deletion(&db).await?;
    assert!(
        log.call(&db, &client, "access-log-save", reset.clone())
            .await
            .is_err()
    );
    let old = log
        .call(&db, &client, "access-log-settings", json!({}))
        .await?;
    assert_eq!(old["revision"], reset["revision"]);
    assert!(
        old["settings"]["full_ip"] == true
            && db
                .load::<Settings>("request-policy")
                .await?
                .unwrap()
                .full_ip
    );
    assert_eq!(log.buffer.lock().unwrap().len(), 1);
    assert_eq!(
        db.run(
            |c| Ok(c.query_row("SELECT COUNT(*) FROM requests", [], |row| row
                .get::<_, i64>(0))?)
        )
        .await?,
        1
    );
    db.run(|c| Ok(c.execute_batch("DROP TRIGGER fail_delete")?))
        .await?;
    log.call(&db, &client, "access-log-save", reset.clone())
        .await?;
    assert!(
        log.call(&db, &client, "access-log-save", reset)
            .await
            .is_err()
    );
    assert_eq!(
        log.call(&db, &client, "access-log", json!({})).await?["items"],
        json!([])
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_flush_or_manual_clear_preserves_the_pending_batch() -> Result<()> {
    let (log, db, _) = loaded().await?;
    log.missing.store(3, Ordering::Relaxed);
    db.run(|c| {
        Ok(c.execute_batch(
            "CREATE TEMP TRIGGER fail_append BEFORE INSERT ON requests
        BEGIN SELECT RAISE(FAIL,'controlled'); END;",
        )?)
    })
    .await?;
    assert!(log.flush(&db).await.is_err());
    db.run(|c| Ok(c.execute_batch("DROP TRIGGER fail_append")?))
        .await?;
    block_deletion(&db).await?;
    let client = Client(None);
    assert!(
        log.call(&db, &client, "access-log-clear", json!({"confirm":true}))
            .await
            .is_err()
    );
    assert_eq!(log.buffer.lock().unwrap().len(), 1);
    assert_eq!(log.missing.load(Ordering::Relaxed), 3);
    db.run(|c| Ok(c.execute_batch("DROP TRIGGER fail_delete")?))
        .await?;
    let rows = log.call(&db, &client, "access-log-full", json!({})).await?;
    assert_eq!(rows["items"].as_array().unwrap().len(), 2);
    log.call(&db, &client, "access-log-clear", json!({"confirm":true}))
        .await?;
    assert_eq!(log.missing.load(Ordering::Relaxed), 0);
    assert_eq!(
        log.call(&db, &client, "access-log-full", json!({})).await?["items"],
        json!([])
    );
    Ok(())
}

#[tokio::test]
async fn increasing_only_retention_keeps_in_flight_requests() -> Result<()> {
    for (days, mib, enabled, keep) in [
        (14, 100, true, true),
        (7, 200, true, true),
        (14, 200, true, true),
        (3, 100, true, false),
        (7, 50, true, false),
        (14, 200, false, false),
    ] {
        let (log, db, _) = loaded().await?;
        let pending = log.clone();
        let (start, ready) = tokio::sync::oneshot::channel();
        let (release, end) = tokio::sync::oneshot::channel();
        let capture = tokio::spawn(async move {
            capture(&pending, sample(), async {
                identity("during-change");
                start.send(()).unwrap();
                end.await.unwrap();
                axum::response::Response::new(axum::body::Body::empty())
            })
            .await
        });
        ready.await?;
        let mut next = log.active.read().unwrap().settings.clone();
        next.days = days;
        next.mib = mib;
        next.enabled = enabled;
        log.call(
            &db,
            &Client(None),
            "access-log-save",
            json!({"settings":next,"confirm":true}),
        )
        .await?;
        release.send(()).unwrap();
        assert!(capture.await?.status().is_success());
        let rows = log
            .call(&db, &Client(None), "access-log", json!({}))
            .await?;
        assert_eq!(
            rows["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["actor"] == "during-change"),
            keep
        );
    }
    Ok(())
}

#[tokio::test]
async fn domain_view_ignores_dedicated_ports_and_unknown_projects_after_global_collection()
-> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let settings = Settings {
        enabled: true,
        proxy: true,
        ..Default::default()
    };
    db.save("request-policy", &settings).await?;
    let log = Journal::default();
    log.start(db.clone(), Client(None)).await?;
    for (instance, port_route) in [
        ("first:prod", false),
        ("second:prod", true),
        ("@unknown", false),
    ] {
        log.accept(Event {
            origin: "traefik".into(),
            instance: instance.into(),
            host: "app.example.org".into(),
            port_route,
            ..sample()
        });
    }
    let all = log
        .call(&db, &Client(None), "access-log", json!({}))
        .await?;
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
    let domain = log
        .call(
            &db,
            &Client(None),
            "access-log",
            json!({"host":"app.example.org"}),
        )
        .await?;
    assert_eq!(domain["items"].as_array().unwrap().len(), 1);
    assert_eq!(domain["items"][0]["instance"], "first:prod");
    Ok(())
}

#[tokio::test]
async fn a_changed_project_filter_never_admits_a_delayed_proxy_event_from_the_old_scope()
-> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let mut settings = Settings {
        enabled: true,
        proxy: true,
        projects: vec!["old".into()],
        ..Default::default()
    };
    db.save("request-policy", &settings).await?;
    let log = Journal::default();
    log.start(db.clone(), Client(None)).await?;
    settings.projects = vec!["new".into()];
    log.call(
        &db,
        &Client(None),
        "access-log-save",
        json!({"settings":settings,"confirm":true}),
    )
    .await?;
    let cutoff = db.load::<i64>("request-proxy-through").await?.unwrap();
    let reloaded = Journal::default();
    reloaded.start(db.clone(), Client(None)).await?;
    for ts in [cutoff - 1, cutoff, cutoff + 1] {
        reloaded.accept(Event {
            origin: "traefik".into(),
            instance: "new:prod".into(),
            ts,
            ..sample()
        });
    }
    let reply = reloaded
        .call(&db, &Client(None), "access-log", json!({}))
        .await?;
    assert_eq!(reply["items"].as_array().unwrap().len(), 1);
    assert_eq!(reply["items"][0]["ts"], cutoff + 1);
    Ok(())
}

#[tokio::test]
async fn in_flight_panel_calls_and_delayed_proxy_rows_cannot_undo_a_reset() -> Result<()> {
    for clear in [true, false] {
        let (log, db, reset) = loaded().await?;
        let client = Client(None);
        let (begin, entered) = tokio::sync::oneshot::channel();
        let (release, finish) = tokio::sync::oneshot::channel();
        let other = log.clone();
        let old = tokio::spawn(async move {
            capture(&other, sample(), async {
                identity("old-user");
                begin.send(()).unwrap();
                finish.await.unwrap();
                axum::response::Response::new(axum::body::Body::empty())
            })
            .await
        });
        entered.await?;
        let rich = log
            .call(&db, &client, "access-log-settings", json!({}))
            .await?;
        if clear {
            log.call(&db, &client, "access-log-clear", json!({"confirm":true}))
                .await?;
        } else {
            log.call(&db, &client, "access-log-save", reset).await?;
            let restricted = log
                .call(&db, &client, "access-log-settings", json!({}))
                .await?;
            log.call(
                &db,
                &client,
                "access-log-save",
                json!({"settings":rich["settings"],"confirm":true,
                "revision":restricted["revision"]}),
            )
            .await?;
        }
        release.send(()).unwrap();
        assert!(old.await?.status().is_success());
        log.accept(Event {
            actor: "new-user".into(),
            ..sample()
        });
        let reply = log.call(&db, &client, "access-log-full", json!({})).await?;
        assert_eq!(reply["items"].as_array().unwrap().len(), 1);
        assert_eq!(reply["items"][0]["actor"], "new-user");
        let through = db.load::<i64>("request-proxy-through").await?.unwrap();
        let mut retained = db.load::<Settings>("request-policy").await?.unwrap();
        retained.proxy = true;
        db.save("request-policy", &retained).await?;
        let restored = Journal::default();
        restored.start(db.clone(), client.clone()).await?;
        for ts in [through - 1, through, through + 1] {
            restored.accept(Event {
                origin: "traefik".into(),
                ts,
                ..sample()
            });
        }
        let rows = restored
            .call(&db, &client, "access-log-full", json!({"origin":"traefik"}))
            .await?;
        assert_eq!(rows["items"].as_array().unwrap().len(), 1);
        assert_eq!(rows["items"][0]["ts"], through + 1);
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_before_admission_does_not_change_the_journal() -> Result<()> {
    let (log, db, reset) = loaded().await?;
    let client = Client(None);
    {
        let _hold = log.write.lock().await;
        tokio::select! {
            biased;
            _=log.call(&db,&client,"access-log-save",reset.clone())=>panic!("busy writer admitted the change"),
            _=tokio::task::yield_now()=>{}
        }
    }
    tokio::task::yield_now().await;
    let view = log
        .call(&db, &client, "access-log-settings", json!({}))
        .await?;
    assert_eq!(view["revision"], reset["revision"]);
    assert_eq!(
        log.call(&db, &client, "access-log-full", json!({})).await?["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    Ok(())
}

#[tokio::test]
async fn draining_proxy_data_does_not_lose_uncommitted_events_when_clear_fails() -> Result<()> {
    use crate::broker::{read_packet, write_packet};
    use tokio::net::UnixListener;
    let log = Journal::default();
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let policy = Settings {
        enabled: true,
        proxy: true,
        full_ip: true,
        ..Default::default()
    };
    db.save("request-policy", &policy).await?;
    log.start(db.clone(), Client(None)).await?;
    log.accept(sample());
    log.flush(&db).await?;
    block_deletion(&db).await?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mock-broker");
    let listener = UnixListener::bind(&path)?;
    let client = Client(Some(path));
    let proxy = async {
        let (mut socket, _) = listener.accept().await?;
        let task: Task = serde_json::from_slice(&read_packet(&mut socket).await?)?;
        assert!(matches!(task, Task::Observe { settings: None, .. }));
        let entry = Event {
            origin: "caddy".into(),
            ..sample()
        };
        write_packet(
            &mut socket,
            &serde_json::to_vec(&json!({"data":{"events":[entry]}}))?,
        )
        .await
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        let (sent, clear) = tokio::join!(
            proxy,
            log.call(&db, &client, "access-log-clear", json!({"confirm":true}))
        );
        sent?;
        assert!(clear.is_err());
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    db.run(|c| Ok(c.execute_batch("DROP TRIGGER fail_delete")?))
        .await?;
    let rows = log.call(&db, &client, "access-log-full", json!({})).await?;
    assert_eq!(rows["items"].as_array().unwrap().len(), 2);
    assert_eq!(rows["items"][0]["origin"], "caddy");
    assert_eq!(rows["items"][1]["origin"], "panel");
    Ok(())
}

#[tokio::test]
async fn cancellation_after_admission_finishes_the_reset_and_rejects_a_waiting_stale_form()
-> Result<()> {
    let (log, db, reset) = loaded().await?;
    let blocked = db.clone();
    let (started, waiting) = tokio::sync::oneshot::channel();
    let (resume, go) = std::sync::mpsc::channel();
    let hold = tokio::spawn(async move {
        blocked
            .run(move |_| {
                started.send(()).unwrap();
                go.recv_timeout(Duration::from_secs(8))?;
                Ok(())
            })
            .await
    });
    waiting.await?;
    let worker = log.clone();
    let store = db.clone();
    let request = reset.clone();
    let task = tokio::spawn(async move {
        worker
            .call(&store, &Client(None), "access-log-save", request)
            .await
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while log.write.try_lock().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let client = Client(None);
    let stale = log.call(&db, &client, "access-log-save", reset);
    tokio::pin!(stale);
    tokio::select! {
        biased;
        _=&mut stale=>panic!("a second change passed the active writer"),
        _=tokio::task::yield_now()=>{}
    }
    resume.send(())?;
    hold.await??;
    assert!(
        tokio::time::timeout(Duration::from_secs(5), stale)
            .await?
            .is_err()
    );
    assert!(
        !db.load::<Settings>("request-policy")
            .await?
            .unwrap()
            .full_ip
    );
    assert_eq!(
        log.call(&db, &client, "access-log", json!({})).await?["items"],
        json!([])
    );
    Ok(())
}

#[tokio::test]
async fn failed_reset_compensates_a_proxy_switch_even_if_the_http_client_leaves() -> Result<()> {
    use crate::broker::{read_packet, write_packet};
    use tokio::net::UnixListener;
    for restore in [true, false] {
        let (log, db, mut reset) = loaded().await?;
        reset["settings"]["panel"] = json!(false);
        reset["settings"]["proxy"] = json!(true);
        block_deletion(&db).await?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mock-broker");
        let listener = UnixListener::bind(&path)?;
        let client = Client(Some(path));
        let worker = log.clone();
        let store = db.clone();
        let submitted =
            tokio::spawn(
                async move { worker.call(&store, &client, "access-log-save", reset).await },
            );
        tokio::time::timeout(Duration::from_secs(8), async {
            for (enable, ua) in [(true, false), (false, true)] {
                let (mut socket, _) = listener.accept().await?;
                let task: Task = serde_json::from_slice(&read_packet(&mut socket).await?)?;
                let Task::Observe {
                    settings,
                    filter: None,
                    user_agent,
                    user_agent_raw: false,
                } = task
                else {
                    panic!("unexpected task")
                };
                assert_eq!((settings, user_agent), (Some(enable), ua));
                if enable && restore {
                    submitted.abort();
                }
                let result = if enable || restore {
                    json!({"data":true})
                } else {
                    json!({"error":"mock rollback failed"})
                };
                write_packet(&mut socket, &serde_json::to_vec(&result)?).await?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        if restore {
            assert!(submitted.await.unwrap_err().is_cancelled());
        } else {
            let result = submitted.await?.unwrap_err();
            assert!(result.to_string().contains("Proxy rollback is unconfirmed"));
            let view = crate::language::resolve("panel", "ru")
                .scope(async {
                    log.call(&db, &Client(None), "access-log-settings", json!({}))
                        .await
                })
                .await?;
            assert!(
                view["warning"]
                    .as_str()
                    .unwrap()
                    .contains("Возврат режима прокси")
            );
            assert_eq!(view["warning_keys"], json!(["server.request.rollback"]));
        }
        let _guard = log.write.lock().await;
        let policy = db.load::<Settings>("request-policy").await?.unwrap();
        assert!(!policy.proxy && policy.full_ip);
        assert_eq!(log.buffer.lock().unwrap().len(), 1);
        assert!(log.panel());
    }
    Ok(())
}

#[test]
fn log_warning_ids_are_optional_and_bounded() {
    let literal = "original <detail>";
    for malformed in [
        Value::Null,
        json!(["server.request.missing"]),
        json!(["server.api.denied"]),
        json!([
            "server.request.legacy",
            "server.request.delayed",
            "server.request.replaced"
        ]),
        json!([123]),
    ] {
        let mut reply = json!({"warning":literal,"warning_keys":malformed});
        present("access-log-settings", &mut reply);
        assert_eq!(reply, json!({"warning":literal}));
    }
    let plain = anyhow::anyhow!("sensitive provider output");
    let fallback = Msg("server.request.read_error");
    assert_eq!(
        Warning::failure(&plain, fallback).attach(json!({}))["warning"],
        fallback.to_string()
    );
    let known = Msg("server.request.unreadable");
    assert_eq!(
        Warning::failure(&known.into(), fallback).attach(json!({}))["warning"],
        known.to_string()
    );
}
