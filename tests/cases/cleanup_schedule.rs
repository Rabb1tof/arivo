use super::*;
use crate::broker::{read_packet, write_packet};
use tokio::net::UnixListener;

// 2026-12-28 (Monday), 17:47 in Moscow.
const SLOT: i64 = 1_798_469_220;

async fn fixture(mode: &str) -> Result<(tempfile::TempDir, Node, UnixListener)> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("scheduler.sock");
    let listener = UnixListener::bind(&socket)?;
    let db = Store::open(&dir.path().join("state.db"))?;
    let policy = Policy {
        mode: mode.into(),
        hour: 17,
        minute: 47,
        weekday: 0,
        ..Default::default()
    };
    db.save("cleanup", &policy).await?;
    db.save("cleanup-since", &(SLOT - 600)).await?;
    let node = Node::new(db, dir.path().to_owned(), Some(socket));
    Ok((dir, node, listener))
}

async fn answer(server: &UnixListener, remove: bool, reply: Value) -> Result<()> {
    let (mut client, _) = server.accept().await?;
    let task: Task = serde_json::from_slice(&read_packet(&mut client).await?)?;
    match task {
        Task::Cleanup { confirm: None, .. } => assert!(!remove),
        Task::AutoCleanup {
            rules,
            confirm,
            deadline,
        } => {
            assert_eq!(deadline % 60, 0);
            assert!(rules.automatic() && remove);
            assert_eq!(confirm, "receipt");
        }
        _ => bail!("unexpected scheduled action"),
    }
    write_packet(&mut client, &serde_json::to_vec(&json!({"data":reply}))?).await
}

#[test]
fn full_manual_and_scheduled_results_keep_the_original_and_each_warning() -> Result<()> {
    let run = Run {
        slot: SLOT,
        policy: Policy {
            mode: "auto".into(),
            ..Policy::default()
        },
        revision: None,
    };
    let report = json!({"count":5,"bytes":4096,"remaining":8,"journal_done":true,"journal_freed":42,"free_change":-1536,"incomplete":true});
    let last = run.summary(SLOT, &report)?;
    let text = Text::from_server(&last["presentation"]).unwrap();
    let mut status = json!({"schedule":{"last":last},"events":[last]});
    crate::store::present("cleanup-policy", &mut status);
    assert_eq!(status["schedule"]["last"]["message"], last["message"]);
    assert_eq!(
        status["schedule"]["last"]["display"]["message"],
        text.english()
    );
    assert_eq!(status["events"][0]["display"]["message"], text.english());
    for (tag, needle, size, warning) in [
        ("en", "Actions completed", "−1.5 KiB", "incomplete"),
        ("ru", "Выполнено действий", "−1,5 КиБ", "неполный"),
        ("de", "Abgeschlossene Aktionen", "−1,5 KiB", "unvollständig"),
    ] {
        let line = text.render(crate::language::resolve("panel", tag));
        for part in [needle, size, "42", "8", warning] {
            assert!(line.contains(part), "{tag} · {part} · {line}");
        }
    }
    let mut item = json!({"items":[{"kind":4,"name":"legacy","id":"original","labels":{"name":{"key":"server.clean_run.rotate","args":{"count":30}}}}],"confirmed":"review-v1"});
    crate::store::present("cleanup-preview", &mut item);
    assert_eq!(item["confirmed"], "review-v1");
    assert_eq!(item["items"][0]["name"], "legacy");
    assert!(field(&item["items"][0]["display"], "name").contains("30"));
    for failure in [
        Failure::Partial,
        Failure::Denied,
        Failure::Rejected,
        Failure::Changed,
        Failure::AptBusy,
    ] {
        assert_eq!(
            crate::problem::presentation(&failure.into()).unwrap().key,
            failure.label().0
        );
    }
    Ok(())
}

#[tokio::test]
async fn moscow_1747_claims_once_and_shows_empty_and_delayed_reports() -> Result<()> {
    let (_dir, node, server) = fixture("report").await?;
    node.cleanup_at(SLOT - 1).await?;
    let before = node.cleanup_status(SLOT - 1).await?;
    assert_eq!(before["server_sources"], true);
    assert_eq!(
        before["schedule"],
        json!({"server_time":SLOT-1,"active_since":SLOT-600,"next":SLOT,"last":null})
    );
    let empty = json!({"count":0,"bytes":0,"remaining":0,"confirmed":"receipt","items":[]});
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(
            node.cleanup_at(SLOT + 1),
            node.cleanup_at(SLOT + 1),
            answer(&server, false, empty)
        )
    })
    .await??;
    let now = node.cleanup_status(SLOT + 2).await?;
    let last = &now["schedule"]["last"];
    assert_eq!(last["slot"], SLOT);
    assert_eq!(last["state"], "empty");
    assert_eq!(last["count"], 0);
    assert!(field(last, "message").contains("17:47 MSK"));
    assert_eq!(last["presentation"]["key"], "server.clean_run.report");
    assert!(last.get("confirmed").is_none());
    assert_eq!(now["events"].as_array().unwrap().len(), 1);
    assert_eq!(now["schedule"]["next"], SLOT + DAY);
    let late = SLOT + DAY + 24 * 60;
    let report = json!({"count":3,"bytes":4096,"remaining":4,"journal":true,"confirmed":"receipt"});
    tokio::try_join!(
        node.schedule_cleanup(|| late, true),
        answer(&server, false, report)
    )?;
    let status = node.maintenance("cleanup-policy", json!({})).await?;
    let record = &status["schedule"]["last"];
    assert_eq!(record["slot"], SLOT + DAY);
    assert_eq!(record["state"], "done");
    assert_eq!(record["remaining"], 4);
    assert_eq!(record["journal"], true);
    assert!(field(record, "message").contains("18:11 MSK"));
    let caption = Text::from_server(&record["presentation"]).unwrap();
    let ru = caption.render(crate::language::resolve("panel", "ru"));
    assert!(ru.contains("18:11 МСК") && ru.contains("заранее неизвестен"));
    assert!(ru.contains("4 КиБ") && ru.contains("ещё 4"));
    let de = caption.render(crate::language::resolve("panel", "de"));
    assert!(de.contains("18:11 MSK") && de.contains("4 KiB") && de.contains("nicht vorhersagen"));
    Ok(())
}

#[tokio::test]
async fn enabling_a_report_during_the_minute_does_not_backdate_it() -> Result<()> {
    let (_dir, node, server) = fixture("report").await?;
    node.db.save("cleanup-since", &(SLOT + 2)).await?;
    assert_eq!(
        node.cleanup_status(SLOT + 2).await?["schedule"]["next"],
        SLOT + DAY
    );
    tokio::time::timeout(Duration::from_secs(2), node.cleanup_at(SLOT + 60)).await??;
    assert!(node.cleanup_status(SLOT + 60).await?["schedule"]["last"].is_null());
    tokio::try_join!(
        node.cleanup_at(SLOT + DAY),
        answer(&server, false, json!({"count":0,"bytes":0}))
    )?;
    assert_eq!(
        node.cleanup_status(SLOT + DAY).await?["schedule"]["last"]["state"],
        "empty"
    );
    Ok(())
}

#[tokio::test]
async fn weekly_report_expires_after_a_day_and_a_saved_pause_is_visible() -> Result<()> {
    let (_dir, node, server) = fixture("report").await?;
    let mut policy: Policy = node.db.load("cleanup").await?.unwrap();
    policy.weekday = 1;
    node.db.save("cleanup", &policy).await?;
    let last = SLOT + DAY;
    assert_eq!(
        node.cleanup_status(last).await?["schedule"]["next"],
        SLOT + 7 * DAY
    );
    node.cleanup_at(last).await?;
    assert_eq!(
        node.cleanup_status(last).await?["schedule"]["last"]["state"],
        "skipped"
    );
    policy.mode = "off".into();
    let start = now();
    node.maintenance("save-cleanup", json!({"policy":policy}))
        .await?;
    let status = node.maintenance("cleanup-policy", json!({})).await?;
    assert!(status["schedule"]["next"].is_null());
    assert!(status["schedule"]["active_since"].as_i64().unwrap() >= start);
    node.cleanup_at(SLOT + 7 * DAY).await?;
    assert_eq!(node.db.load::<i64>("last_cleanup").await?, Some(SLOT / 60));
    assert!(
        tokio::time::timeout(Duration::from_millis(30), server.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn report_waits_for_a_short_job_then_keeps_background_packages_queued() -> Result<()> {
    let (_dir, node, server) = fixture("report").await?;
    let slot = node.jobs.acquire().await?;
    let package = json!({"id":Uuid::new_v4(),"selection":{"start":0,"end":1}});
    node.db.save("os-maintenance-window", &package).await?;
    let preview = async {
        while node.db.load::<Value>("cleanup-result").await?.is_none() {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            node.cleanup_status(SLOT).await?["schedule"]["last"]["state"],
            "running"
        );
        drop(slot);
        let (mut client, _) = server.accept().await?;
        assert!(matches!(
            serde_json::from_slice::<Task>(&read_packet(&mut client).await?)?,
            Task::Cleanup { confirm: None, .. }
        ));
        // Even an expired job cannot be consumed while the preview owns the server slot.
        crate::packages::tick(&node).await?;
        assert_eq!(
            node.db.load::<Value>("os-maintenance-window").await?,
            Some(package)
        );
        let result = json!({"data":{"count":0,"bytes":0}});
        write_packet(&mut client, &serde_json::to_vec(&result)?).await
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(node.cleanup_at(SLOT), preview)
    })
    .await??;
    assert_eq!(
        node.cleanup_status(SLOT).await?["schedule"]["last"]["state"],
        "empty"
    );
    // The local scheduler now sees the elapsed window. No package is dispatched.
    crate::packages::tick(&node).await?;
    assert!(
        node.db
            .load::<Value>("os-maintenance-window")
            .await?
            .is_none()
    );
    assert_eq!(
        node.db.load::<Value>("os-window-result").await?.unwrap()["state"],
        "failed"
    );
    Ok(())
}

#[tokio::test]
async fn auto_never_catches_up_or_repeats_a_busy_or_reconfigured_slot() -> Result<()> {
    let (_dir, node, server) = fixture("auto").await?;
    let occupied = node.jobs.acquire().await?;
    node.cleanup_at(SLOT + 59).await?;
    let status = node.cleanup_status(SLOT + 59).await?;
    assert_eq!(status["schedule"]["last"]["state"], "busy");
    assert_eq!(
        status["schedule"]["last"]["presentation"]["args"]["message"]["key"],
        "server.clean_run.busy"
    );
    drop(occupied);
    node.cleanup_at(SLOT + 59).await?;
    node.cleanup_at(SLOT + DAY + 60).await?;
    assert_eq!(
        node.cleanup_status(SLOT + DAY + 60).await?["schedule"]["last"]["state"],
        "skipped"
    );

    let new = SLOT + 2 * DAY;
    node.db.save("cleanup-since", &(new + 1)).await?;
    node.cleanup_at(new + 2).await?;
    assert_eq!(
        node.db.load::<i64>("last_cleanup").await?,
        Some((SLOT + DAY) / 60)
    );
    node.db.delete("cleanup-since").await?;
    node.schedule_cleanup(|| new + DAY, true).await?;
    assert_eq!(node.db.load::<i64>("cleanup-since").await?, Some(new + DAY));
    assert_eq!(
        node.db.load::<i64>("last_cleanup").await?,
        Some((SLOT + DAY) / 60)
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(30), server.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn expired_preview_and_empty_auto_never_dispatch_delete_but_journal_actions_count()
-> Result<()> {
    let (_dir, node, server) = fixture("auto").await?;
    let run = node.reserve_cleanup(SLOT, false).await?.unwrap();
    let at = std::cell::Cell::new(SLOT);
    let mut sent = false;
    let preview = async {
        let (mut client, _) = server.accept().await?;
        assert!(matches!(
            serde_json::from_slice::<Task>(&read_packet(&mut client).await?)?,
            Task::Cleanup { confirm: None, .. }
        ));
        at.set(SLOT + 60);
        let r = json!({"data":{"count":1,"bytes":0,"confirmed":"receipt"}});
        write_packet(&mut client, &serde_json::to_vec(&r)?).await
    };
    let (status, _) = tokio::try_join!(node.run_cleanup(&run, || at.get(), &mut sent), preview)?;
    assert!(!sent);
    assert_eq!(status["state"], "skipped");
    let empty = json!({"count":0,"bytes":0,"confirmed":"receipt"});
    tokio::try_join!(node.cleanup_at(SLOT + DAY), answer(&server, false, empty))?;
    assert_eq!(
        node.cleanup_status(SLOT + DAY).await?["schedule"]["last"]["state"],
        "empty"
    );
    let next = SLOT + 2 * DAY;
    let action = async {
        answer(
            &server,
            false,
            json!({"count":1,"bytes":0,"journal":true,"confirmed":"receipt"}),
        )
        .await?;
        answer(
            &server,
            true,
            json!({"count":1,"bytes":0,"journal_done":true,"journal_freed":42}),
        )
        .await
    };
    tokio::try_join!(node.cleanup_at(next), action)?;
    let out = node.cleanup_status(next).await?;
    let last = &out["schedule"]["last"];
    assert_eq!(last["state"], "done");
    assert_eq!(last["count"], 1);
    assert_eq!(last["journal_done"], true);
    assert_eq!(last["journal_freed"], 42);
    let caption = Text::from_server(&last["presentation"]).unwrap();
    assert!(field(last, "message").contains("42 B"));
    let ru = caption.render(crate::language::resolve("panel", "ru"));
    assert!(ru.contains("42 Б") && !ru.contains("0 Б"));
    Ok(())
}

#[tokio::test]
async fn manual_cleanup_keeps_the_typed_refusal_from_an_older_executor() -> Result<()> {
    let (_dir, node, server) = fixture("off").await?;
    for (selected, failure) in [(false, Failure::Changed), (true, Failure::Partial)] {
        let task = if selected {
            Task::SelectedCleanup {
                rules: Policy::default(),
                confirm: Some("review".into()),
                only: vec!["file".into()],
            }
        } else {
            Task::Cleanup {
                rules: Policy::default(),
                confirm: Some("review".into()),
            }
        };
        let worker = async {
            let (mut client, _) = server.accept().await?;
            let got: Task = serde_json::from_slice(&read_packet(&mut client).await?)?;
            assert_eq!(matches!(got, Task::SelectedCleanup { .. }), selected);
            let reply = json!({"error":"old executor text","cleanup_failure":failure});
            write_packet(&mut client, &serde_json::to_vec(&reply)?).await
        };
        let (result, sent) = tokio::join!(node.broker.run(task), worker);
        sent?;
        let error = result.unwrap_err();
        assert_eq!(
            error.downcast_ref::<Failure>().map(|f| f.label().0),
            Some(failure.label().0)
        );
        for tag in ["en", "ru", "de"] {
            let language = crate::language::resolve("panel", tag);
            let body = language
                .scope(async { crate::problem::payload(&error, 360) })
                .await;
            assert_eq!(body["presentation"]["key"], failure.label().0);
            assert_eq!(
                body["error"],
                failure.label().presentation().render(language)
            );
            assert!(!body.to_string().contains("old executor text"));
        }
    }
    // A preview cannot have deleted anything. An unrelated operation,
    // a future code or a scheduler-only failure must keep the original error.
    let preview = Task::Cleanup {
        rules: Policy::default(),
        confirm: None,
    };
    for (task, code) in [
        (preview.clone(), "partial"),
        (preview.clone(), "apt_busy"),
        (preview.clone(), "unexpected"),
        (preview, "rejected"),
        (Task::HostSpace, "changed"),
    ] {
        let worker = async {
            let (mut client, _) = server.accept().await?;
            read_packet(&mut client).await?;
            let reply = json!({"error":"original refusal","cleanup_failure":code});
            write_packet(&mut client, &serde_json::to_vec(&reply)?).await
        };
        let (result, sent) = tokio::join!(node.broker.run(task), worker);
        sent?;
        let error = result.unwrap_err();
        assert!(!error.is::<Failure>());
        assert_eq!(error.to_string(), "original refusal");
    }
    Ok(())
}

#[tokio::test]
async fn empty_page_and_typed_cleanup_failures_do_not_hide_the_outcome() -> Result<()> {
    let (_dir, node, server) = fixture("auto").await?;
    tokio::try_join!(
        node.cleanup_at(SLOT),
        answer(
            &server,
            false,
            json!({"count":0,"bytes":0,"incomplete":true})
        ),
    )?;
    let report = node.cleanup_status(SLOT).await?;
    assert_eq!(report["schedule"]["last"]["state"], "incomplete");
    for (i, (failure, state)) in [
        (Failure::Changed, "failed"),
        (Failure::Denied, "failed"),
        (Failure::AptBusy, "failed"),
        (Failure::Partial, "partial"),
    ]
    .into_iter()
    .enumerate()
    {
        let next = SLOT + DAY * (1 + i as i64);
        let worker = async {
            answer(
                &server,
                false,
                json!({"count":1,"bytes":1,"confirmed":"receipt"}),
            )
            .await?;
            let (mut client, _) = server.accept().await?;
            assert!(matches!(
                serde_json::from_slice::<Task>(&read_packet(&mut client).await?)?,
                Task::AutoCleanup { .. }
            ));
            let reply =
                json!({"error":"identical text for all outcomes","cleanup_failure":failure});
            write_packet(&mut client, &serde_json::to_vec(&reply)?).await
        };
        tokio::try_join!(node.cleanup_at(next), worker)?;
        node.cleanup_at(next + 1).await?;
        let status = node.cleanup_status(next).await?;
        let last = &status["schedule"]["last"];
        assert_eq!(last["state"], state);
        assert!(field(last, "message").contains(&failure.to_string()));
        let details = &last["presentation"]["args"]["message"];
        assert_eq!(details["args"]["message"]["key"], failure.label().0);
        let caption = Text::from_server(details).unwrap();
        let ru = caption.render(crate::language::resolve("panel", "ru"));
        assert_eq!(ru.contains("Удаление не начато"), state == "failed");
        assert_eq!(ru.contains("Повтора не будет"), state == "partial");
        assert_eq!(
            field(last, "message").contains("Deletion did not start"),
            state == "failed"
        );
    }
    Ok(())
}

#[tokio::test]
async fn executor_offline_after_preview_is_a_confirmed_non_start() -> Result<()> {
    let (_dir, node, server) = fixture("auto").await?;
    let preview = async move {
        let (mut client, _) = server.accept().await?;
        let task: Task = serde_json::from_slice(&read_packet(&mut client).await?)?;
        assert!(matches!(task, Task::Cleanup { confirm: None, .. }));
        drop(server);
        write_packet(
            &mut client,
            &serde_json::to_vec(&json!({"data":{"count":1,"bytes":42,"confirmed":"receipt"}}))?,
        )
        .await
    };
    tokio::try_join!(node.cleanup_at(SLOT), preview)?;
    let status = node.cleanup_status(SLOT).await?;
    let last = &status["schedule"]["last"];
    assert_eq!(last["state"], "failed");
    assert!(field(last, "message").contains("Deletion did not start"));
    Ok(())
}

#[tokio::test]
async fn failure_interruption_and_missing_ack_are_visible_after_a_restart() -> Result<()> {
    let (dir, node, server) = fixture("auto").await?;
    let offline = Node::new(node.db.clone(), dir.path().to_owned(), None);
    offline.cleanup_at(SLOT).await?;
    assert_eq!(
        offline.cleanup_status(SLOT).await?["schedule"]["last"]["state"],
        "failed"
    );
    let next = SLOT + DAY;
    let interrupt = async {
        answer(
            &server,
            false,
            json!({"count":1,"bytes":10,"confirmed":"receipt"}),
        )
        .await?;
        let (mut client, _) = server.accept().await?;
        assert!(matches!(
            serde_json::from_slice::<Task>(&read_packet(&mut client).await?)?,
            Task::AutoCleanup { .. }
        ));
        Ok::<_, anyhow::Error>(())
    };
    tokio::try_join!(node.cleanup_at(next), interrupt)?;
    node.schedule_cleanup(|| next + 1, true).await?;
    assert_eq!(
        node.cleanup_status(next).await?["schedule"]["last"]["state"],
        "unknown"
    );
    let crash = next + DAY;
    node.reserve_cleanup(crash, false).await?.unwrap();
    assert_eq!(
        node.cleanup_status(crash).await?["schedule"]["last"]["state"],
        "running"
    );
    // Prevent any firing when testing the real timer against the host clock.
    node.db.save("cleanup", &Policy::default()).await?;
    let observer = async {
        loop {
            let last = node.db.load::<Value>("cleanup-result").await?.unwrap();
            if last["state"] != "running" {
                return Ok::<_, anyhow::Error>(last);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let last = tokio::select! {
        _=offline.maintenance_loop()=>bail!("scheduler stopped unexpectedly"),
        r=tokio::time::timeout(Duration::from_secs(5),observer)=>r??,
    };
    assert_eq!(last["state"], "unknown");
    assert_eq!(last["slot"], crash);
    assert_eq!(
        node.db.events(Some("cleanup".into()), 1).await?[0]["outcome"],
        "unknown"
    );
    assert_eq!(node.db.load::<i64>("last_cleanup").await?, Some(crash / 60));
    assert!(
        tokio::time::timeout(Duration::from_millis(30), server.accept())
            .await
            .is_err()
    );
    Ok(())
}
