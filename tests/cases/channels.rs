use super::*;
use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    routing::post,
};
use tokio::{sync::mpsc, time::timeout};

#[test]
fn enabling_load_notifications_rearms_only_the_relevant_fleet_alarms() {
    let mut before = Config::default();
    before.rules.insert("edge".into(), Rules::default());
    before.rules.insert("local".into(), Rules::default());
    let mut active = before.clone();
    active.channels.insert(
        "telegram".into(),
        Channel {
            enabled: true,
            secret: "fixture".into(),
            address: "123".into(),
            ..Default::default()
        },
    );
    active
        .rules
        .get_mut("edge")
        .unwrap()
        .routes
        .insert("load".into(), vec!["telegram".into()]);
    assert!(!before.same_route(&active, "edge", "load"));
    assert!(before.same_route(&active, "local", "load"));
    assert!(before.same_route(&active, "edge", "urgent"));
    let mut later = active.clone();
    later.channels.get_mut("telegram").unwrap().chart_hours = Some(24);
    assert!(active.same_route(&later, "edge", "load"));
    later.channels.get_mut("telegram").unwrap().address = "234".into();
    assert!(!active.same_route(&later, "edge", "load"));
    let mut later = active.clone();
    later.rules.get_mut("edge").unwrap().thresholds[1] = 7;
    assert!(!active.same_route(&later, "edge", "load"));
}

#[tokio::test]
async fn active_alarm_reaches_new_destination_once_without_replaying_to_existing_recipient()
-> Result<()> {
    for still_high in [false, true] {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let mut rule = Rules {
            thresholds: [80, 0, 0],
            minutes: 1,
            routes: [("load".to_owned(), vec!["mail".to_owned()])].into(),
            ..Default::default()
        };
        let mut config = Config::default();
        for ch in ["mail", "webhook"] {
            config.channels.insert(
                ch.into(),
                Channel {
                    enabled: true,
                    ..Default::default()
                },
            );
        }
        config.rules.insert("edge".into(), rule.clone());
        db.save("channels", &config).await?;
        let mut limits = Default::default();
        for ts in [1000, 1030, 1060] {
            let mut s = sample(ts);
            s.usage.cpu = Some(90.);
            evaluate_node(&db, &rule, &mut limits, "edge", "lab", &s, ts).await?;
        }
        rule.routes.get_mut("load").unwrap().push("webhook".into());
        config.rules.insert("edge".into(), rule.clone());
        db.save("channels", &config).await?;
        // A route change clears in-memory limits, not the original cursor.
        limits = Default::default();
        for ts in [1070, 1080, 1110, 1140, 1150, 1160] {
            let mut s = sample(ts);
            s.usage.cpu = match ts {
                1070 => None,
                1080..=1140 if still_high => Some(95.),
                _ => Some(40.),
            };
            evaluate_node(&db, &rule, &mut limits, "edge", "lab", &s, ts).await?;
        }
        db.run(move |c| {
            for ch in ["mail", "webhook"] {
                let mut stmt =
                    c.prepare("SELECT message FROM deliveries WHERE channel=?1 ORDER BY id")?;
                let rows = stmt
                    .query_map([ch], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                if ch == "mail" || still_high {
                    assert_eq!(rows.len(), 2, "{ch}: {rows:?}");
                    assert!(rows[0].contains("Порог превышен"));
                    assert!(rows[1].contains("Нагрузка в норме"));
                } else {
                    assert!(rows.is_empty(), "{rows:?}");
                }
            }
            Ok(())
        })
        .await?;
        assert_eq!(db.events(Some("alert".into()), 20).await?.len(), 2);
    }
    Ok(())
}

#[test]
fn chart_range_defaults_to_six_hours_and_rejects_unknown_periods() -> Result<()> {
    let legacy: Channel = serde_json::from_value(json!({"charts":true}))?;
    assert_eq!(legacy.public()["chart_hours"], 6);
    for hours in [0, 1, 2, 6, 24, 48, 168, 169] {
        let parsed: Channel = serde_json::from_value(json!({
            "enabled":true, "secret":"https://discord.com/api/webhooks/0/test",
            "charts":true, "chart_hours":hours
        }))?;
        assert_eq!(
            parsed.validate("discord").is_ok(),
            matches!(hours, 1 | 6 | 24 | 168)
        );
        if parsed.validate("discord").is_ok() {
            assert_eq!(parsed.public()["chart_hours"], hours);
        }
    }
    Ok(())
}

pub(super) fn sample(ts: i64) -> Snapshot {
    Snapshot {
        ts,
        uptime: 36_900,
        free: 972_767_900_000,
        swap_total: 8 << 30,
        swap: 0,
        load: [0.64, 0.42, 0.38],
        steal: Some(0.),
        iowait: Some(0.3),
        inodes_free: 6_532_102,
        host: crate::metrics::Host {
            name: "north-01".into(),
            cores: 16,
            total: 33_608_000_000,
            capacity: 1_080_000_000_000,
            interface: "eth0".into(),
            ..Default::default()
        },
        usage: crate::metrics::Usage {
            cpu: Some(15.7),
            ram: Some(8_504_000_000),
            disk: Some(107_232_100_000),
            rx: Some(2_000_000),
            tx: Some(810_000),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[tokio::test]
async fn discord_requires_a_message_id_preserves_thread_and_retries_rate_limits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, Value)>(6);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new().fallback(post(move |uri: Uri, Json(body): Json<Value>| {
        let tx = tx.clone();
        let count = count.clone();
        async move {
            tx.send((uri.query().unwrap_or("").into(), body))
                .await
                .unwrap();
            match count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => (StatusCode::NO_CONTENT, Json(json!({}))),
                1 => (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({"retry_after":33.25})),
                ),
                _ => (StatusCode::OK, Json(json!({"id":"99123"}))),
            }
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
        "discord":{"secret":format!("{base}/hook?thread_id=74&wait=false"),"enabled":true}
    }}))?;
    db.save("channels", &cfg).await?;
    let n = Notifications::default();
    queue(
        &db,
        "discord",
        "local",
        "Сводка\n\nCPU  21%\n@everyone <@123> *test*".into(),
    )
    .await?;
    n.drain(&node, &fleet, "discord").await?;
    let (query, payload) = rx.try_recv()?;
    assert_eq!(query, "thread_id=74&wait=true");
    assert_eq!(payload["allowed_mentions"]["parse"], json!([]));
    assert!(field(&payload, "content").contains("**Сводка**"));
    assert!(field(&payload, "content").contains("\\*test\\*"));
    assert_eq!(
        n.call(&node, "deliveries", json!({})).await?[0]["state"],
        "waiting"
    );
    db.run(|c| {
        c.execute("UPDATE deliveries SET due=0", [])?;
        Ok(())
    })
    .await?;
    let start = now();
    n.drain(&node, &fleet, "discord").await?;
    assert!(db.load::<i64>("discord-limited").await?.unwrap() >= start + 34);
    assert!(!n.drain(&node, &fleet, "discord").await?);
    assert!(db.load::<i64>("tg-limited").await?.is_none());
    db.run(|c| {
        crate::store::put(c, "discord-limited", &0)?;
        c.execute("UPDATE deliveries SET due=0", [])?;
        Ok(())
    })
    .await?;
    n.drain(&node, &fleet, "discord").await?;
    let list = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(list[0]["state"], "sent");
    assert_eq!(list[0]["tries"], 3);
    server.abort();
    Ok(())
}

#[tokio::test]
async fn acknowledged_webhook_retries_only_the_receipt_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/receipt", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel(8);
    let router = Router::new().fallback(post(move || {
        let sent = tx.clone();
        async move {
            sent.send(()).await.unwrap();
            StatusCode::NO_CONTENT
        }
    }));
    let service = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    db.save(
        "channels",
        &json!({"channels":{"webhook":{"secret":url,"enabled":true}},"rules":{}}),
    )
    .await?;
    queue(&db, "webhook", "local", "only once".into()).await?;
    db.run(|db|{
        db.execute_batch("CREATE TRIGGER blocked_ack BEFORE UPDATE OF state ON deliveries WHEN NEW.state='sent' BEGIN SELECT RAISE(FAIL,'temporary refusal'); END;")?;
        Ok(())
    }).await?;
    let monitor = Notifications::default();
    let mut delivery = std::pin::pin!(monitor.drain(&node, &fleet, "webhook"));
    tokio::select! {
        result=&mut delivery=>panic!("sent status lost: {result:?}"),
        signal=timeout(Duration::from_secs(5),rx.recv())=>assert!(signal?.is_some())
    }
    assert!(
        timeout(Duration::from_millis(240), &mut delivery)
            .await
            .is_err()
    );
    db.run(|c| {
        c.execute_batch("DROP TRIGGER blocked_ack")?;
        Ok(())
    })
    .await?;
    assert!(timeout(Duration::from_secs(5), delivery).await??);
    assert!(!monitor.drain(&node, &fleet, "webhook").await?);
    assert!(rx.try_recv().is_err());
    let rows = monitor.call(&node, "deliveries", json!({})).await?;
    assert_eq!(rows[0]["state"], "sent");
    assert_eq!(rows[0]["tries"], 1);
    service.abort();
    Ok(())
}

#[tokio::test]
async fn webhook_rejects_negative_ack_and_keeps_id_and_body_across_retry() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, Value)>(5);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let router = Router::new().fallback(post(move |h: HeaderMap, Json(body): Json<Value>| {
        let tx = tx.clone();
        let count = count.clone();
        async move {
            tx.send((h["idempotency-key"].to_str().unwrap().to_string(), body))
                .await
                .unwrap();
            match count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => (
                    StatusCode::OK,
                    [("retry-after", "0")],
                    Json(json!({"accepted":false})),
                ),
                1 => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [("retry-after", "40")],
                    Json(json!({})),
                ),
                _ => (
                    StatusCode::NO_CONTENT,
                    [("retry-after", "0")],
                    Json(json!({})),
                ),
            }
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let n = Notifications::default();
    let ch = Channel {
        enabled: true,
        secret: format!("{base}/receiver"),
        ..Default::default()
    };
    let msg = "Сводка\n\nХост  qa\nCPU  8,5%";
    assert!(
        n.deliver("webhook", &ch, msg, (1001, 8), "ru", None)
            .await
            .is_err()
    );
    assert_eq!(
        n.deliver("webhook", &ch, msg, (1001, 8), "ru", None)
            .await?,
        Some(40)
    );
    assert_eq!(
        n.deliver("webhook", &ch, msg, (1001, 8), "ru", None)
            .await?,
        None
    );
    let first = rx.try_recv()?;
    assert_eq!(first, rx.try_recv()?);
    assert_eq!(first, rx.try_recv()?);
    assert_eq!(first.0, "arivo-1001-8");
    assert_eq!(first.1, json!({"ts":1001,"source":"Arivo","message":msg}));
    server.abort();
    Ok(())
}

#[tokio::test]
async fn discord_daily_summary_sends_one_confirmed_png_only_when_enabled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    node.metrics.latest.send_replace(Arc::new(sample(now())));
    db.run(|c| {
        let last = now() / 60 * 60;
        for i in 1..=15 {
            c.execute(
                "INSERT INTO samples(resolution,ts,series,cpu,ram,disk,elapsed)
                 VALUES (60,?,'host',25,1200,2400,60)",
                [last - i * 60],
            )?;
        }
        Ok(())
    })
    .await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/discord", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(Uri, HeaderMap, Bytes)>(6);
    let router = Router::new().fallback(post(move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let tx = tx.clone();
        async move {
            tx.send((uri, headers, body)).await.unwrap();
            Json(json!({"id":"78263"}))
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let n = Notifications::default();
    let mut rules = Rules::default();
    for topic in ["summary", "urgent"] {
        rules
            .routes
            .insert(topic.to_owned(), vec!["discord".into()]);
    }
    for (charts, topic, with_picture) in [
        (true, "summary", true),
        (true, "urgent", false),
        (false, "summary", false),
    ] {
        let cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
            "discord":{"enabled":true,"secret":url,"charts":charts}
        }}))?;
        db.save("channels", &cfg).await?;
        let message = summary(&sample(now()));
        queue_periodic(
            &db,
            &rules,
            "local",
            topic,
            format!("test:{topic}"),
            json!(charts),
            message.clone(),
        )
        .await?;
        assert!(n.drain(&node, &fleet, "discord").await?);
        let (uri, headers, bytes) = rx.try_recv()?;
        assert_eq!(uri.query(), Some("wait=true"));
        let payload: Value = if with_picture {
            assert!(
                headers["content-type"]
                    .to_str()?
                    .starts_with("multipart/form-data; boundary=")
            );
            let form = String::from_utf8_lossy(&bytes);
            assert!(form.contains("name=\"files[0]\"; filename=\"arivo.png\""));
            assert!(bytes.windows(8).any(|s| s == b"\x89PNG\r\n\x1a\n"));
            let part = form.split_once("name=\"payload_json\"\r\n\r\n").unwrap().1;
            let payload: Value = serde_json::from_str(part.split_once("\r\n").unwrap().0)?;
            assert_eq!(payload["attachments"][0]["id"], 0);
            assert_eq!(payload["attachments"][0]["filename"], "arivo.png");
            payload
        } else {
            assert_eq!(headers["content-type"], "application/json");
            let payload: Value = serde_json::from_slice(&bytes)?;
            assert!(payload.get("attachments").is_none());
            payload
        };
        assert_eq!(payload["content"], discord_body(&message));
        assert_eq!(payload["allowed_mentions"]["parse"], json!([]));
        assert!(rx.try_recv().is_err());
        assert_eq!(
            n.call(&node, "deliveries", json!({})).await?[0]["state"],
            "sent"
        );
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn blocked_webhook_does_not_hold_discord_or_repost_after_rule_change() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (tx, mut rx) = mpsc::channel::<(String, Bytes)>(9);
    let release = Arc::new(Notify::new());
    let gate = release.clone();
    let router = Router::new().fallback(post(move |uri: Uri, body: Bytes| {
        let tx = tx.clone();
        let gate = gate.clone();
        async move {
            tx.send((uri.path().into(), body.clone())).await.unwrap();
            if uri.path() == "/slow" {
                gate.notified().await;
            }
            if uri.path() == "/discord" && body.starts_with(b"--") {
                return (
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    Json(json!({"ok":false})),
                );
            }
            (StatusCode::OK, Json(json!({"ok":true,"id":"111"})))
        }
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
        "webhook":{"enabled":true,"secret":format!("{base}/slow")},
        "discord":{"enabled":true,"secret":format!("{base}/discord"),"charts":true}
    }}))?;
    db.save("channels", &cfg).await?;
    let n = Notifications::default();
    node.metrics.latest.send_replace(Arc::new(sample(now())));
    queue(&db, "webhook", "local", "first".into()).await?;
    let task = tokio::spawn(
        n.clone()
            .run(node.clone(), crate::fleet::Fleet::new(db.clone())),
    );
    assert_eq!(
        timeout(Duration::from_secs(3), rx.recv()).await?.unwrap().0,
        "/slow"
    );
    n.call(&node, "rules-set", json!({"node":"local","rules":{}}))
        .await?;
    n.call(&node, "test-channel", json!({"channel":"discord"}))
        .await?;
    let (path, photo) = timeout(Duration::from_secs(2), rx.recv()).await?.unwrap();
    assert_eq!(path, "/discord");
    assert!(photo.windows(8).any(|s| s == b"\x89PNG\r\n\x1a\n"));
    let file = String::from_utf8_lossy(&photo);
    assert!(file.contains("name=\"payload_json\"") && file.contains("name=\"files[0]\""));
    let (path, text) = timeout(Duration::from_secs(2), rx.recv()).await?.unwrap();
    assert_eq!(path, "/discord");
    let payload: Value = serde_json::from_slice(&text)?;
    assert!(payload.get("attachments").is_none());
    assert!(field(&payload, "content").contains("Arivo · Connection test"));
    release.notify_one();
    timeout(Duration::from_secs(3), async {
        loop {
            let list = n.call(&node, "deliveries", json!({})).await.unwrap();
            if list
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["state"] == "sent")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    assert!(rx.try_recv().is_err());
    task.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn one_full_queue_still_allows_other_recipients() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    for _ in 0..64 {
        queue(&db, "webhook", "local", "old".into()).await?;
    }
    let rules = Rules {
        routes: [(
            "urgent".to_owned(),
            vec![
                "webhook".to_owned(),
                "mail".to_owned(),
                "telegram".to_owned(),
            ],
        )]
        .into(),
        ..Default::default()
    };
    db.save("channels", &json!({"rules":{},"channels":{"mail":{"enabled":true},"telegram":{"enabled":true},"webhook":{"enabled":true}}})).await?;
    queue_periodic(
        &db,
        &rules,
        "local",
        "urgent",
        "deploy-error".into(),
        json!(1),
        "deploy failed".into(),
    )
    .await?;
    assert_eq!(db.run(|c|Ok(c.query_row("SELECT count(*) FROM deliveries WHERE message='deploy failed' AND channel='webhook' AND state='deferred'",[],|r|r.get::<_,i64>(0))?)).await?,1);
    let count=db.run(|c|Ok(c.query_row("SELECT count(*) FROM deliveries WHERE message='deploy failed' AND channel IN ('telegram','mail')",[],|r|r.get::<_,i64>(0))?)).await?;
    assert_eq!(count, 2);
    Ok(())
}

#[test]
fn email_layout_escapes_external_names_and_preserves_information() {
    let message = "Ошибка · test-host\n\nПроверка HTTPS\nsite.test\n<svg onload='x'> & \"display\"\nIP  192.0.2.1\n11.02 · 14:31 МСК";
    let html = mail_body(message, "ru");
    assert!(html.contains(r#"<html lang="ru">"#));
    assert!(mail_body("OK", "de-AT").contains(r#"<html lang="de-AT">"#));
    assert!(mail_body("OK", "x\" invalid").contains(r#"<html lang="und">"#));
    assert!(!html.contains("<svg") && !html.contains("<script"));
    assert!(
        html.contains("&lt;svg") && html.contains("&amp;") && html.contains("&quot;display&quot;")
    );
    assert!(html.contains("<strong>192.0.2.1</strong>") && html.contains("site.test"));
    assert!(!html.contains("https://"));
}
