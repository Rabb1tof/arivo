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
        "nodes":[{"local":true,"update_available":true}]});
    announce_panel(s, &status, false).await?;
    announce_cached(s, "local", &status, &Value::Null).await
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
    for (id, tag, title) in [
        ("telegram", "de", "Arivo-Vorabversion"),
        ("discord", "en", "Arivo prerelease"),
        ("mail", "ru", "Предрелиз Arivo"),
        ("webhook", "de", "Arivo-Vorabversion"),
    ] {
        let d = sent.iter().find(|r| r["channel"] == id).unwrap();
        assert_eq!(d["event_id"], entry["id"]);
        assert_eq!(d["language"], tag);
        assert_eq!(d["message"], format!("{title} · {version}"));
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
            if german {
                "Arivo-Update · 2.1.0"
            } else {
                "Arivo update · 2.1.0"
            }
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
    assert_eq!(latest[0]["message"], "Arivo-Update · 2.5.0");
    assert_eq!(latest[0]["event_id"], event["id"]);
    assert_eq!(latest[1]["language"], "ru");
    assert_eq!(latest[1]["state"], "deferred");
    assert_eq!(db.events(Some("update".into()), 20).await?, [event]);
    Ok(())
}

#[tokio::test]
async fn a_full_destination_keeps_the_original_catalog_count_until_it_can_enqueue() -> Result<()> {
    let (_dir, s, _socket) = fixture().await?;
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
        "Доступен каталог шаблонов Winter · ÄÖÜ · 2 изменения"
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
        "Vorlagenkatalog Winter · ÄÖÜ verfügbar · 2 Änderungen"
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
                    assert_eq!(body["text"], format!("Arivo-Vorabversion · {version}"));
                    assert!(body.get("reply_markup").is_none());
                }
                "discord" => {
                    assert_eq!(path, "/discord?wait=true");
                    assert_eq!(body["content"], format!("**Arivo prerelease · {version}**"));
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
                        json!({"message":format!("Arivo-Vorabversion · {version}"),"source":"Arivo","ts":letter["ts"]})
                    );
                }
            }
        }
        let letter = batch.iter().find(|row| row["channel"] == "mail").unwrap();
        assert_eq!(letter["event_id"], event["id"]);
        if i == 0 {
            assert_eq!(letter["message"], "Предрелиз Arivo · 2.1.0-rc.3");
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
            assert_eq!(letter["message"], "Arivo prerelease · 2.1.0-rc.4");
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
    server.abort();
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
