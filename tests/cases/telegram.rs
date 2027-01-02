use super::*;
use axum::{
    Json, Router,
    body::Bytes,
    http::{StatusCode, Uri},
    routing::post,
};
use tokio::{sync::mpsc, time::timeout};

fn en() -> Language {
    crate::language::resolve("telegram", "en")
}

async fn menu_delivery(
    sender: &Notifications,
    node: &Node,
    fleet: &crate::fleet::Fleet,
    id: i64,
    ch: &Channel,
    message: &str,
) -> Result<()> {
    // This helper represents a current reply composed from the fixture's
    // snapshot. Legacy queue tests below load their original metadata.
    let mut wording = locales::Wording::for_tag("telegram", "en");
    wording.chart_at = Some(node.metrics.latest.borrow().ts);
    let Delivery::Menu(ack) = sender
        .deliver_telegram(node, fleet, id, ch, message, &wording)
        .await?
    else {
        bail!("Test menu not confirmed")
    };
    let metadata = ack.clone();
    let task = node
        .db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            let task = metadata.record(&tx)?.context("menu recipient changed")?;
            tx.commit()?;
            Ok(task)
        })
        .await?;
    ack.cleanup(sender, task).await;
    Ok(())
}

#[test]
fn projects_distinguish_recovery_unknown_and_confirmed_state() {
    let runtimes = [
        json!({"running":true}),
        json!({"running":false}),
        json!({"running":true,"unknown":true}),
        json!({}),
        json!({"running":true,"publication_pending":true}),
        json!({"running":false,"unknown":true,"recovery":"replace"}),
    ];
    let entries = runtimes
        .iter()
        .enumerate()
        .map(|(i, runtime)| json!({"id":format!("service-{i}"),"runtime":runtime}))
        .collect::<Vec<_>>();
    let msg = project_summary(crate::language::resolve("telegram", "ru"), "lab", &entries);
    assert!(msg.contains("Работают 1 из 6"));
    for (i, label) in [
        "Работает",
        "Остановлен",
        "Нет свежих данных",
        "Нет свежих данных",
        "Нужна сверка состояния",
        "Нужна сверка состояния",
    ]
    .iter()
    .enumerate()
    {
        assert!(msg.contains(&format!("service-{i}\n{label}")), "{msg}");
    }
}

#[tokio::test]
async fn server_picker_paginates_without_losing_scope_or_showing_local_data_on_disconnect()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    node.metrics
        .latest
        .send_replace(Arc::new(super::super::channels::sample(now())));
    let fleet = crate::fleet::Fleet::new(db.clone());
    let channel = Channel {
        charts: true,
        ..Default::default()
    };
    let mut choice = Choice::default();
    for i in 1..=12 {
        let id = format!("{i:032x}");
        db.save(&format!("device:{id}"),&json!({"id":id,"name":format!("edge-{i:02}"),"fingerprint":"test","control":true,"updates":false,"created":now()})).await?;
    }
    for payload in [
        "arivo:pick:",
        "arivo:pick:../../test",
        "arivo:range:/nodes:6",
        "arivo:range:/cpu:7",
        "arivo:range:/cpu:0",
        "arivo:nodes:-1",
        "arivo:nodes:999999",
        "other:/status",
        "arivo:deploy",
    ] {
        assert!(scope::parse(payload).is_none());
    }
    let text = choice.overview(&node, &fleet, en()).await?;
    assert!(
        text.contains("online: 1 of 13")
            && text.contains("16 vCPU")
            && text.contains("edge-05")
            && !text.contains("edge-06")
    );
    assert_eq!(
        choice.select(scope::parse("arivo:nodes:1").unwrap()),
        "/nodes"
    );
    let keys = choice
        .keyboard(&node, &fleet, "/nodes", &channel, en())
        .await?;
    assert!(
        keys.to_string().contains("arivo:nodes:2") && keys.to_string().contains("arivo:nodes:0")
    );
    for row in keys["inline_keyboard"].as_array().unwrap() {
        for button in row.as_array().unwrap() {
            let value = field(button, "callback_data");
            assert!(value.len() <= 64 && scope::parse(value).is_some());
        }
    }
    let pick = field(&keys["inline_keyboard"][0][0], "callback_data");
    assert_eq!(choice.select(scope::parse(pick).unwrap()), "/status");
    let unavailable = answer_for(&node, &fleet, "/cpu", &choice, en(), &DisplayClock::new(""))
        .await?
        .text;
    assert!(
        unavailable.contains("Offline")
            && unavailable.contains("edge-06")
            && !unavailable.contains("north-01")
    );
    db.delete(&format!("device:{}", choice.server)).await?;
    assert!(
        answer_for(
            &node,
            &fleet,
            "/projects",
            &choice,
            en(),
            &DisplayClock::new("")
        )
        .await?
        .text
        .contains("disconnected")
    );
    assert_eq!(
        choice.select(scope::parse("arivo:pick:local").unwrap()),
        "/status"
    );
    assert!(
        answer_for(&node, &fleet, "/cpu", &choice, en(), &DisplayClock::new(""))
            .await?
            .text
            .contains("north-01")
    );
    Ok(())
}

#[tokio::test]
async fn chart_menu_choice_survives_reload_and_does_not_change_daily_summary_range() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let mut choice = Choice::default();
    let mut ch = Channel {
        charts: true,
        chart_hours: Some(6),
        ..Default::default()
    };
    assert_eq!(choice.hours(&ch), 6);
    for cmd in scope::CHARTS {
        let keys = choice.keyboard(&node, &fleet, cmd, &ch, en()).await?;
        let buttons = keys["inline_keyboard"][0].as_array().unwrap();
        assert_eq!(buttons.len(), 4);
        for (button, hours) in buttons.iter().zip([1u16, 6, 24, 168]) {
            assert_eq!(
                choice.select(scope::parse(field(button, "callback_data")).unwrap()),
                *cmd
            );
            assert_eq!(choice.hours(&ch), hours);
            assert_eq!(ch.hours(), 6);
        }
    }
    choice.server = "agent-kept".into();
    db.save("tg-choice", &choice).await?;
    assert_eq!(db.load::<Choice>("tg-choice").await?, Some(choice.clone()));
    ch.charts = false;
    assert!(
        !choice
            .keyboard(&node, &fleet, "/cpu", &ch, en())
            .await?
            .to_string()
            .contains("arivo:range:")
    );
    Ok(())
}

#[test]
fn only_plain_supported_commands_can_be_removed() {
    let incoming = |text: &str| json!({"message":{"message_id":45,"text":text}});
    assert_eq!(command_message(&incoming("/status"), "/status"), Some(45));
    assert_eq!(
        command_message(&incoming("/cpu@demo_bot"), "/cpu"),
        Some(45)
    );
    for raw in [
        "/other",
        "/status with a note",
        "/status\nother message",
        "/status@bot hello",
        "text",
    ] {
        assert_eq!(command_message(&incoming(raw), "/status"), None);
    }
    for key in ["forward_origin", "reply_to_message"] {
        let mut forwarded = incoming("/status");
        forwarded["message"][key] = json!({});
        assert_eq!(command_message(&forwarded, "/status"), None);
    }
    assert_eq!(
        command_message(
            &json!({"callback_query":{"message":{"message_id":22}}}),
            "/status"
        ),
        None
    );
}

#[tokio::test]
async fn processed_command_is_deleted_only_after_success_and_never_while_disabled() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (send, mut calls) = mpsc::channel::<(String, Value)>(32);
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let router=Router::new()
        .route("/botfixture/getUpdates",post(|Json(input):Json<Value>|async move{
            let command=|id:i64,chat_type:&str,who:i64,text:&str|json!({"update_id":id,"message":{"message_id":100+id,"text":text,"chat":{"type":chat_type,"id":123},"from":{"id":who}}});
            let rows=if input["offset"]==0{
                json!([command(1,"private",456,"/status"),command(2,"group",123,"/status"),
                       command(3,"private",123,"hello"),command(4,"private",123,"/start")])
            }else if input["offset"]==5{
                json!([command(5,"private",123,"/disk")])
            } else {std::future::pending().await};
            Json(json!({"ok":true,"result":rows}))
        }))
        .fallback(post(move|uri:Uri,Json(payload):Json<Value>|{
            let tx=send.clone();
            let fail=fail.clone();
            async move{
                let op=uri.path().rsplit('/').next().unwrap();
                tx.send((op.into(),payload)).await.unwrap();
                if op=="deleteMessage" || fail.swap(false,std::sync::atomic::Ordering::SeqCst){
                    return (StatusCode::FORBIDDEN,Json(json!({"ok":false})));
                }
                (StatusCode::OK, Json(json!({"ok":true,"result":{"message_id":22}})))
            }
        }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let n = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    let mut cfg: Config = serde_json::from_value(
        json!({"rules":{},"channels":{"telegram":{"address":"123","enabled":true,"secret":"fixture"}}}),
    )?;
    db.save("channels", &cfg).await?;
    super::super::scenarios::select_language(&n, &node, "telegram", "de").await?;
    let tg = &cfg.channels["telegram"];
    assert_eq!(tg.public()["delete_commands"], true);
    assert_eq!(tg.public()["charts"], false);
    // Stop the long poll at the boundary. The metadata must survive a restart.
    let wait_until = |value: i64| {
        let db = db.clone();
        async move {
            while db.load::<i64>("tg-offset").await.unwrap() != Some(value) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    let poll = n.telegram(&node, tg, &fleet);
    tokio::select! {
        r=poll=>r?,
        result=timeout(Duration::from_secs(3),wait_until(6))=>result?
    }
    let entries = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["language"], "de");
    assert_eq!(entries[1]["language"], "de");
    let later = entries[0]["id"].as_i64().unwrap();
    db.run(move |c| {
        c.execute(
            "UPDATE deliveries SET due=?1 WHERE id=?2",
            [now() + 300, later],
        )?;
        Ok(())
    })
    .await?;
    n.drain(&node, &fleet, "telegram").await?;
    let first = calls.try_recv()?;
    assert_eq!(first.0, "sendMessage");
    assert!(field(&first.1, "text").contains("Wählen Sie"));
    assert_eq!(
        first.1["reply_markup"]["inline_keyboard"][0][0]["text"],
        "Übersicht"
    );
    assert!(calls.try_recv().is_err());
    super::super::scenarios::select_language(&n, &node, "telegram", "ru").await?;
    let earlier = entries[1]["id"].as_i64().unwrap();
    db.run(move |c| {
        c.execute("UPDATE deliveries SET due=0 WHERE id=?", [earlier])?;
        Ok(())
    })
    .await?;
    n.drain(&node, &fleet, "telegram").await?;
    assert_eq!(calls.try_recv()?, first);
    let (op, body) = timeout(Duration::from_secs(3), calls.recv())
        .await?
        .unwrap();
    assert_eq!(op, "deleteMessage");
    assert_eq!(body, json!({"chat_id":"123","message_id":104}));
    assert_eq!(
        n.call(&node, "deliveries", json!({})).await?[1]["state"],
        "sent"
    );
    cfg.channels.get_mut("telegram").unwrap().delete_commands = Some(false);
    db.save("channels", &cfg).await?;
    db.run(move |c| {
        c.execute("UPDATE deliveries SET due=0 WHERE id=?", [later])?;
        Ok(())
    })
    .await?;
    n.drain(&node, &fleet, "telegram").await?;
    let (op, body) = calls.try_recv()?;
    assert_eq!(op, "editMessageText");
    assert!(field(&body, "text").contains("Systemfestplatte"));
    let buttons = body["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(buttons[0]["text"], "‹ Hauptmenü");
    assert!(
        timeout(Duration::from_millis(100), calls.recv())
            .await
            .is_err()
    );
    server.abort();
    Ok(())
}

#[tokio::test]
async fn optional_chart_upload_updates_menu_and_daily_report_falls_back_to_text() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let sample = super::super::channels::sample(now());
    node.metrics.latest.send_replace(Arc::new(sample.clone()));
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, Bytes)>(24);
    let reject = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let invalid = reject.clone();
    let router = Router::new().fallback(post(move |uri: Uri, body: Bytes| {
        let tx = tx.clone();
        let reject = invalid.clone();
        async move {
            let op = uri.path().rsplit('/').next().unwrap();
            tx.send((op.into(), body)).await.unwrap();
            if op == "sendPhoto" && reject.load(std::sync::atomic::Ordering::SeqCst) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"description":"image rejected"})),
                );
            }
            (
                StatusCode::OK,
                Json(json!({"ok":true,"result":{"message_id":if op=="sendMessage"{34}else{51}}})),
            )
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let n = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    let mut ch = Channel {
        enabled: true,
        secret: "fixture".into(),
        address: "123".into(),
        ..Default::default()
    };
    let mut cfg = Config::default();
    cfg.channels.insert("telegram".into(), ch.clone());
    db.save("channels", &cfg).await?;
    db.save("tg-reply:1", &"/status").await?;
    db.run(|c|{
        for i in 1..=15 {
            c.execute("INSERT INTO samples(resolution,ts,series,cpu,ram,elapsed) VALUES (60,?,'host',25,1200,60)",[now()/60*60-i*60])?;
        }Ok(())
    }).await?;
    menu_delivery(&n, &node, &fleet, 1, &ch, "CPU 25%").await?;
    assert_eq!(rx.try_recv()?.0, "sendMessage");
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(34));
    ch.charts = true;
    cfg.channels.insert("telegram".into(), ch.clone());
    db.save("channels", &cfg).await?;
    menu_delivery(&n, &node, &fleet, 1, &ch, "CPU 25%").await?;
    let (op, data) = rx.try_recv()?;
    assert_eq!(op, "editMessageMedia");
    let form = String::from_utf8_lossy(&data);
    assert!(
        form.contains("attach://photo")
            && form.contains("image/png")
            && form.contains("arivo:/start")
    );
    assert!(data.windows(8).any(|s| s == b"\x89PNG\r\n\x1a\n"));
    assert!(form.contains("name=\"message_id\"\r\n\r\n34"));
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(34));
    menu_delivery(&n, &node, &fleet, 1, &ch, "CPU 26%").await?;
    let (op, data) = rx.try_recv()?;
    assert!(op == "editMessageMedia" || op == "editMessageCaption");
    if op == "editMessageCaption" {
        let caption: Value = serde_json::from_slice(&data)?;
        assert_eq!(caption["caption"], "CPU 26%");
        assert_eq!(caption["message_id"], 34);
    }
    let mut rules = Rules::default();
    rules
        .routes
        .insert("summary".into(), vec!["telegram".into()]);
    queue_periodic(
        &db,
        &rules,
        "local",
        "summary",
        "sample".into(),
        json!(1),
        ReportKind::Summary.at(sample.ts, server_summary(&sample, "demo")),
    )
    .await?;
    n.drain(&node, &fleet, "telegram").await?;
    let (op, data) = rx.try_recv()?;
    assert_eq!(op, "sendPhoto");
    assert!(!String::from_utf8_lossy(&data).contains("reply_markup"));
    assert!(String::from_utf8_lossy(&data).contains(&legend(en(), "/status", "")));
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(34));
    reject.store(true, std::sync::atomic::Ordering::SeqCst);
    queue_periodic(
        &db,
        &rules,
        "local",
        "summary",
        "sample".into(),
        json!(2),
        ReportKind::Summary.at(sample.ts, server_summary(&sample, "second")),
    )
    .await?;
    n.drain(&node, &fleet, "telegram").await?;
    assert_eq!(rx.try_recv()?.0, "sendPhoto");
    let (op, data) = rx.try_recv()?;
    assert_eq!(op, "sendMessage");
    assert_eq!(
        serde_json::from_slice::<Value>(&data)?["text"],
        format!(
            "{}\n\nOpen Overview → Monitoring to see trends and inspect individual measurements.",
            server_summary(&sample, "second").english()
        )
    );
    assert_eq!(
        n.call(&node, "deliveries", json!({})).await?[0]["state"],
        "sent"
    );
    reject.store(false, std::sync::atomic::Ordering::SeqCst);
    // Disks and maintenance share the routing topic but contain no graph.
    // Neither a late summary nor a summary without history has a legend.
    for (period, report) in [
        (
            3,
            ReportKind::Disks.task(&node, vec![Text::literal("Disk example")]),
        ),
        (
            4,
            ReportKind::Cleanup.task(&node, vec![Text::literal("Cleanup example")]),
        ),
        (
            5,
            ReportKind::Care.task(&node, vec![Text::literal("Care example")]),
        ),
        (
            6,
            ReportKind::Summary.at(
                now() - 3600,
                server_summary(&super::super::channels::sample(now() - 3600), "old"),
            ),
        ),
        (
            7,
            ReportKind::Summary.at(sample.ts, server_summary(&sample, "no-history")),
        ),
    ] {
        if period == 7 {
            db.run(|db| {
                db.execute("DELETE FROM samples", [])?;
                Ok(())
            })
            .await?;
        }
        queue_periodic(
            &db,
            &rules,
            "local",
            "summary",
            "sample".into(),
            json!(period),
            report,
        )
        .await?;
        let original = n.call(&node, "deliveries", json!({})).await?[0]["message"].clone();
        assert!(
            !original
                .as_str()
                .unwrap()
                .contains(&legend(en(), "/status", ""))
        );
        assert!(n.drain(&node, &fleet, "telegram").await?);
        let (op, body) = rx.try_recv()?;
        assert_eq!(op, "sendMessage");
        assert_eq!(serde_json::from_slice::<Value>(&body)?["text"], original);
        assert!(rx.try_recv().is_err());
    }
    // A reply in the same menu slot still belongs to the old measurement.
    // Do not reuse the previous chart or show a legend in a text fallback.
    let queued = now() - 3600;
    db.run(move |db| {
        db.execute(
            "INSERT INTO deliveries(id,ts,channel,node,message,state,due,tries)
             VALUES(90,?1,'telegram','local','Earlier reading','waiting',?1,0)",
            [queued],
        )?;
        Ok(())
    })
    .await?;
    db.save("tg-menu", &91).await?;
    db.save("tg-reply:90", &"/status").await?;
    for chart_at in [None, Some(now() - 90)] {
        let mut photo = json!([91, queued / 60, "/status", "local", 6, "en"]);
        let mut wording = locales::Wording::for_tag("telegram", "en");
        if chart_at.is_some() {
            photo.as_array_mut().unwrap().push(json!(""));
            wording.description = legend(en(), "/status", "");
        }
        db.save("tg-photo", &photo).await?;
        wording.chart_at = chart_at;
        let _ = n
            .deliver_telegram(&node, &fleet, 90, &ch, "Earlier reading", &wording)
            .await?;
        let (op, body) = rx.try_recv()?;
        assert_eq!(op, "sendMessage");
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?["text"],
            "Earlier reading"
        );
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn legacy_summary_queue_keeps_text_and_cached_images_after_restart() -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("legacy.db");
    let earlier = now() - 3600;
    let original = crate::chart::cover(&super::super::channels::sample(earlier), earlier, None)?;
    let encoded = STANDARD.encode(&original);
    // The rc.2 receipt did not record the measurement instant. Both a
    // resource summary and a cleanup preview could have a summary marker.
    let saved = {
        let db = Store::open(&file)?;
        db.run(move |db| {
            let mut rows = Vec::new();
            for channel in ["telegram", "discord"] {
                for (text, cached) in [
                    ("Summary\nCPU  4%", false),
                    ("Cleanup preview", false),
                    ("Original retry", true),
                ] {
                    enqueue(db, channel, "local", text, false)?;
                    let id = db.last_insert_rowid();
                    db.execute(
                        "UPDATE deliveries SET ts=?1,due=?1 WHERE id=?2",
                        [earlier, id],
                    )?;
                    db.execute(
                        "INSERT INTO delivery_text(delivery_id,language) VALUES(?1,'en')",
                        [id],
                    )?;
                    crate::store::put(
                        db,
                        &format!("delivery-words:{id}"),
                        &json!({"tag":"en","note":"Legacy note","description":""}),
                    )?;
                    report_metadata(db, id, channel, "local", false)?;
                    if cached {
                        crate::store::put(db, &format!("delivery-image:{id}"), &encoded)?;
                    }
                    rows.push((id, channel, text, cached));
                }
            }
            Ok(rows)
        })
        .await?
    };
    let db = Store::open(&file)?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    node.metrics
        .latest
        .send_replace(Arc::new(super::super::channels::sample(now())));
    db.run(|db| {
        let minute = now() / 60 * 60;
        for i in 1..=15 {
            db.execute(
                "INSERT INTO samples(resolution,ts,series,cpu,ram,elapsed)
                        VALUES(60,?1,'host',92,1200,60)",
                [minute - i * 60],
            )?;
        }
        Ok(())
    })
    .await?;
    // A current chart really is available. The old delivery must never use it.
    assert!(
        media::picture(&node, &fleet, "local", "/status", 6, "")
            .await
            .is_some()
    );
    for (id, channel, text, cached) in saved {
        let words = db
            .run(move |db| locales::Wording::load(db, id, channel, "en"))
            .await?;
        assert_eq!(words.note, "Legacy note");
        assert!(words.chart_at.is_none());
        let picture = if channel == "discord" {
            media::report_picture(&node, &fleet, id, 6, &words).await?
        } else {
            let selected = db
                .load::<String>(&format!("tg-summary:{id}"))
                .await?
                .unwrap();
            media::delivery_picture(&node, &fleet, id, &selected, "/status", 6, (en(), &words))
                .await?
        };
        assert_eq!(picture.as_deref(), cached.then_some(original.as_slice()));
        let stored = db
            .run(move |db| {
                Ok(
                    db.query_row("SELECT message FROM deliveries WHERE id=?1", [id], |row| {
                        row.get::<_, String>(0)
                    })?,
                )
            })
            .await?;
        assert_eq!(stored, text);
    }
    let cover = locales::Wording::for_tag("telegram", "en");
    assert!(
        media::delivery_picture(&node, &fleet, 99, "local", "/start", 6, (en(), &cover))
            .await?
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn telegram_metric_charts_require_the_original_reading_to_be_current() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db);
    let recent = now() - 10;
    for (timestamp, expected) in [(0, None), (now() - 300, None), (recent, Some(recent))] {
        node.metrics
            .latest
            .send_replace(Arc::new(super::super::channels::sample(timestamp)));
        for page in ["/status", "/cpu", "/disk", "/ram"] {
            let answer = answer_for(
                &node,
                &fleet,
                page,
                &Choice::default(),
                en(),
                &DisplayClock::new("UTC"),
            )
            .await?;
            assert_eq!(answer.chart_at, expected, "{page}");
            assert!(!answer.text.contains(&legend(en(), page, "UTC")));
        }
        let welcome = answer_for(
            &node,
            &fleet,
            "/start",
            &Choice::default(),
            en(),
            &DisplayClock::new("UTC"),
        )
        .await?;
        assert!(welcome.chart_at.is_some());
    }
    Ok(())
}

#[tokio::test]
async fn telegram_menu_ack_survives_metadata_failure_and_slow_cleanup() -> Result<()> {
    for (photo, replaced, keep_command) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let node = Node::new(db.clone(), dir.path().into(), None);
        let fleet = crate::fleet::Fleet::new(db.clone());
        node.metrics
            .latest
            .send_replace(Arc::new(super::super::channels::sample(now())));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let bot = Notifications {
            test_origin: Some(format!("http://{}", listener.local_addr()?)),
            ..Default::default()
        };
        let (tx, mut rx) = mpsc::channel::<String>(10);
        let router = Router::new().fallback(post(move |uri: Uri, body: Bytes| {
            let tx = tx.clone();
            async move {
                let op = uri.path().rsplit('/').next().unwrap();
                if op == "deleteMessage" {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(parsed["message_id"], 44);
                }
                tx.send(op.to_owned()).await.unwrap();
                if op.starts_with("delete") {
                    std::future::pending::<()>().await;
                }
                Json(json!({"ok":true,"result":{"message_id":88}}))
            }
        }));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        db.save("channels",&json!({"rules":{},"channels":{"telegram":{"enabled":true,"charts":photo,"secret":"123:test-only-bot-fixture","address":"123"}}})).await?;
        db.run(move |db| {
            enqueue(db, "telegram", "local", "Menu", true)?;
            crate::store::put(db, "tg-reply:1", &"/start")?;
            crate::store::put(db, "tg-fresh:1", &true)?;
            crate::store::put(db, "tg-menu", &44)?;
            if keep_command {
                crate::store::put(db, "tg-clean:1", &77)?;
            }
            let target = if photo { "tg-photo" } else { "tg-menu" };
            db.execute_batch(&format!(
                "CREATE TRIGGER blocked BEFORE INSERT ON kv WHEN NEW.k='{target}'
                BEGIN SELECT raise(ABORT,'temporary metadata failure'); END;"
            ))?;
            Ok(())
        })
        .await?;
        let drain = bot.drain(&node, &fleet, "telegram");
        tokio::pin!(drain);
        tokio::select! {
            ready=&mut drain => bail!("Delivery finished before writing metadata: {ready:?}"),
            op=timeout(Duration::from_secs(5), rx.recv()) => assert_eq!(op?.unwrap(), if photo {"sendPhoto"} else {"sendMessage"}),
        }
        // Force two rounds of local backoff, checking the externally
        // observable invariant throughout rather than altering the timeout.
        tokio::select! {
            ready=&mut drain => bail!("The sender released an acknowledged delivery: {ready:?}"),
            op=rx.recv() => bail!("Second send or premature cleanup: {op:?}"),
            _=tokio::time::sleep(Duration::from_millis(380)) => {}
        }
        assert_eq!(db.load::<i64>("tg-menu").await?, Some(44));
        if keep_command {
            bot.call(
                &node,
                "channel-set",
                json!({"channel":"telegram","config":{
                    "enabled":true,"address":"123","delete_commands":false
                }}),
            )
            .await?;
        }
        if replaced {
            bot.call(
                &node,
                "channel-set",
                json!({"channel":"telegram","config":{"enabled":false}}),
            )
            .await?;
        }
        db.run(|db| Ok(db.execute_batch("DROP TRIGGER blocked")?))
            .await?;
        assert!(timeout(Duration::from_secs(2), &mut drain).await??);
        let all = bot.call(&node, "deliveries", json!({})).await?;
        if replaced {
            assert_eq!(all[0]["state"], "cancelled");
            assert!(db.load::<i64>("tg-menu").await?.is_none());
            assert!(rx.try_recv().is_err());
        } else {
            assert_eq!(all[0]["state"], "sent");
            assert_eq!(all[0]["tries"], 1);
            assert_eq!(db.load::<i64>("tg-menu").await?, Some(88));
            assert_eq!(
                db.load::<Value>("tg-photo").await?.map(|p| p[0].clone()),
                photo.then_some(json!(88))
            );
            assert_eq!(
                timeout(Duration::from_secs(2), rx.recv()).await?.unwrap(),
                "deleteMessage"
            );
        }
        assert!(!bot.drain(&node, &fleet, "telegram").await?);
        server.abort();
    }
    Ok(())
}

#[tokio::test]
async fn telegram_alert_requires_ack_and_scheduled_delivery_does_not_replace_menu() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let bot = Notifications {
        test_origin: Some(format!("http://{}", listener.local_addr()?)),
        ..Default::default()
    };
    let router = Router::new().route(
        "/botfixture/sendMessage",
        post(|Json(body): Json<Value>| async move {
            assert!(body.get("reply_markup").is_none());
            let result = if body["text"] == "scheduled" {
                json!({"message_id":0})
            } else {
                Value::Null
            };
            Json(json!({"ok":true,"result":result}))
        }),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
        "telegram":{"enabled":true,"secret":"fixture","address":"123"}
    }}))?;
    db.save("channels", &cfg).await?;
    db.save("tg-menu", &77i64).await?;
    for (message, state) in [("missing", "waiting"), ("scheduled", "sent")] {
        queue(&db, "telegram", "local", message.into()).await?;
        bot.drain(&node, &fleet, "telegram").await?;
        let all = bot.call(&node, "deliveries", json!({})).await?;
        assert_eq!(all[0]["state"], state);
        assert_eq!(db.load::<i64>("tg-menu").await?, Some(77));
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn start_after_cleared_chat_sends_a_new_menu_before_removing_the_old_one() -> Result<()> {
    // A previous message can still be editable by the bot even after the
    // owner has cleared their copy of the conversation.
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, Value)>(32);
    let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new().fallback(post(move |uri: Uri, Json(body): Json<Value>| {
        let tx = tx.clone();
        let counter = sent.clone();
        async move {
            let op = uri.path().rsplit('/').next().unwrap();
            tx.send((op.into(), body)).await.unwrap();
            if op == "sendMessage" {
                let i = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // A request without a valid new message ID is not a successful recovery.
                let id = [0, 201, 202, 203][i];
                return Json(json!({"ok":true,"result":{"message_id":id,"chat":{"id":123}}}));
            }
            Json(json!({"ok":true,"result":true}))
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let bot = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    let mut cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
        "telegram":{"enabled":true,"secret":"fixture","address":"123"}
    }}))?;
    db.save("channels", &cfg).await?;
    db.save("tg-menu", &18i64).await?;
    // Process one update at a time even with no polling worker in the next process.
    for i in 1..=3 {
        if i == 2 {
            cfg.channels.get_mut("telegram").unwrap().delete_commands = Some(false);
        }
        if i == 3 {
            cfg.channels.get_mut("telegram").unwrap().delete_commands = Some(true);
        }
        db.save("channels", &cfg).await?;
        let cursor = i + 1;
        let gate = async {
            while db.load::<i64>("tg-offset").await.unwrap() != Some(cursor) {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        let single=Router::new().route("/botfixture/getUpdates",post(move ||async move{
            let text=if i==2{"/start@fixture"}else{"/start"};
            Json(json!({"ok":true,"result":[{"update_id":i,"message":{
                "text":text,"message_id":100+i,"from":{"id":123},"chat":{"type":"private","id":123}
            }}]}))
        }));
        let poll_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let poll = Notifications {
            test_origin: Some(format!("http://{}", poll_listener.local_addr()?)),
            ..Default::default()
        };
        let task = tokio::spawn(async move {
            let _ = axum::serve(poll_listener, single).await;
        });
        tokio::select! {
            r=poll.telegram(&node,&cfg.channels["telegram"],&fleet)=>r?,
            r=timeout(Duration::from_secs(3),gate)=>r?
        }
        task.abort();
        if i == 1 {
            bot.drain(&node, &fleet, "telegram").await?;
            assert_eq!(rx.try_recv()?.0, "sendMessage");
            assert!(rx.try_recv().is_err());
            assert_eq!(db.load::<i64>("tg-menu").await?, Some(18));
            db.run(|c| {
                c.execute("UPDATE deliveries SET due=0 WHERE state='waiting'", [])?;
                Ok(())
            })
            .await?;
        }
        bot.drain(&node, &fleet, "telegram").await?;
        let (method, menu) = rx.try_recv()?;
        assert_eq!(method, "sendMessage");
        assert!(menu.get("message_id").is_none());
        assert_eq!(
            menu["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
            "arivo:/status"
        );
        assert_eq!(db.load::<i64>("tg-menu").await?, Some(200 + i));
        let (cleanup, body) = timeout(Duration::from_secs(3), rx.recv()).await?.unwrap();
        assert_eq!(body["chat_id"], "123");
        if i == 2 {
            assert_eq!(cleanup, "deleteMessage");
            assert_eq!(body["message_id"], 201);
        } else {
            assert_eq!(cleanup, "deleteMessages");
            assert_eq!(
                body["message_ids"],
                json!([if i == 1 { 18 } else { 202 }, 100 + i])
            );
        }
        assert!(rx.try_recv().is_err());
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn telegram_metrics_use_separate_pages_and_utf16_safe_headings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let mut snap = super::super::channels::sample(now());
    snap.services.insert(
        "docker:frontend".into(),
        crate::metrics::Usage {
            ram: Some(485_000_000),
            ..Default::default()
        },
    );
    snap.services.insert(
        "systemd:arivo.service".into(),
        crate::metrics::Usage {
            ram: Some(6_050_000),
            ..Default::default()
        },
    );
    node.metrics.latest.send_replace(Arc::new(snap));
    db.run(|c| {
        c.execute(
            "INSERT INTO daily VALUES(?1,'eth0',54127033210,8726971234)",
            [now() / 86400 * 86400],
        )?;
        Ok(())
    })
    .await?;
    let trace = crate::trace::Trace::from_peer(Some("192.0.2.14".parse()?), "Firefox/140");
    trace
        .scope(async {
            crate::trace::Trace::user("owner");
            crate::trace::Trace::reason("Не удалось найти домен в DNS. Проверьте записи A и AAAA");
            db.audit("error", "Проверка HTTPS · shop.example.test")
                .await
        })
        .await?;
    db.audit("deploy", "shop:prod · Развёрнута версия 2.4.0")
        .await?;
    let project = crate::deploy::Deployment {
        config: serde_json::from_value(
            json!({"project":"shop","instance":"prod","method":"docker","source":"sample:local","version":"2.4.0"}),
        )?,
        runtime: crate::deploy::Runtime {
            running: true,
            ..Default::default()
        },
    };
    db.save("instance:shop:prod", &project).await?;
    let mut previews = serde_json::Map::new();
    for page in [
        "/start",
        "/status",
        "/cpu",
        "/ram",
        "/disk",
        "/traffic",
        "/alerts",
        "/top",
        "/help",
        "/projects",
        "/nodes",
        "/deploys",
        "/security",
    ] {
        let reply = telegram_answer(&node, &fleet, page).await?;
        let mut payload = telegram_payload("123", &reply);
        let utf16 = reply.encode_utf16().collect::<Vec<_>>();
        let mut last = 0;
        for entity in payload["entities"].as_array().unwrap() {
            let offset = entity["offset"].as_u64().unwrap() as usize;
            let len = entity["length"].as_u64().unwrap() as usize;
            assert!(offset >= last && len > 0);
            let section = String::from_utf16(&utf16[offset..offset + len])?;
            assert!(!section.contains('\n'));
            last = offset + len;
        }
        assert!(reply.contains("\n\n") && reply.chars().count() <= 1500);
        match page {
            "/ram" => assert!(
                reply.contains("RAM · 25.3%\nUsed  ") && reply.contains("\n\nSwap · 0%")
            ),
            "/traffic" => assert!(reply.contains("16 Mbit/s") && reply.contains("Last 30 days")),
            "/alerts" => assert!(
                reply.contains("Original message\nПроверка HTTPS · shop.example.test\nOriginal message · Не удалось")
                    && reply.contains("\nIP  192.0.2.14")
            ),
            "/status" => {
                assert!(reply.contains("Processor · 15.7%") && reply.contains("Memory · 25.3%"))
            }
            _ => {}
        }
        payload.as_object_mut().unwrap().remove("chat_id");
        payload["reply_markup"] = keyboard(en(), page);
        previews.insert(page[1..].into(), payload);
    }
    let sample = field(&previews["status"], "text");
    let email = mail_body(sample, "en");
    let discord = discord_body(sample).unwrap();
    if let Some(dir) = std::env::var_os("ARIVO_TEST_IMAGES") {
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join("sample-email.html"), email)?;
        std::fs::write(dir.join("sample-discord.txt"), discord)?;
        std::fs::write(
            dir.join("sample-menu.json"),
            serde_json::to_vec_pretty(&previews)?,
        )?;
    }
    Ok(())
}

#[tokio::test]
async fn photo_menu_start_ignores_stale_media_and_switching_metrics_changes_the_image() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    node.metrics
        .latest
        .send_replace(Arc::new(super::super::channels::sample(now())));
    db.run(|c| {
        for minute in 1..=15i64 {
            c.execute(
                "INSERT INTO samples(resolution,ts,series,cpu,ram,disk,rx,tx,elapsed)
                VALUES (60,?1,'host',?2,9000000,40000000000,?3,800000,60)",
                rusqlite::params![now() / 60 * 60 - minute * 60, minute * 4, minute * 16000],
            )?;
        }
        Ok(())
    })
    .await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, Bytes)>(15);
    let router = Router::new().fallback(post(move |uri: Uri, body: Bytes| {
        let tx = tx.clone();
        async move {
            let op = uri.path().rsplit('/').next().unwrap();
            tx.send((op.into(), body)).await.unwrap();
            if op == "deleteMessages" {
                return (StatusCode::BAD_REQUEST, Json(json!({"ok":false})));
            }
            (
                StatusCode::OK,
                Json(json!({"ok":true,"result":{"message_id":88}})),
            )
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ch = Channel {
        enabled: true,
        charts: true,
        address: "123".into(),
        secret: "fixture".into(),
        ..Default::default()
    };
    let cfg = Config {
        channels: [("telegram".to_string(), ch.clone())].into(),
        ..Default::default()
    };
    db.save("channels", &cfg).await?;
    db.save("tg-menu", &55i64).await?;
    db.save("tg-photo", &(55, now() / 60, "/start")).await?;
    db.save("tg-reply:7", &"/start").await?;
    db.save("tg-clean:7", &61i64).await?;
    db.save("tg-fresh:7", &true).await?;
    let bot = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    menu_delivery(&bot, &node, &fleet, 7, &ch, "Arivo").await?;
    let (op, body) = rx.try_recv()?;
    assert_eq!(op, "sendPhoto");
    assert!(body.windows(8).any(|s| s == b"\x89PNG\r\n\x1a\n"));
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(88));
    let (cleanup, payload) = timeout(Duration::from_secs(2), rx.recv()).await?.unwrap();
    assert_eq!(cleanup, "deleteMessages");
    assert_eq!(
        serde_json::from_slice::<Value>(&payload)?["message_ids"],
        json!([55, 61])
    );
    let (individual, payload) = timeout(Duration::from_secs(2), rx.recv()).await?.unwrap();
    assert_eq!(individual, "deleteMessage");
    assert_eq!(serde_json::from_slice::<Value>(&payload)?["message_id"], 61);
    let mut images = std::collections::BTreeSet::new();
    for page in ["/status", "/cpu", "/ram", "/disk", "/traffic", "/start"] {
        db.save("tg-reply:8", &page).await?;
        let text = telegram_answer(&node, &fleet, page).await?;
        menu_delivery(&bot, &node, &fleet, 8, &ch, &text).await?;
        let (op, body) = rx.try_recv()?;
        assert_eq!(op, "editMessageMedia");
        let caption = String::from_utf8_lossy(&body);
        assert!(
            caption.contains("attach://photo") && caption.contains("name=\"message_id\"\r\n\r\n88")
        );
        let start = body
            .windows(8)
            .position(|w| w == b"\x89PNG\r\n\x1a\n")
            .unwrap();
        let end = body.windows(4).rposition(|w| w == b"IEND").unwrap();
        assert!(images.insert(crate::util::digest(&body[start..end])));
        assert_eq!(db.load::<i64>("tg-menu").await?, Some(88));
    }
    assert!(rx.try_recv().is_err());
    server.abort();
    Ok(())
}

impl Notifications {
    // All helpers in this module are test-only. Exercise the same Telegram page
    // and chart path with a real mTLS peer furnished by the fleet suite.
    pub(crate) async fn check_connected_bot(
        node: &Node,
        fleet: &crate::fleet::Fleet,
        server: &str,
        name: &str,
    ) -> Result<()> {
        let mut choice = Choice::default();
        let ch = Channel {
            enabled: true,
            charts: true,
            ..Default::default()
        };
        let all = choice.overview(node, fleet, en()).await?;
        assert!(all.contains("online: 2 of 3"), "{all}");
        assert!(all.contains("40% · 4 vCPU"), "{all}");
        let keys = choice.keyboard(node, fleet, "/nodes", &ch, en()).await?;
        let key = format!("arivo:pick:{server}");
        assert!(keys.to_string().contains(&key));
        let action = choice.select(scope::parse(&key).unwrap());
        assert_eq!(action, "/status");
        for (page, contains) in [
            ("/start", format!("Arivo · {name}")),
            ("/status", "Processor · 50%".to_owned()),
            ("/cpu", "Usage  50%".into()),
            ("/ram", "Used  1 GiB".into()),
            ("/disk", "Used  3 GiB".into()),
            ("/traffic", "1 GiB".into()),
            ("/top", "edge:prod".into()),
            ("/projects", "edge:prod".into()),
            ("/alerts", "only-edge-alert".into()),
            ("/deploys", "only-edge-deploy".into()),
            ("/security", "only-edge-security".into()),
        ] {
            let reply = answer_for(node, fleet, page, &choice, en(), &DisplayClock::new(""))
                .await?
                .text;
            assert!(reply.contains(&contains), "missing {page}");
            assert!(!reply.contains("hub-only") && !reply.contains("edge-env-private"));
        }
        let mut hashes = std::collections::BTreeSet::new();
        for hours in [1, 6, 24, 168] {
            let pic = media::picture(node, fleet, &choice.server, "/cpu", hours, "")
                .await
                .context("remote PNG")?;
            assert!(pic.starts_with(b"\x89PNG"));
            assert!(hashes.insert(crate::util::digest(&pic)));
        }
        assert!(
            media::picture(node, fleet, "local", "/cpu", 6, "")
                .await
                .is_none()
        );
        Ok(())
    }
}

#[tokio::test]
async fn local_projects_reflect_live_failure_and_missing_inventory() -> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let node = Node::new(db.clone(), std::path::PathBuf::new(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    db.save("instance:shop:prod",&json!({"config":{"project":"shop","instance":"prod","method":"systemd","repo":"https://example.test/shop","start":"exec app"},
        "runtime":{"targets":["systemd:shop.service"],"release":"a".repeat(32),"running":true,"changed":1,"revision":""}})).await?;
    let missing = telegram_answer(&node, &fleet, "/projects").await?;
    assert!(missing.contains("No recent data") && !missing.contains("🟢"));
    node.services.sources.write().await.mark_complete();
    node.services
        .all
        .write()
        .await
        .push(crate::services::Service {
            id: "systemd:shop.service".into(),
            kind: "systemd".into(),
            name: "shop.service".into(),
            description: String::new(),
            state: "failed".into(),
            autostart: String::new(),
            stack: String::new(),
            running: false,
            managed_by: Some("shop:prod".into()),
            policy: Default::default(),
            group: Default::default(),
            docker: None,
        });
    let screen = node.call("projects", json!({})).await?;
    let failed = telegram_answer(&node, &fleet, "/projects").await?;
    assert_eq!(screen[0]["runtime"]["running"], false);
    assert!(failed.contains("Stopped") && !failed.contains("🟢"));
    Ok(())
}

#[tokio::test]
async fn every_telegram_page_renders_from_the_destination_and_keeps_actions_invariant() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let mut sample = super::super::channels::sample(now());
    sample.host.name = "🔐 Köln ÄÖÜäöüß · Измерение {host}".into();
    let name = sample.host.name.clone();
    node.metrics.latest.send_replace(Arc::new(sample));
    let choice = Choice::default();
    let ch = Channel {
        charts: true,
        ..Default::default()
    };
    db.record_text("error", None, Msg("server.delivery.full"))
        .await?;
    let mut original = BTreeMap::<&str, Vec<String>>::new();
    for (tag, words) in [
        (
            "en",
            [
                "Choose a section",
                "Processor",
                "All servers",
                "Usage",
                "Used",
                "System disk",
                "Top services",
                "30 days",
                "Instances",
                "Deployments",
                "Security",
                "Alerts",
                "Commands",
            ],
        ),
        (
            "ru",
            [
                "Выберите раздел",
                "Процессор",
                "Все серверы",
                "Загрузка",
                "Занято",
                "Системный диск",
                "Топ сервисов",
                "30 дней",
                "Инстансы",
                "Развёртывания",
                "Безопасность",
                "Оповещения",
                "Команды",
            ],
        ),
        (
            "de",
            [
                "Wählen Sie",
                "Prozessor",
                "Alle Server",
                "Auslastung",
                "Belegt",
                "Systemfestplatte",
                "RAM-Verbrauch",
                "30 Tage",
                "Instanzen",
                "Bereitstellungen",
                "Sicherheit",
                "Warnungen",
                "Befehle",
            ],
        ),
    ] {
        let language = crate::language::resolve("telegram", tag);
        for ((cmd, _), word) in PAGES.iter().zip(words) {
            let answer = answer_for(
                &node,
                &fleet,
                cmd,
                &choice,
                language,
                &DisplayClock::new(""),
            )
            .await?;
            assert!(answer.text.contains(word), "{tag} {cmd} {}", answer.text);
            assert!(!answer.text.contains("L-"), "{tag} {cmd} {}", answer.text);
            assert_eq!(
                answer.chart_at.is_some(),
                *cmd == "/start" || scope::CHARTS.contains(cmd)
            );
            if *cmd == "/help" {
                for (page, _) in PAGES {
                    assert!(answer.text.contains(page), "{page}");
                }
            } else {
                assert!(answer.text.contains(&name), "{tag} {cmd} {}", answer.text);
            }
            if *cmd == "/alerts" {
                assert!(
                    answer
                        .text
                        .contains(&language.format("server.delivery.full", &json!({})))
                );
            }
            let keys = choice.keyboard(&node, &fleet, cmd, &ch, language).await?;
            assert!(valid_keyboard(&keys));
            let callbacks = keys["inline_keyboard"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|row| row.as_array().unwrap())
                .map(|button| {
                    let data = field(button, "callback_data");
                    assert!(scope::parse(data).is_some() && data.len() <= 64);
                    assert!(!field(button, "text").contains("L-"));
                    data.to_owned()
                })
                .collect::<Vec<_>>();
            assert_eq!(
                original.entry(cmd).or_insert_with(|| callbacks.clone()),
                &callbacks
            );
        }
    }
    Ok(())
}

// The fourth-language fixture runs this same production queue and HTTP
// transport with a Telegram-only locale. Ordinary runs use built-in German.
#[tokio::test]
async fn destination_locale_fixture_survives_retry_and_restart() -> Result<()> {
    use crate::{
        auth::{Auth, member_language_key},
        language,
    };
    let tag = std::env::var("ARIVO_TEST_TELEGRAM_LOCALE").unwrap_or_else(|_| "de".to_owned());
    let locale = language::resolve("telegram", &tag);
    assert_eq!(locale.tag(), tag);
    let sample = super::super::channels::sample(now());
    let rendered = server_summary(&sample, "Łódź {node} · Ü 🔐").render(locale);
    assert!(rendered.contains("Łódź {node} · Ü 🔐"));
    if tag == "pl" {
        assert!(language::choice("panel", "pl").is_none());
        for id in ["mail", "discord", "webhook"] {
            assert!(language::choice(id, "pl").is_none());
        }
        assert!(rendered.contains("Pamięć · 25,3%"), "{rendered}");
        assert_eq!(
            legend(locale, "/status", ""),
            "1 · Procesor   2 · Pamięć   3 · Dysk\nCzas moskiewski (MSK, UTC+3)"
        );
        for (count, expected) in [
            (0., "Dostępnych jest 0 aktualizacji"),
            (1., "Dostępna jest 1 aktualizacja"),
            (2., "Dostępne są 2 aktualizacje"),
            (5., "Dostępnych jest 5 aktualizacji"),
            (11., "Dostępnych jest 11 aktualizacji"),
            (12., "Dostępnych jest 12 aktualizacji"),
            (21., "Dostępnych jest 21 aktualizacji"),
            (22., "Dostępne są 22 aktualizacje"),
            (25., "Dostępnych jest 25 aktualizacji"),
            (1.5, "Liczba dostępnych aktualizacji: 1,5"),
        ] {
            assert_eq!(
                locale.format("updates.available.count", &json!({"count":count})),
                expected
            );
        }
        let menu = keyboard(locale, "/status");
        let row = menu["inline_keyboard"].as_array().unwrap().last().unwrap();
        assert_eq!(row[0]["text"], "‹ Menu główne");
        assert_eq!(row[1]["text"], "↻ Odśwież");
        assert_eq!(row[1]["callback_data"], "arivo:/status");
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("locale.db");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<Value>(4);
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let router = Router::new().route(
        "/botfixture/sendMessage",
        post(move |Json(body): Json<Value>| {
            let tx = tx.clone();
            let fail = fail.clone();
            async move {
                tx.send(body).await.unwrap();
                if fail.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({"ok":false,"parameters":{"retry_after":33}})),
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({"ok":true,"result":{"message_id":88}})),
                    )
                }
            }
        }),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let viewers = [(uuid::Uuid::new_v4(), "de"), (uuid::Uuid::new_v4(), "ru")];
    let mut previous = None;
    let mut identity = None;
    for round in 0..2 {
        let db = Store::open(&path)?;
        let auth = Auth::new(db.clone());
        let node = Node::new(db.clone(), dir.path().into(), None);
        let fleet = crate::fleet::Fleet::new(db.clone());
        let n = Notifications {
            test_origin: Some(base.clone()),
            ..Default::default()
        };
        if round == 0 {
            db.save("channels",&json!({"channels":{"telegram":{"address":"123","enabled":true,"secret":"fixture"},"mail":{"enabled":true}},
                "rules":{"local":{"routes":{"urgent":["telegram","mail"]}}}})).await?;
            for (id, language) in viewers {
                db.save(&member_language_key(id), &language).await?;
            }
            super::super::scenarios::select_language(&n, &node, "telegram", &tag).await?;
        } else {
            super::super::scenarios::select_language(&n, &node, "telegram", "en").await?;
            db.run(|db| {
                db.execute(
                    "UPDATE deliveries SET due=0 WHERE channel='telegram' AND state='waiting'",
                    [],
                )?;
                db.execute("DELETE FROM kv WHERE k='tg-limited'", [])?;
                Ok(())
            })
            .await?;
        }
        for (id, expected) in viewers {
            let profile = auth.display_language(Some(id)).await;
            assert_eq!(profile, expected);
            language::resolve("panel", profile)
                .scope(async {
                    let report = Text {
                        key: "updates.available.count",
                        args: json!({"count":22}),
                    };
                    n.scheduled(
                        &db,
                        "local",
                        "urgent",
                        "language-fixture".into(),
                        json!(1),
                        report,
                    )
                    .await?;
                    assert_eq!(language::current().tag(), expected);
                    Ok::<_, anyhow::Error>(())
                })
                .await?;
            assert_eq!(auth.display_language(Some(id)).await, expected);
        }
        let rows = n.call(&node, "deliveries", json!({})).await?;
        assert_eq!(rows.as_array().unwrap().len(), 2);
        assert_eq!(rows[0]["channel"], "mail");
        assert_eq!(rows[0]["language"], "en");
        assert_eq!(rows[0]["message"], "22 updates available");
        assert_eq!(rows[1]["language"], tag);
        let current = json!([rows[1]["id"], rows[1]["ts"], rows[1]["message"]]);
        assert_eq!(&current, identity.get_or_insert_with(|| current.clone()));
        assert_eq!(n.drain(&node, &fleet, "telegram").await?, round == 1);
        let payload = rx.try_recv()?;
        assert_eq!(payload["chat_id"], "123");
        assert_eq!(
            payload["text"],
            locale.format("updates.available.count", &json!({"count":22}))
        );
        assert_eq!(&payload, previous.get_or_insert_with(|| payload.clone()));
    }
    assert!(rx.try_recv().is_err());
    server.abort();
    Ok(())
}

#[test]
fn saved_keyboard_actions_and_attachment_labels_stay_within_provider_limits() {
    let mut keys = keyboard(en(), "/help");
    assert!(valid_keyboard(&keys));
    keys["inline_keyboard"][0][0]["url"] = json!("https://example.invalid/");
    assert!(!valid_keyboard(&keys));
    keys["inline_keyboard"][0][0] = json!({"text":"Retry","callback_data":"arivo:not-a-page"});
    assert!(!valid_keyboard(&keys));
    for tag in crate::language::available("telegram") {
        let words = locales::Wording::for_tag("telegram", tag);
        assert!(
            words.note.contains("arivo.txt") && words.note.encode_utf16().count() <= 1024,
            "{tag}"
        );
        let locale = crate::language::resolve("telegram", tag);
        let commands = locale.format("telegram.commands", &json!({}));
        for (page, _) in PAGES {
            assert!(
                commands
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(page)),
                "{tag} {page}"
            );
            assert!(valid_keyboard(&keyboard(locale, page)));
        }
    }
    for tag in crate::language::available("discord") {
        let words = locales::Wording::for_tag("discord", tag);
        assert!(
            words.note.contains("arivo.txt") && discord_body(&words.note).is_some(),
            "{tag}"
        );
        let cover = legend(crate::language::resolve("discord", tag), "/start", "");
        assert!(
            words.description.encode_utf16().count() + cover.encode_utf16().count() <= 1024,
            "{tag}"
        );
    }
}
