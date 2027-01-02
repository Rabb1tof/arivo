//! Exercise the real maintenance writer and queue. No sender or external
//! integration is started outside the loopback transport test.
use super::*;
use jobs::guards::fixture;

async fn channels(s: &Web) -> Result<Value> {
    s.notify.call(&s.node, "channels", json!({})).await
}
async fn deliveries(s: &Web) -> Result<Value> {
    s.notify.call(&s.node, "deliveries", json!({})).await
}
async fn select(s: &Web, id: &str, tag: &str) -> Result<()> {
    let revision = channels(s).await?["channels"][id]["language_revision"].clone();
    s.notify
        .call(
            &s.node,
            "channel-set",
            json!({"channel":id,"config":{"language":tag,"language_revision":revision}}),
        )
        .await?;
    Ok(())
}
async fn report(s: &Web, version: &str, checked: i64) -> Result<()> {
    let status = json!({"release":{"configured":true,"available":version,"checked":checked},
        "nodes":[{"local":true,"update_available":true,"version":"0.18.0",
            "snapshot":{"host":{"name":"demo.example"}}}]});
    announce_panel(s, &status, false).await?;
    announce_cached(s, "local", &status, &Value::Null).await
}

fn expected(tag: &str, version: &str) -> String {
    let preview = version.contains("-rc.");
    let (heading, host, review) = match tag {
        "ru" => (
            if preview {
                format!("Доступен предрелиз Arivo {version}")
            } else {
                format!("Доступна стабильная версия Arivo {version}")
            },
            "Панель на demo.example",
            "Откройте «Обзор → Быстрые действия → Обновить Arivo». Установка требует подтверждения.",
        ),
        "de" => (
            if preview {
                format!("Arivo-Vorabversion {version} verfügbar")
            } else {
                format!("Stabile Arivo-Version {version} verfügbar")
            },
            "Panel auf demo.example",
            "Öffnen Sie „Übersicht → Schnellzugriff → Arivo aktualisieren“. Die Installation erfordert eine Bestätigung.",
        ),
        "en" => (
            if preview {
                format!("Arivo prerelease {version} available")
            } else {
                format!("Stable Arivo release {version} available")
            },
            "Panel on demo.example",
            "Open Overview → Quick actions → Update Arivo. Installation requires confirmation.",
        ),
        _ => unreachable!(),
    };
    format!("{heading}\n{host} · 0.18.0 → {version}\n\n{review}")
}
async fn bell(s: &Web) -> Result<Value> {
    let viewer = crate::auth::Grant {
        member: None,
        owner: "fixture".into(),
        origin: "https://panel.test".into(),
        key: String::new(),
        expires: now() + 120,
        revoked: tokio::sync::watch::channel(false).1,
    };
    let res = crate::api::control::manage(s, &viewer, "inbox", json!({"action":"list"})).await;
    assert!(res.status().is_success());
    let bytes = axum::body::to_bytes(res.into_body(), 1024 * 1024).await?;
    Ok(serde_json::from_slice(&bytes)?)
}
const CHANNELS: [&str; 4] = ["telegram", "discord", "mail", "webhook"];

#[tokio::test]
async fn one_release_keeps_its_identity_across_the_bell_each_subscription_and_retry() -> Result<()>
{
    let (_dir, s, _socket) = fixture().await?;
    let db = &s.node.db;
    db.save("channels",&json!({
        "channels":CHANNELS.into_iter().map(|name|(name.to_owned(),json!({"enabled":true}))).collect::<serde_json::Map<String,Value>>(),
        "rules":{"local":{"daily":true, "hour":17,"minute":47,
                "routes":{"updates":CHANNELS,"summary":["mail"]}}}
    })).await?;
    for (id, tag) in [("telegram", "de"), ("mail", "ru"), ("webhook", "de")] {
        select(&s, id, tag).await?;
    }
    let scheduled = s.notify.daily_schedules(db).await?;
    assert_eq!(scheduled[0]["cron"], "47 17 * * *");
    let checked = now() - 2;
    let version = "2.1.0-rc.3+qa";
    report(&s, version, checked).await?;
    let events = db.events(Some("update".into()), 20).await?;
    assert_eq!(events.len(), 1);
    let entry = &events[0];
    assert_eq!(entry["message"], "Arivo prerelease · 2.1.0-rc.3+qa");
    assert_eq!(
        entry["presentation"],
        json!({"key":"updates.arivo_preview","args":{"version":version}})
    );
    let timeline = crate::timeline::query(&s.node, json!({"kind":"update"})).await?;
    assert_eq!(timeline["items"][0]["id"], entry["id"]);
    assert_eq!(timeline["items"][0]["presentation"], entry["presentation"]);
    assert!(timeline["items"][0].get("destination").is_none());
    let inbox = bell(&s).await?;
    let row = inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "update")
        .unwrap();
    assert_eq!(row["destination"], "panel");
    assert_eq!(row["id"], format!("event-{}", entry["id"]));
    assert_eq!(row["created"], entry["ts"]);
    assert_eq!(row["presentation"], entry["presentation"]);
    let first = deliveries(&s).await?;
    let sent = first.as_array().unwrap();
    assert_eq!(sent.len(), 4);
    for (id, tag) in [
        ("telegram", "de"),
        ("discord", "en"),
        ("mail", "ru"),
        ("webhook", "de"),
    ] {
        let d = sent.iter().find(|r| r["channel"] == id).unwrap();
        assert_eq!(d["event_id"], entry["id"]);
        assert_eq!(d["language"], tag);
        assert_eq!(d["message"], expected(tag, version));
    }
    let email = sent.iter().find(|r| r["channel"] == "mail").unwrap();
    db.run(|db| {
        db.execute(
            "UPDATE deliveries SET state='failed',tries=3 WHERE channel='mail'",
            [],
        )?;
        Ok(())
    })
    .await?;
    select(&s, "mail", "en").await?;
    s.notify
        .call(
            &s.node,
            "retry-delivery",
            json!({"channel":"mail","id":email["id"]}),
        )
        .await?;
    report(&s, version, checked + 1).await?;
    assert_eq!(deliveries(&s).await?, first);
    assert_eq!(s.notify.daily_schedules(db).await?, scheduled);
    report(&s, "2.1.0", checked + 2).await?;
    let all = deliveries(&s).await?;
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 8);
    assert_eq!(&all[4..], sent);
    let events = db.events(Some("update".into()), 20).await?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["presentation"]["key"], "updates.arivo_release");
    assert_eq!(events[1], *entry);
    for id in CHANNELS {
        let d = all[..4].iter().find(|r| r["channel"] == id).unwrap();
        let german = id == "telegram" || id == "webhook";
        assert_eq!(d["language"], if german { "de" } else { "en" });
        assert_eq!(d["event_id"], events[0]["id"]);
        assert_eq!(
            d["message"],
            expected(if german { "de" } else { "en" }, "2.1.0")
        );
    }
    Ok(())
}

#[tokio::test]
async fn periods_with_an_exhausted_queue_keep_the_correct_language_and_event() -> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
    let db = &s.node.db;
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true}},
        "rules":{"local":{"routes":{"updates":["mail"],"urgent":["mail"]}}}}),
    )
    .await?;
    select(&s, "mail", "ru").await?;
    db.run(|db| {
        for _ in 0..64 {
            assert!(crate::notify::enqueue_update(
                db, "local", "mail", "earlier"
            )?);
        }
        let tx = db.transaction()?;
        let text = crate::language::Text {
            key: "delivery.check",
            args: json!({}),
        };
        let destinations = ["mail".to_owned()];
        for i in 1..=65 {
            crate::notify::enqueue_period(
                &tx,
                destinations.iter(),
                "local",
                "urgent",
                "fixture-period",
                &json!(i),
                crate::notify::Content::Event(&text, Some(300 + i)),
            )?;
        }
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM deliveries JOIN delivery_text ON delivery_id=id
            WHERE state='deferred' AND language='ru' AND message='Arivo · Проверка подключения'
            AND event_id=300+id-64",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 64);
        assert_eq!(
            crate::store::get::<Value>(&tx, "urgent-overflow:mail:local")?.unwrap()["other"],
            1
        );
        tx.commit()?;
        Ok(())
    })
    .await?;
    let checked = now();
    report(&s, "2.5.0", checked).await?;
    let event = db.events(Some("update".into()), 1).await?.remove(0);
    select(&s, "mail", "de").await?;
    db.run(|db| {
        db.execute(
            "UPDATE deliveries SET state='sent' WHERE state='waiting'",
            [],
        )?;
        Ok(())
    })
    .await?;
    report(&s, "2.5.0", checked).await?;
    let latest = deliveries(&s).await?;
    assert_eq!(latest[0]["language"], "de");
    assert_eq!(latest[0]["message"], expected("de", "2.5.0"));
    assert_eq!(latest[0]["event_id"], event["id"]);
    assert_eq!(latest[1]["language"], "ru");
    assert_eq!(latest[1]["state"], "deferred");
    assert_eq!(db.events(Some("update".into()), 20).await?, [event]);
    Ok(())
}

#[tokio::test]
async fn waiting_for_space_does_not_offer_an_already_updated_panel() -> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
    let db = &s.node.db;
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":{"routes":{"updates":["mail","webhook"]}}}}),
    )
    .await?;
    db.run(|db| {
        for _ in 0..64 {
            assert!(crate::notify::enqueue_update(
                db, "local", "mail", "earlier"
            )?);
        }
        Ok(())
    })
    .await?;
    report(&s, "2.5.0", now() - 1).await?;
    let before = deliveries(&s).await?;
    assert_eq!(before[0]["message"], expected("en", "2.5.0"));
    db.run(|db| {
        db.execute(
            "UPDATE deliveries SET state='sent' WHERE message='earlier'",
            [],
        )?;
        Ok(())
    })
    .await?;
    let status = json!({"release":{"configured":true,"available":"2.5.0","checked":now()},
        "nodes":[{"local":true,"name":"demo.example","version":"2.5.0","update_available":false},
        {"local":false,"name":"private-agent","update_available":true,
         "online":true,"control":true,"updates":true}]});
    announce_panel(&s, &status, false).await?;
    let after = deliveries(&s).await?;
    assert_eq!(after[0]["event_id"], before[0]["event_id"]);
    assert_eq!(after[1], before[0]);
    assert_eq!(
        after[0]["message"],
        "Stable Arivo release 2.5.0 available\nPanel on demo.example · Update available for connected agents\n\nOpen Overview → Quick actions → Update Arivo. Installation requires confirmation."
    );
    Ok(())
}

#[tokio::test]
async fn agent_only_release_waits_for_a_selectable_target_and_keeps_remote_details_private()
-> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
    let db = &s.node.db;
    db.save("channels",&json!({
        "channels":{"telegram":{"enabled":true},"mail":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":{"routes":{"updates":["telegram","mail","webhook"]}}}
    })).await?;
    select(&s, "telegram", "ru").await?;
    select(&s, "mail", "de").await?;
    let candidate = json!({"local":false,"name":"private-agent","version":"0.8.8",
        "update_available":true,"online":true,"control":true,"updates":true});
    let mut status = json!({"release":{"configured":true,"available":"2.5.0","checked":now()},
        "nodes":[{"local":true,"name":"demo.example","version":"2.5.0","update_available":false}]});
    for (field, value) in [
        ("online", false),
        ("control", false),
        ("updates", false),
        ("track_unsupported", true),
    ] {
        let mut blocked = candidate.clone();
        blocked[field] = json!(value);
        status["nodes"].as_array_mut().unwrap().push(blocked);
        announce_panel(&s, &status, false).await?;
        assert!(
            deliveries(&s).await?.as_array().unwrap().is_empty(),
            "{field}"
        );
    }
    assert!(db.events(Some("update".into()), 20).await?.is_empty());
    assert!(db.load::<String>("notified-panel-version").await?.is_none());
    status["nodes"].as_array_mut().unwrap().push(candidate);
    announce_cached(&s, "local", &status, &Value::Null).await?;
    assert!(deliveries(&s).await?.as_array().unwrap().is_empty());
    for _ in 0..2 {
        announce_panel(&s, &status, false).await?;
    }
    let sent = deliveries(&s).await?;
    let rows = sent.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (tag, line) in [
        (
            "en",
            "Panel on demo.example · Update available for connected agents",
        ),
        (
            "ru",
            "Панель на demo.example · доступно обновление для подключённых агентов",
        ),
        (
            "de",
            "Panel auf demo.example · Update für verbundene Agenten verfügbar",
        ),
    ] {
        let row = rows.iter().find(|r| r["language"] == tag).unwrap();
        let body = expected(tag, "2.5.0");
        assert_eq!(
            row["message"],
            body.replace(body.lines().nth(1).unwrap(), line)
        );
    }
    assert_eq!(db.events(Some("update".into()), 20).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_full_destination_keeps_the_original_catalog_count_until_it_can_enqueue() -> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
    let mut snapshot = crate::metrics::Snapshot::default();
    snapshot.host.name = "demo.example".to_owned();
    s.node.metrics.latest.send_replace(Arc::new(snapshot));
    let db = &s.node.db;
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":{"routes":{"updates":["mail","webhook"]}}}}),
    )
    .await?;
    select(&s, "webhook", "ru").await?;
    db.run(|db| {
        for _ in 0..64 {
            assert!(crate::notify::enqueue_update(
                db, "local", "mail", "earlier"
            )?);
        }
        Ok(())
    })
    .await?;
    let edition = json!({"label":"Winter · ÄÖÜ","revision":29});
    announce_catalog(&s, "local", &edition, &json!(["one", "two"])).await?;
    let event = db.events(Some("update".into()), 1).await?.remove(0);
    let initial = deliveries(&s).await?;
    assert_eq!(
        initial[0]["message"],
        "Доступен каталог шаблонов Winter · ÄÖÜ · 2 изменения\ndemo.example · редакция каталога 29\nСреди изменений — one, two\nВ разделе «Проекты → Шаблоны» нажмите «Доступен новый каталог»."
    );
    assert_eq!(initial[0]["event_id"], event["id"]);
    select(&s, "mail", "de").await?;
    db.run(|db| {
        db.execute(
            "UPDATE deliveries SET state='sent' WHERE message='earlier'",
            [],
        )?;
        Ok(())
    })
    .await?;
    // The local catalog can change between the two checks of this revision.
    announce_catalog(&s, "local", &edition, &json!(["one"])).await?;
    let after = deliveries(&s).await?;
    assert_eq!(
        after[0]["message"],
        "Vorlagenkatalog Winter · ÄÖÜ verfügbar · 2 Änderungen\ndemo.example · Katalogrevision 29\nÄnderungen unter anderem an one, two\nWählen Sie unter „Projekte → Vorlagen“ die Option „Neuer Katalog verfügbar“."
    );
    assert_eq!(after[0]["language"], "de");
    assert_eq!(after[0]["event_id"], event["id"]);
    assert_eq!(after[1], initial[0]);
    assert_eq!(db.events(Some("update".into()), 10).await?, [event]);
    Ok(())
}

#[tokio::test]
async fn the_same_worker_announcement_reaches_four_local_transports_and_survives_smtp_retry()
-> Result<()> {
    use axum::{
        Json, Router,
        http::{HeaderMap, Uri},
        routing::post,
    };
    use tokio::{net::TcpListener, sync::mpsc, time::timeout};
    let (_dir, s, _socket) = fixture().await?;
    let db = &s.node.db;
    let receiver = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", receiver.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, HeaderMap, Value)>(10);
    let router = Router::new().fallback(post(
        move |uri: Uri, headers: HeaderMap, Json(body): Json<Value>| {
            let tx = tx.clone();
            async move {
                tx.send((uri.to_string(), headers, body)).await.unwrap();
                Json(json!({"ok":true,"id":"9090","result":{"message_id":125}}))
            }
        },
    ));
    let server = tokio::spawn(async move {
        let _ = axum::serve(receiver, router).await;
    });
    db.save("channels",&json!({
        "channels":{
            "telegram":{"enabled":true,"address":"12345","secret":"fixture"},
            "webhook":{"enabled":true,"secret":format!("{base}/receiver")},
            "discord":{"enabled":true,"secret":format!("{base}/discord")},
            "mail":{"enabled":true,"server":"localhost","port":465,"from":"arivo@example.invalid",
                    "address":"owner@example.invalid","user":"arivo","secret":"local"}
        },
        "rules":{"local":{"routes":{"updates":CHANNELS}}}
    })).await?;
    for (id, tag) in [("telegram", "de"), ("mail", "ru"), ("webhook", "de")] {
        select(&s, id, tag).await?;
    }
    let checked = now() - 2;
    for (i, version) in ["2.1.0-rc.3", "2.1.0-rc.4"].into_iter().enumerate() {
        report(&s, version, checked + i as i64).await?;
        let rows = deliveries(&s).await?;
        let batch = &rows.as_array().unwrap()[..4];
        let event = db.events(Some("update".into()), 1).await?.remove(0);
        for id in ["telegram", "discord", "webhook"] {
            let letter = batch.iter().find(|row| row["channel"] == id).unwrap();
            assert_eq!(letter["event_id"], event["id"]);
            s.notify
                .local_http_delivery(&s.node, &s.fleet, id, &base)
                .await?;
            let (path, headers, body) = timeout(Duration::from_secs(3), rx.recv()).await?.unwrap();
            match id {
                "telegram" => {
                    assert_eq!(path, "/botfixture/sendMessage");
                    assert_eq!(body["chat_id"], "12345");
                    assert_eq!(body["text"], expected("de", version));
                    assert!(body.get("parse_mode").is_none());
                    assert_eq!(body["link_preview_options"]["is_disabled"], true);
                    assert!(body.get("reply_markup").is_none());
                }
                "discord" => {
                    assert_eq!(path, "/discord?wait=true");
                    assert_eq!(
                        body["content"],
                        format!(
                            "**Arivo prerelease {version} available**\nPanel on demo.example · 0.18.0 → {version}\n\n**Open Overview → Quick actions → Update Arivo. Installation requires confirmation.**"
                        )
                    );
                    assert_eq!(body["allowed_mentions"]["parse"], json!([]));
                }
                _ => {
                    assert_eq!(path, "/receiver");
                    assert_eq!(
                        headers["Idempotency-Key"].to_str()?,
                        format!("arivo-{}-{}", letter["ts"], letter["id"])
                    );
                    assert_eq!(
                        body,
                        json!({"message":expected("de", version),"source":"Arivo","ts":letter["ts"]})
                    );
                }
            }
        }
        let letter = batch.iter().find(|row| row["channel"] == "mail").unwrap();
        assert_eq!(letter["event_id"], event["id"]);
        if i == 0 {
            assert_eq!(letter["message"], expected("ru", "2.1.0-rc.3"));
            assert_eq!(letter["language"], "ru");
            s.notify
                .local_email_delivery(&s.node, &s.fleet, letter, false)
                .await?;
            select(&s, "mail", "en").await?;
            let old = deliveries(&s).await?;
            let pending = old
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == letter["id"])
                .unwrap();
            assert_eq!(pending["state"], "waiting");
            assert_eq!(pending["tries"], 1);
            // Advance just the retry timer in this disposable database.
            db.run(|db| {
                assert_eq!(
                    db.execute(
                        "UPDATE deliveries SET due=0 WHERE channel='mail' AND state='waiting'",
                        []
                    )?,
                    1
                );
                Ok(())
            })
            .await?;
        } else {
            assert_eq!(letter["message"], expected("en", "2.1.0-rc.4"));
            assert_eq!(letter["language"], "en");
        }
        s.notify
            .local_email_delivery(&s.node, &s.fleet, letter, true)
            .await?;
        let final_rows = deliveries(&s).await?;
        let all = final_rows.as_array().unwrap();
        assert_eq!(all.len(), (i + 1) * 4);
        assert!(all.iter().all(|row| row["state"] == "sent"));
        for row in batch {
            let after = all.iter().find(|d| d["id"] == row["id"]).unwrap();
            assert_eq!(
                after["tries"],
                if i == 0 && row["channel"] == "mail" {
                    2
                } else {
                    1
                }
            );
            for key in ["channel", "ts", "message", "event_id", "language"] {
                assert_eq!(after[key], row[key]);
            }
        }
        assert!(rx.try_recv().is_err());
    }
    // Reproduce the original one-line Telegram notice with the real release
    // history from this build and a controlled, post-verification status.
    let version = "0.19.0-rc.1";
    let history = crate::update::history()
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["version"] == version)
        .unwrap();
    let changes = history["translations"]["ru"]["changes"].as_array().unwrap();
    let check = json!({"release":{"configured":true,"available":version,"checked":now(),
        "official":true,"checked_official":true,"track":"prerelease","checked_track":"prerelease",
        "notes":history},"nodes":[{"local":true,"update_available":true,"version":"0.18.0",
        "snapshot":{"host":{"name":"demo.example"}}}]});
    db.save("release-track", &crate::update::Track::Prerelease)
        .await?;
    select(&s, "telegram", "ru").await?;
    announce_panel(&s, &check, false).await?;
    announce_cached(&s, "local", &check, &Value::Null).await?;
    s.notify
        .local_http_delivery(&s.node, &s.fleet, "telegram", &base)
        .await?;
    let (path, _, body) = timeout(Duration::from_secs(3), rx.recv()).await?.unwrap();
    assert_eq!(path, "/botfixture/sendMessage");
    let review = expected("ru", version).replace(
        "\n\n",
        &format!(
            "\n\nЧто нового\n• {}\n• {}\n\n",
            changes[0].as_str().unwrap(),
            changes[1].as_str().unwrap()
        ),
    );
    let url = "https://github.com/Rabb1tof/arivo/releases/tag/v0.19.0-rc.1";
    assert_eq!(body["text"], format!("{review}\n{url}"));
    assert!(body.get("reply_markup").is_none() && body.get("parse_mode").is_none());
    assert_eq!(body["link_preview_options"]["is_disabled"], true);
    let text = field(&body, "text").encode_utf16().collect::<Vec<_>>();
    for (entity, value) in body["entities"].as_array().unwrap().iter().zip([
        "Доступен предрелиз Arivo 0.19.0-rc.1",
        "Что нового",
        "Откройте «Обзор → Быстрые действия → Обновить Arivo». Установка требует подтверждения.",
    ]) {
        let start = entity["offset"].as_u64().unwrap() as usize;
        let end = start + entity["length"].as_u64().unwrap() as usize;
        assert_eq!(entity["type"], "bold");
        assert_eq!(String::from_utf16(&text[start..end])?, value);
    }
    assert_eq!(body["entities"].as_array().unwrap().len(), 3);
    assert_eq!(deliveries(&s).await?.as_array().unwrap().len(), 12);
    s.notify
        .local_http_delivery(&s.node, &s.fleet, "discord", &base)
        .await?;
    let (_, _, body) = timeout(Duration::from_secs(3), rx.recv()).await?.unwrap();
    assert!(field(&body, "content").contains("Release highlights"));
    assert!(!field(&body, "content").contains("Что нового"));

    let mut next = check;
    let marker = "📦 <b>*tag*</b> @everyone <@123>";
    let version = "2.2.0-rc.1";
    next["release"]["available"] = json!(version);
    next["release"]["notes"] = json!({"version":version,"language":"en","changes":[marker],"translations":{
        "ru":{"version":version,"language":"ru","changes":[marker]}}});
    announce_panel(&s, &next, false).await?;
    for channel in ["telegram", "discord"] {
        s.notify
            .local_http_delivery(&s.node, &s.fleet, channel, &base)
            .await?;
        let (_, _, body) = timeout(Duration::from_secs(3), rx.recv()).await?.unwrap();
        if channel == "telegram" {
            assert!(field(&body, "text").contains(marker));
            assert!(body.get("parse_mode").is_none());
            assert_eq!(body["entities"].as_array().unwrap().len(), 3);
        } else {
            assert_eq!(body["allowed_mentions"]["parse"], json!([]));
            assert!(field(&body, "content").contains(r"📦 \<b\>\*tag\*\</b\> @everyone \<@123\>"));
        }
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn release_links_and_notes_require_matching_sources_targets_and_language() -> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
    let db = &s.node.db;
    db.save(
        "channels",
        &json!({"channels":{"telegram":{"enabled":true}},
        "rules":{"local":{"routes":{"updates":["telegram"]}}}}),
    )
    .await?;
    select(&s, "telegram", "ru").await?;
    for (index, scenario) in [
        "legacy",
        "custom",
        "unverified",
        "another-track",
        "wrong-version",
        "wrong-translation",
        "wrong-language",
        "bad-line",
        "agents",
    ]
    .into_iter()
    .enumerate()
    {
        let version = format!("2.4.{index}");
        let mut status = json!({
            "release":{"configured":true,"available":version,"checked":now(),
                "official":true,"checked_official":true,"track":"installed","checked_track":"installed",
                "notes":{"version":version,"language":"en","changes":["English only"],
                    "translations":{"ru":{"version":version,"language":"ru","changes":["Новая функция"]}}}},
            "nodes":[{"local":true,"update_available":true,"version":"0.18.0"},
                     {"local":false,"name":"private-agent","version":"0.8.8","update_available":true,
                      "online":true,"control":true,"updates":true}]});
        let release = &mut status["release"];
        match scenario {
            "legacy" => {
                release.as_object_mut().unwrap().remove("checked_official");
            }
            "custom" => release["official"] = json!(false),
            "unverified" => release["checked_official"] = json!(false),
            "another-track" => release["checked_track"] = json!("prerelease"),
            "wrong-version" => release["notes"]["version"] = json!("2.5.0"),
            "wrong-translation" => {
                release["notes"]["translations"]["ru"]["version"] = json!("2.5.0")
            }
            "wrong-language" => release["notes"]["translations"]["ru"]["language"] = json!("de"),
            "bad-line" => {
                release["notes"]["translations"]["ru"]["changes"] = json!(["untrusted\nline"])
            }
            "agents" => {
                status["nodes"][0]["update_available"] = json!(false);
                announce_cached(&s, "local", &status, &Value::Null).await?;
                assert_eq!(deliveries(&s).await?.as_array().unwrap().len(), index);
            }
            _ => unreachable!(),
        }
        announce_panel(&s, &status, false).await?;
        let entries = deliveries(&s).await?;
        assert_eq!(entries.as_array().unwrap().len(), index + 1);
        let text = field(&entries[0], "message");
        assert!(
            text.starts_with(&format!(
                "Доступна стабильная версия Arivo {version}\nПанель на этом сервере"
            )),
            "{text}"
        );
        assert_eq!(
            text.contains(&format!("0.18.0 → {version}")),
            scenario != "agents"
        );
        assert_eq!(
            text.contains("для подключённых агентов"),
            scenario == "agents"
        );
        assert_eq!(text.contains("Что нового"), scenario == "agents");
        assert_eq!(text.contains("Новая функция"), scenario == "agents");
        assert_eq!(
            text.contains("https://"),
            matches!(
                scenario,
                "wrong-version" | "wrong-translation" | "wrong-language" | "bad-line" | "agents"
            )
        );
        for forbidden in [
            "private-agent",
            "0.8.8",
            "English only",
            "untrusted",
            "local",
        ] {
            assert!(!text.contains(forbidden), "{text}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn damaged_or_unrelated_metadata_cannot_replace_the_original_record() -> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
    report(&s, "2.1.0", now()).await?;
    let entry = s.node.db.events(Some("update".into()), 1).await?.remove(0);
    for meta in [
        "invalid",
        r#"{"destination":"panel","presentation":45}"#,
        r#"{"presentation":{"key":"updates.arivo_release","args":[]}}"#,
    ] {
        s.node
            .db
            .run(move |db| {
                db.execute("UPDATE event_text SET meta=?", [meta])?;
                Ok(())
            })
            .await?;
        let timeline = crate::timeline::query(&s.node, json!({"kind":"update"})).await?;
        let log = s.node.db.events(Some("update".into()), 1).await?.remove(0);
        for row in [&timeline["items"][0], &log] {
            assert_eq!(row["message"], entry["message"]);
            assert_eq!(row["id"], entry["id"]);
            assert!(row["presentation"].is_null());
        }
        let inbox = bell(&s).await?;
        assert_eq!(inbox["items"][0]["title"], entry["message"]);
        assert!(inbox["items"][0]["presentation"].is_null());
    }
    Ok(())
}
