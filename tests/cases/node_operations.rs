use super::*;
use crate::{broker::Task, deploy::Runtime, trace::Trace};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(5);

fn fixture() -> Result<(tempfile::TempDir, Node, UnixListener)> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("mock.sock");
    let listener = UnixListener::bind(&socket)?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        Some(socket),
    );
    Ok((dir, node, listener))
}

async fn packet(listener: &UnixListener) -> Result<(UnixStream, Task)> {
    let (mut client, _) = listener.accept().await?;
    let mut bytes = vec![0; client.read_u32().await? as usize];
    client.read_exact(&mut bytes).await?;
    Ok((client, serde_json::from_slice(&bytes)?))
}

async fn reply(mut client: UnixStream, message: Value) -> Result<()> {
    let bytes = serde_json::to_vec(&message)?;
    client.write_u32(bytes.len() as u32).await?;
    client.write_all(&bytes).await?;
    Ok(())
}

#[tokio::test]
async fn matching_writes_share_one_broker_response_and_original_audit() -> Result<()> {
    let (_dir, node, listener) = fixture()?;
    let request =
        json!({"request_id":uuid::Uuid::new_v4(),"target":"demo:prod","confirmation":"test-key"});
    let first = Trace::from_peer(Some("192.0.2.1".parse()?), "Firefox/");
    let second = Trace::from_peer(Some("192.0.2.2".parse()?), "Chrome/");
    let original = first.scope(node.call("route-firewall", request.clone()));
    tokio::pin!(original);
    let (client, task) = tokio::select! {
        result = &mut original => panic!("missing broker call: {result:?}"),
        incoming = timeout(LIMIT, packet(&listener)) => incoming??,
    };
    assert!(matches!(task, Task::RouteFirewall { .. }));
    let duplicate = second.scope(node.call("route-firewall", request.clone()));
    tokio::pin!(duplicate);
    let mut changed = request.clone();
    changed["confirmation"] = json!("other-key");
    for (action, data) in [
        ("route-firewall", changed),
        ("save-storage", request.clone()),
    ] {
        let conflict = tokio::select! {
            biased;
            result = &mut duplicate => panic!("duplicate completed before owner: {result:?}"),
            result = timeout(LIMIT, node.call(action, data)) => result?.unwrap_err(),
        };
        assert_eq!(
            conflict.to_string(),
            "Another request already uses this operation ID"
        );
    }
    let expected = json!({"applied":true,"ports":[443],"ip":"192.0.2.5"});
    reply(client, json!({"data":expected})).await?;
    let (a, b) = timeout(LIMIT, async { tokio::join!(original, duplicate) }).await?;
    assert_eq!(a?, expected);
    assert_eq!(b?, expected);
    let reopened = Node::new(node.db.clone(), node.home.as_ref().clone(), None);
    assert_eq!(reopened.call("route-firewall", request).await?, expected);
    let events = node.db.events(Some("network".into()), 10).await?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["ip"], "192.0.2.1");
    assert_eq!(events[0]["client"], "Firefox");
    Ok(())
}

#[tokio::test]
async fn restore_options_are_read_only_for_a_visible_pinned_owner_snapshot() -> Result<()> {
    let (_dir, node, listener) = fixture()?;
    let snapshot = "b".repeat(64);
    let destination = "d".repeat(64);
    for mode in [
        "list", "scoped", "mismatch", "legacy", "network", "ordinary",
    ] {
        let mut query = json!({"id":"demo:prod","snapshot":snapshot,"limit":1});
        if mode == "list" {
            query = json!({"id":"demo:prod"});
        }
        if mode == "scoped" {
            query["_backup_scope"] = json!({});
        }
        let check = async {
            let (socket, task) = packet(&listener).await?;
            assert!(matches!(task,Task::Backup{ref action,..} if action=="backup-status"));
            let id = if mode == "mismatch" {
                "other:prod"
            } else {
                "demo:prod"
            };
            reply(
                socket,
                json!({"data":{"destination":destination,"index_protection":true,
                "items":[{"id":id,"snapshot":snapshot}]}}),
            )
            .await?;
            if matches!(mode, "legacy" | "network" | "ordinary") {
                let (socket, task) = packet(&listener).await?;
                let Task::Backup {
                    action,
                    data,
                    protect_index,
                } = task
                else {
                    panic!("expected a restore mode check")
                };
                assert!(protect_index && action == "backup-restore-mode");
                assert_eq!(
                    data,
                    json!({"id":id,"snapshot":snapshot,"destination":destination})
                );
                let response = if mode == "legacy" {
                    json!({"error":"unsupported"})
                } else {
                    json!({"data":mode=="ordinary"})
                };
                reply(socket, response).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (response, checked) = timeout(LIMIT, async {
            tokio::join!(node.call("backup-status", query), check)
        })
        .await?;
        checked?;
        let expected = match mode {
            "network" => json!(false),
            "ordinary" => json!(true),
            _ => Value::Null,
        };
        assert_eq!(response?["items"][0]["keep_allowed"], expected);
    }
    Ok(())
}

#[tokio::test]
async fn backup_missing_reply_survives_subscribers_cache_and_audit_failure() -> Result<()> {
    for action in ["backup-create", "backup-verify", "backup-trim"] {
        let (_dir, node, listener) = fixture()?;
        let data = json!({"request_id":uuid::Uuid::new_v4(),"id":"demo:prod","confirm":true});
        let first = node.call(action, data.clone());
        tokio::pin!(first);
        let (client, task) = tokio::select! {
            result=&mut first=>panic!("expected a backup action {result:?}"),
            pair=timeout(LIMIT,packet(&listener))=>pair??,
        };
        assert!(matches!(task,Task::Backup{action:ref op,..} if op==action));
        let other = node.call(action, data.clone());
        tokio::pin!(other);
        tokio::select! {
            biased;
            result=&mut other=>panic!("subscriber detached {result:?}"),
            _=tokio::task::yield_now()=>{},
        }
        if action == "backup-verify" {
            node.db.run(|db|{
                db.execute_batch("CREATE TEMP TRIGGER offline_audit BEFORE INSERT ON events WHEN NEW.kind='backup' BEGIN SELECT RAISE(FAIL,'audit unavailable'); END;")?;
                Ok(())
            }).await?;
        }
        // A well-framed envelope with no data and no explicit refusal.
        reply(client, json!({})).await?;
        let (a, b) = timeout(LIMIT, async { tokio::join!(first, other) }).await?;
        for outcome in [a, b, node.call(action, data).await] {
            let error = outcome.unwrap_err();
            assert!(
                error.is::<crate::broker::MissingMutationReply>(),
                "{action}: {error}"
            );
        }
        let entries = node.db.events(Some("backup".into()), 10).await?;
        if action != "backup-verify" {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["outcome"], "unknown");
            let event = &entries[0]["presentation"];
            assert_eq!(
                event["args"]["result"]["key"],
                "server.backup_event.unknown"
            );
            let message = crate::language::Text::from_server(event).unwrap();
            assert_eq!(entries[0]["message"], message.english());
            let ru = message.render(crate::language::resolve("panel", "ru"));
            assert!(ru.contains("сверка") && ru.contains("demo:prod"));
        }
        assert!(
            timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn lost_executor_reply_keeps_the_same_unknown_result_without_resubmitting() -> Result<()> {
    let (_dir, node, listener) = fixture()?;
    node.db
        .save(
            "instance:demo:prod",
            &json!({
                "config":{"project":"demo","instance":"prod","method":"docker"},
                "runtime": Runtime::default()
            }),
        )
        .await?;
    node.sync_instances
        .store(false, std::sync::atomic::Ordering::Release);
    let id = uuid::Uuid::new_v4();
    let request = json!({"request_id":id,"id":"demo:prod","action":"start"});
    let admission = node
        .write_operation("lifecycle", request.clone(), true)
        .await?;
    assert_eq!(admission["accepted"], true);
    let (stream, task) = timeout(LIMIT, packet(&listener)).await??;
    assert!(matches!(task, Task::Lifecycle { .. }));
    drop(stream);
    let query = json!({"id":id});
    timeout(LIMIT, async {
        while node.project_result(&query).await?["state"] == "running" {
            tokio::task::yield_now().await;
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert_eq!(node.project_result(&query).await?["state"], "unknown");
    let retry = node
        .write_operation("lifecycle", request, true)
        .await
        .unwrap_err();
    assert!(retry.is::<crate::broker::MissingMutationReply>());
    assert_eq!(
        serde_json::to_value(node.tasks.list())?[0]["state"],
        "unknown"
    );
    assert_eq!(
        node.db.events(Some("error".into()), 10).await?[0]["outcome"],
        "unknown"
    );
    assert!(
        timeout(Duration::from_millis(60), listener.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn duplicate_start_observes_one_failure_even_after_disconnect() -> Result<()> {
    let (_dir, node, listener) = fixture()?;
    node.db
        .save(
            "instance:demo:prod",
            &json!({
                "config":{"project":"demo","instance":"prod","method":"docker"},
                "runtime": Runtime::default()
            }),
        )
        .await?;
    node.sync_instances
        .store(false, std::sync::atomic::Ordering::Release);
    let request = json!({"request_id":uuid::Uuid::new_v4(),"id":"demo:prod","action":"start"});
    let worker = {
        let node = node.clone();
        let request = request.clone();
        tokio::spawn(async move { node.call("lifecycle", request).await })
    };
    let (client, task) = timeout(LIMIT, packet(&listener)).await??;
    assert!(matches!(
        task,
        Task::Lifecycle {
            action: crate::deploy::Change::Start,
            ..
        }
    ));
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let replay = node.call("lifecycle", request.clone());
    tokio::pin!(replay);
    tokio::select! {
        biased;
        result = &mut replay => panic!("duplicate completed before broker: {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(40)) => (),
    }
    reply(
        client,
        json!({"error":"start failed","code":"unknown_operation"}),
    )
    .await?;
    for error in [
        timeout(LIMIT, replay).await?.unwrap_err(),
        node.call("lifecycle", request).await.unwrap_err(),
    ] {
        assert_eq!(error.to_string(), "start failed");
        assert_eq!(crate::problem::code(&error), "unknown_operation");
    }
    assert_eq!(node.db.events(Some("error".into()), 10).await?.len(), 1);
    let tasks = serde_json::to_value(node.tasks.list())?;
    assert_eq!(tasks.as_array().unwrap().len(), 1);
    assert_eq!(tasks[0]["state"], "failed");
    Ok(())
}

#[tokio::test]
async fn disconnect_during_reservation_does_not_strand_the_row() -> Result<()> {
    let (_dir, node, _listener) = fixture()?;
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let db = node.db.clone();
    let blocker = tokio::spawn(async move {
        db.run(move |_| {
            let _ = entered.send(());
            blocked.recv_timeout(LIMIT)?;
            Ok(())
        })
        .await
    });
    waiting.await?;
    let request = json!({"request_id":uuid::Uuid::new_v4(),"minutes":5});
    // Drop the HTTP future after its very first poll while SQLite is busy.
    tokio::select! {
        biased;
        result = node.call("save-storage",request.clone()) => panic!("unexpected early result: {result:?}"),
        _ = std::future::ready(()) => (),
    }
    release.send(())?;
    blocker.await??;
    timeout(LIMIT, async {
        while node.db.load::<u32>("flush").await?.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert_eq!(node.call("save-storage", request).await?, true);
    assert_eq!(node.db.events(Some("service".into()), 10).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn unclaimed_null_rows_never_replay_or_wait_for_a_missing_worker() -> Result<()> {
    let (_dir, node, _listener) = fixture()?;
    for ts in [now(), now() - 86400] {
        let id = uuid::Uuid::new_v4().to_string();
        let request = json!({"request_id":id,"minutes":5});
        let hash = crate::util::digest(serde_json::to_vec(&("save-storage", &request))?);
        node.db
            .run(move |c| {
                c.execute(
                    "INSERT INTO operations(id,ts,fingerprint) VALUES(?,?,?)",
                    rusqlite::params![id, ts, hash],
                )?;
                Ok(())
            })
            .await?;
        let error = timeout(LIMIT, node.call("save-storage", request))
            .await?
            .unwrap_err();
        assert!(error.is::<crate::broker::MissingMutationReply>());
        assert!(error.to_string().contains("status of the submitted job"));
        assert_eq!(crate::problem::code(&error), "task_pending");
    }
    assert!(node.db.load::<u32>("flush").await?.is_none());
    Ok(())
}

async fn response(request: reqwest::RequestBuilder) -> Result<Value> {
    Ok(request.send().await?.error_for_status()?.json().await?)
}

#[tokio::test]
async fn ui_project_receipt_precedes_broker_reply_and_survives_replay() -> Result<()> {
    let (_dir, node, listener) = fixture()?;
    let mut item = json!({
        "config":{"project":"demo","instance":"prod","method":"docker","port":8080,
                  "source":"arivo-test:local","env":{"TOKEN":"private-fixture-value"}},
        "runtime": Runtime::default()
    });
    node.db.save("instance:demo:prod", &item).await?;
    node.sync_instances
        .store(false, std::sync::atomic::Ordering::Release);

    // Exercise the HTTP admission header and the authenticated result route.
    // Only the executor is mocked, and its reply stays blocked until we see
    // both the receipt and a durable running state.
    let http = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = http.local_addr()?;
    let router = crate::api::router(node.clone(), addr, None, false, None, None).await?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(http, router).await;
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    let origin = format!("http://{addr}");
    let post = |path: &str| {
        client
            .post(format!("{origin}/api/v1/{path}"))
            .header("Origin", origin.as_str())
            .header("X-Arivo", "1")
    };
    let code = crate::auth::issue(&node.db, false).await?;
    let setup = response(post("auth/begin").json(&json!({"code":code,"name":"owner"}))).await?;
    let auth = response(post("auth/activate").json(&json!({
        "ticket":setup["ticket"],"method":"password","password":uuid::Uuid::new_v4()
    })))
    .await?;
    let token = text(&auth, "token")?;
    let call = |op: &str, data: &Value| {
        post(&format!("nodes/local/{op}"))
            .bearer_auth(token)
            .json(data)
    };
    let submit = |op: &str, data: &Value| call(op, data).header("X-Arivo-Task", "1");
    let id = uuid::Uuid::new_v4();
    let query = json!({"id":id});
    let revision =
        serde_json::from_value::<crate::deploy::Deployment>(item.clone())?.config_version();
    let bind = json!({"request_id":id,"id":"demo:prod","domains":["demo.test"],"expected_config":revision});
    assert_eq!(
        timeout(LIMIT, response(submit("bind-domains", &bind))).await??,
        json!({"accepted":true,"request_id":id})
    );
    let (client, task) = timeout(LIMIT, packet(&listener)).await??;
    assert!(matches!(task, Task::Bind { .. }));
    assert_eq!(
        response(call("project-result", &query)).await?,
        json!({"state":"running"})
    );
    item["config"]["domains"] = bind["domains"].clone();
    reply(client, json!({"data":item})).await?;
    let result = timeout(LIMIT, async {
        loop {
            let status = response(call("project-result", &query)).await?;
            if status["state"] != "running" {
                return Ok::<_, anyhow::Error>(status);
            }
            tokio::task::yield_now().await;
        }
    })
    .await??;
    assert_eq!(result["state"], "done");
    assert_eq!(result["result"]["domains"], bind["domains"]);
    assert!(!result.to_string().contains("private-fixture-value"));
    assert_eq!(
        timeout(LIMIT, response(submit("bind-domains", &bind))).await??,
        result["result"]
    );
    assert_eq!(
        post("nodes/local/project-result")
            .json(&query)
            .send()
            .await?
            .status(),
        reqwest::StatusCode::UNAUTHORIZED
    );

    let id = uuid::Uuid::new_v4();
    let start = json!({"request_id":id,"id":"demo:prod","action":"start"});
    let query = json!({"id":id});
    assert_eq!(
        timeout(LIMIT, response(submit("lifecycle", &start))).await??,
        json!({"accepted":true,"request_id":id})
    );
    let (client, task) = timeout(LIMIT, packet(&listener)).await??;
    assert!(matches!(
        task,
        Task::Lifecycle {
            action: crate::deploy::Change::Start,
            ..
        }
    ));
    assert_eq!(
        response(call("project-result", &query)).await?,
        json!({"state":"running"})
    );
    let duplicate = node.write_operation("lifecycle", start.clone(), true);
    tokio::pin!(duplicate);
    tokio::select! {
        biased;
        result = &mut duplicate => panic!("duplicate bypassed active task: {result:?}"),
        _ = std::future::ready(()) => (),
    }
    reply(client, json!({"error":"start failed"})).await?;
    assert_eq!(
        timeout(LIMIT, duplicate).await?.unwrap_err().to_string(),
        "start failed"
    );
    let failed = json!({"state":"failed","error":"start failed"});
    assert_eq!(response(call("project-result", &query)).await?, failed);
    let reopened = Node::new(node.db.clone(), node.home.as_ref().clone(), None);
    assert_eq!(reopened.project_result(&query).await?, failed);
    assert_eq!(node.tasks.list().len(), 2);
    assert_eq!(node.db.events(Some("domain".into()), 10).await?.len(), 1);
    assert_eq!(node.db.events(Some("error".into()), 10).await?.len(), 1);
    server.abort();
    Ok(())
}

#[tokio::test]
async fn persisted_receipts_expose_only_the_original_public_error_and_valid_message() -> Result<()>
{
    let (dir, node, listener) = fixture()?;
    let submitted = uuid::Uuid::new_v4();
    let raw = uuid::Uuid::new_v4();
    let malformed = uuid::Uuid::new_v4();
    let unconfirmed = uuid::Uuid::new_v4();
    node.db.run(move |db| {
        let shown = json!({"key":"server.deploy.missing","args":{}});
        for (id, fields) in [
            (submitted, json!({"presentation":shown,"code":"unrelated"})),
            (raw, json!({})),
            (malformed, json!({"presentation":{"key":"server.deploy.missing","args":{"other":"private-value"}}})),
            (unconfirmed, json!({"unknown":true,"presentation":shown})),
        ] {
            let mut row = fields;
            row["error"] = json!("Instance not found");
            row["before_send"] = json!(true);
            row["private"] = json!("test-only");
            db.execute("INSERT INTO operations(id,ts,fingerprint,result) VALUES(?,?,?,?)",rusqlite::params![id.to_string(),now(),"ui:example",row.to_string()])?;
        }
        Ok(())
    }).await?;
    drop(node);
    let reopened = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        None,
    );
    for (tag, text) in [
        ("de", "Instanz nicht gefunden"),
        ("en", "Instance not found"),
        ("ru", "Инстанс не найден"),
    ] {
        crate::language::resolve("panel", tag).scope(async {
            let current = reopened.project_result(&json!({"id":submitted})).await?;
            assert_eq!(current, json!({"state":"failed","error":text,"presentation":{"key":"server.deploy.missing","args":{}}}));
            for id in [raw,malformed] {
                assert_eq!(reopened.project_result(&json!({"id":id})).await?,json!({"state":"failed","error":"Instance not found"}));
            }
            assert_eq!(reopened.project_result(&json!({"id":unconfirmed})).await?,json!({"state":"unknown"}));
            Ok::<_,anyhow::Error>(())
        }).await?;
    }
    assert!(reopened.tasks.list().is_empty());
    assert!(
        timeout(Duration::from_millis(60), listener.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn project_results_hide_unrelated_rows_and_never_resubmit_orphans() -> Result<()> {
    let (_dir, node, _listener) = fixture()?;
    let private = uuid::Uuid::new_v4();
    let orphan = uuid::Uuid::new_v4();
    let request = json!({"request_id":orphan,"id":"demo:prod","action":"start"});
    let hash = crate::util::digest(serde_json::to_vec(&("lifecycle", &request))?);
    node.db
        .run(move |c| {
            c.execute(
                "INSERT INTO operations(id,ts,fingerprint,result) VALUES(?,?,?,?)",
                rusqlite::params![
                    private.to_string(),
                    now(),
                    "internal",
                    r#"{"ok":"unrelated"}"#
                ],
            )?;
            c.execute(
                "INSERT INTO operations(id,ts,fingerprint) VALUES(?,?,?)",
                rusqlite::params![orphan.to_string(), now(), format!("ui:{hash}")],
            )?;
            Ok(())
        })
        .await?;
    for id in [private, uuid::Uuid::new_v4()] {
        assert_eq!(
            node.project_result(&json!({"id":id})).await?,
            json!({"state":"missing"})
        );
    }
    assert!(
        node.project_result(&json!({"id":"push:invalid"}))
            .await
            .is_err()
    );
    let query = json!({"id":orphan});
    assert_eq!(
        node.project_result(&query).await?,
        json!({"state":"unknown"})
    );
    let replay = node.write_operation("lifecycle", request, true);
    assert_eq!(
        timeout(LIMIT, replay).await?.unwrap_err().to_string(),
        UNKNOWN_RESULT.to_string()
    );
    assert_eq!(
        node.project_result(&query).await?,
        json!({"state":"unknown"})
    );
    assert!(node.tasks.list().is_empty());
    Ok(())
}

#[tokio::test]
async fn a_localized_rejection_reaches_inflight_and_durable_readers_once() -> Result<()> {
    let (_dir, node, listener) = fixture()?;
    let request =
        json!({"request_id":uuid::Uuid::new_v4(),"target":"demo:prod","confirmation":"test-key"});
    let call = |tag: &'static str| {
        let request = request.clone();
        let node = node.clone();
        crate::language::resolve("panel", tag).scope(async move {
            let error = node.call("route-firewall", request).await.unwrap_err();
            crate::problem::payload(&error, 400)
        })
    };
    let first = call("en");
    tokio::pin!(first);
    let (client, command) = tokio::select! {
        result = &mut first => panic!("missing command: {result:?}"),
        packet = timeout(LIMIT, packet(&listener)) => packet??,
    };
    assert!(matches!(command, Task::RouteFirewall { .. }));
    let second = call("de");
    tokio::pin!(second);
    tokio::select! {
        biased;
        result = &mut second => panic!("duplicate completed early: {result:?}"),
        _ = std::future::ready(()) => (),
    }
    let body = crate::problem::payload(&crate::language::Msg("server.api.denied").into(), 360);
    reply(client, body.clone()).await?;
    let (one, two) = timeout(LIMIT, async { tokio::join!(first, second) }).await?;
    assert_eq!(one, body);
    assert_eq!(
        two["error"],
        "Sie haben keinen Zugriff auf diesen Vorgang oder dieses Ziel"
    );
    assert_eq!(two["presentation"], body["presentation"]);
    let reopened = Node::new(node.db.clone(), node.home.as_ref().clone(), None);
    let replay = crate::language::resolve("panel", "ru")
        .scope(async {
            let err = reopened
                .call("route-firewall", request.clone())
                .await
                .unwrap_err();
            crate::problem::payload(&err, 400)
        })
        .await;
    assert_eq!(replay["error"], "Нет доступа к этой операции или цели");
    assert_eq!(replay["presentation"], body["presentation"]);
    assert_eq!(node.db.events(Some("error".into()), 10).await?.len(), 1);
    assert!(
        timeout(Duration::from_millis(60), listener.accept())
            .await
            .is_err()
    );
    Ok(())
}
