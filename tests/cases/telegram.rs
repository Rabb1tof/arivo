use super::*;
use axum::{
    Json, Router,
    body::Bytes,
    http::{StatusCode, Uri},
    routing::post,
};
use tokio::{sync::mpsc, time::timeout};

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
    let later = entries[0]["id"].as_i64().unwrap();
    db.run(move |c| {
        c.execute(
            "UPDATE deliveries SET due=?1 WHERE id=?2",
            [now() + 300, later],
        )?;
        Ok(())
    })
    .await?;
    n.drain(&node, &fleet, &cfg, true).await?;
    assert_eq!(calls.try_recv()?.0, "sendMessage");
    assert!(calls.try_recv().is_err());
    let earlier = entries[1]["id"].as_i64().unwrap();
    db.run(move |c| {
        c.execute("UPDATE deliveries SET due=0 WHERE id=?", [earlier])?;
        Ok(())
    })
    .await?;
    n.drain(&node, &fleet, &cfg, true).await?;
    assert_eq!(calls.try_recv()?.0, "sendMessage");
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
    n.drain(&node, &fleet, &cfg, true).await?;
    assert_eq!(calls.try_recv()?.0, "editMessageText");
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
    n.deliver_telegram(&node, &fleet, 1, &ch, "CPU 25%").await?;
    assert_eq!(rx.try_recv()?.0, "sendMessage");
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(34));
    ch.charts = true;
    cfg.channels.insert("telegram".into(), ch.clone());
    db.save("channels", &cfg).await?;
    n.deliver_telegram(&node, &fleet, 1, &ch, "CPU 25%").await?;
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
    n.deliver_telegram(&node, &fleet, 1, &ch, "CPU 26%").await?;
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
    send_messages(&db, &rules, "local", vec![("summary", "Сводка".into())]).await?;
    n.drain(&node, &fleet, &cfg, true).await?;
    let (op, data) = rx.try_recv()?;
    assert_eq!(op, "sendPhoto");
    assert!(!String::from_utf8_lossy(&data).contains("reply_markup"));
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(34));
    reject.store(true, std::sync::atomic::Ordering::SeqCst);
    send_messages(
        &db,
        &rules,
        "local",
        vec![("summary", "Следующая сводка".into())],
    )
    .await?;
    n.drain(&node, &fleet, &cfg, true).await?;
    assert_eq!(rx.try_recv()?.0, "sendPhoto");
    let (op, data) = rx.try_recv()?;
    assert_eq!(op, "sendMessage");
    assert_eq!(
        serde_json::from_slice::<Value>(&data)?["text"],
        "Следующая сводка"
    );
    assert_eq!(
        n.call(&node, "deliveries", json!({})).await?[0]["state"],
        "sent"
    );
    server.abort();
    Ok(())
}
