//! Only in-memory SQLite and a controlled Unix socket. No host service calls.
use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    time::{sleep, timeout},
};

pub(crate) async fn fixture() -> Result<(tempfile::TempDir, Web, UnixListener)> {
    fixture_with_store(Store::open(std::path::Path::new(":memory:"))?).await
}
async fn fixture_with_store(db: Store) -> Result<(tempfile::TempDir, Web, UnixListener)> {
    let dir = tempfile::tempdir()?;
    let addr = dir.path().join("mock.sock");
    let listener = UnixListener::bind(&addr)?;
    let node = crate::node::Node::new(db.clone(), dir.path().to_owned(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listen = "127.0.0.1:0".parse()?;
    let mut web = Web {
        listen,
        access: crate::access::Access::new(&node, listen, None, false, None, None).await?,
        rollout: crate::rollout::Rollout::new(node.clone(), fleet.clone()),
        auth: crate::auth::Auth::new(db.clone()),
        node,
        fleet,
        placements: Default::default(),
        notify: Default::default(),
        connections: Arc::new(Semaphore::new(1)),
        streams: Arc::new(Semaphore::new(1)),
        transition: tokio::sync::watch::channel(None).0,
        control: Default::default(),
        maintenance: Default::default(),
    };
    web.node.broker = crate::broker::Client(Some(addr));
    web.node
        .metrics
        .inventory_version
        .store(1, std::sync::atomic::Ordering::Release);
    for project in ["first", "second", "third"] {
        web.node
            .services
            .all
            .write()
            .await
            .push(crate::services::Service {
                id: format!("docker:{project}"),
                kind: "docker".into(),
                name: project.into(),
                description: String::new(),
                state: "running".into(),
                autostart: String::new(),
                stack: String::new(),
                running: true,
                managed_by: Some(format!("{project}:prod")),
                policy: Default::default(),
                group: Default::default(),
            });
        db.save(&format!("instance:{project}:prod"),&json!({
            "config":{"project":project,"instance":"prod","service":"web","method":"compose","source":"compose.yaml"},
            "runtime":{"release":"a".repeat(32),"lineage":"b".repeat(32),"running":true,"targets":[format!("docker:{project}")],"revision":"","changed":1}
        })).await?;
    }
    Ok((dir, web, listener))
}
async fn queue(s: &Web, project: &str, due: i64, window: u16) -> Result<Job> {
    queue_backup(s, project, due, window, false).await
}
async fn queue_backup(s: &Web, project: &str, due: i64, window: u16, verify: bool) -> Result<Job> {
    let job = Job {
        id: Uuid::new_v4().to_string(),
        title: project.into(),
        action: "backup".into(),
        backup: Some(crate::backups::Approval {
            destination: "d".repeat(64),
            release: "b".repeat(32),
            lineage: "b".repeat(32),
            running: true,
        }),
        targets: vec!["local".into()],
        instance: format!("{project}:prod"),
        zone: "UTC".into(),
        cron: "0 3 * * *".into(),
        next: vec![due, due + 86400, due + 2 * 86400],
        window_minutes: Some(window),
        notify: true,
        verify,
        ..Job::default()
    };
    validate(s, &job).await?;
    s.node.db.save(&job.key(), &job).await?;
    assert_eq!(
        start(s, &job.id, now(), false, None).await?["state"],
        "running"
    );
    Ok(job)
}
async fn complete(s: &Web, job: &Job) -> Result<Job> {
    timeout(Duration::from_secs(8), async {
        loop {
            let current = s.node.db.load::<Job>(&job.key()).await?.context("no job")?;
            if current.running.is_none() {
                return Ok::<_, anyhow::Error>(current);
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await?
}
async fn next(listener: &UnixListener, project: &str) -> Result<UnixStream> {
    let mut indexed = false;
    let (client, cmd) = loop {
        let (mut client, _) = timeout(Duration::from_secs(4), listener.accept()).await??;
        let cmd: Value = serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
        if cmd["op"] != "deployment_index" {
            break (client, cmd);
        }
        assert!(
            !indexed,
            "a single refresh is enough for the previous backup"
        );
        indexed = true;
        result(client, json!({"data":{}})).await?;
    };
    assert_eq!(cmd["op"], "backup");
    assert_eq!(cmd["action"], "backup-create");
    assert_eq!(cmd["protect_index"], true);
    assert_eq!(cmd["data"]["id"], format!("{project}:prod"));
    assert_eq!(cmd["data"]["release"], "a".repeat(32));
    assert_eq!(cmd["data"]["lineage"], "b".repeat(32));
    assert_eq!(cmd["data"]["destination"], "d".repeat(64));
    assert_eq!(cmd["data"]["running"], true);
    assert!(
        cmd["data"]["start_before"]
            .as_i64()
            .is_some_and(|ts| ts >= now())
    );
    Ok(client)
}
async fn result(mut client: UnixStream, data: Value) -> Result<()> {
    let payload = serde_json::to_vec(&data)?;
    client.write_u32(payload.len() as u32).await?;
    client.write_all(&payload).await?;
    Ok(())
}

#[tokio::test]
async fn backup_status_from_pre_protection_broker_is_read_only() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let read = crate::backups::call(&s.node, "backup-status", json!({}));
    let legacy = async {
        let (mut client, _) = socket.accept().await?;
        let cmd: Value = serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
        assert_eq!(cmd["action"], "backup-status");
        assert!(cmd.get("protect_index").is_none());
        result(
            client,
            json!({"data":{"installed":true, "backup_protocol":2,
            "data_verification":true, "destination":"a".repeat(64),
            "items":[{"id":"first:prod", "checked":42}]}}),
        )
        .await
    };
    let (view, ()) = timeout(Duration::from_secs(3), async {
        tokio::try_join!(read, legacy)
    })
    .await??;
    assert!(view.get("backup_protocol").is_none() && view.get("destination").is_none());
    assert_eq!(view["items"][0]["checked"], 0);
    assert_eq!(view["items"][0]["recheck"], true);
    Ok(())
}

#[tokio::test]
async fn backup_operations_serialize_with_manifest_import_but_never_queue_another_write()
-> Result<()> {
    for action in ["backup-refresh", "backup-verify", "backup-create"] {
        let (_dir, s, socket) = fixture().await?;
        // Simulate the pending index refresh after a live backup readdressed a service.
        s.node
            .sync_instances
            .store(true, std::sync::atomic::Ordering::Release);
        // Poll the sender until the entire request is on the wire. The
        // server may accept a socket before the writer is polled again.
        let incoming = || async {
            let (mut client, _) = socket.accept().await?;
            let payload: Value =
                serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
            Ok::<_, anyhow::Error>((client, payload))
        };
        let import = s.node.deployments();
        tokio::pin!(import);
        let (original, request) = tokio::select! {
            _=&mut import=>panic!("expected inventory before action"),
            packet=timeout(Duration::from_secs(3),incoming())=>packet??,
        };
        assert_eq!(request["op"], "deployment_index");
        let mut data = json!({"id":"first:prod","running":true});
        if action == "backup-verify" {
            data["snapshot"] = json!("f".repeat(64));
        }
        let operation = crate::backups::call(&s.node, action, data);
        tokio::pin!(operation);
        tokio::select! {
            res=&mut operation=>panic!("action completed during inventory: {res:?}"),
            _=socket.accept()=>panic!("backup competed with the read-only inventory"),
            _=sleep(Duration::from_millis(45))=>{}
        }
        result(original, json!({"data":{}})).await?;
        timeout(Duration::from_secs(3), import).await??;
        let (command, request) = tokio::select! {
            res=&mut operation=>panic!("expected executor command after import: {res:?}"),
            packet=timeout(Duration::from_secs(3),incoming())=>packet??,
        };
        assert_eq!(request["action"], action);
        assert_eq!(request["protect_index"], true);
        assert!(s.node.jobs.try_acquire().is_err());
        let next = crate::backups::call(
            &s.node,
            "backup-create",
            json!({"id":"first:prod","start_before":now()+60}),
        );
        let error = timeout(Duration::from_secs(1), next).await?.unwrap_err();
        assert_eq!(error.to_string(), "Узел занят");
        let receipt = match action {
            "backup-create" => json!({"id":"first:prod","snapshot":"f".repeat(64)}),
            "backup-verify" => {
                json!({"item":{"id":"first:prod","snapshot":"f".repeat(64),"checked":now()},"result":{"data_verified":true}})
            }
            _ => json!({"accepted":true}),
        };
        result(command, json!({"data":receipt})).await?;
        assert_eq!(timeout(Duration::from_secs(3), operation).await??, receipt);
        assert!(s.node.jobs.try_acquire().is_ok());
        assert!(
            timeout(Duration::from_millis(50), socket.accept())
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn first_project_read_after_copy_uses_new_addresses_or_pending_publication() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let id = "first:prod";
    let mut actual = s
        .node
        .db
        .load::<crate::deploy::Deployment>("instance:first:prod")
        .await?
        .unwrap();
    for pending in [false, true] {
        actual.runtime.endpoint = Some("172.18.0.17:8080".into());
        actual
            .runtime
            .path_targets
            .insert("/api".into(), "172.18.0.19:9000".into());
        actual.runtime.publication_pending = pending;
        if pending {
            actual.runtime.recovery = "publication".into();
        }
        let fingerprint = actual.fingerprint()?;
        let broker = async {
            for expected in ["backup", "deployment_index", "read_deployment"] {
                let (mut client, _) = socket.accept().await?;
                let request: Value =
                    serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
                assert_eq!(request["op"], expected);
                let response = match expected {
                    "backup" if pending => json!({"error":"Сверьте публикацию"}),
                    "backup" => json!({"data":{"id":id,"snapshot":"1".repeat(64)}}),
                    "deployment_index" => json!({"data":{(id):fingerprint}}),
                    _ => {
                        assert_eq!(request["id"], id);
                        assert_eq!(request["fingerprint"], fingerprint);
                        json!({"data":actual})
                    }
                };
                result(client, response).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let client = async {
            let reply =
                crate::backups::call(&s.node, "backup-create", json!({"id":id,"running":true}))
                    .await;
            assert_eq!(reply.is_err(), pending);
            let rows = s.node.project_call("projects", json!({})).await?;
            let runtime = &rows
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .unwrap()["runtime"];
            assert_eq!(runtime["endpoint"], "172.18.0.17:8080");
            assert_eq!(runtime["path_targets"]["/api"], "172.18.0.19:9000");
            assert_eq!(runtime["publication_pending"] == true, pending);
            Ok::<_, anyhow::Error>(())
        };
        timeout(Duration::from_secs(5), async {
            tokio::try_join!(broker, client)
        })
        .await??;
    }
    Ok(())
}

#[tokio::test]
async fn backup_window_skips_stale_slot_and_preserves_a_future_run() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let old = queue(&s, "first", now() - 9 * 3600, 5).await?;
    let finished = complete(&s, &old).await?;
    assert_eq!(finished.last["state"], "skipped");
    assert!(finished.next[0] > now() && finished.skipped == 1);
    assert_eq!(finished.last["targets"][0]["message"], WINDOW_END);
    let active = queue(&s, "second", now() - 75, 5).await?;
    result(
        next(&socket, "second").await?,
        json!({"data":{"id":"second:prod","snapshot":"b".repeat(64)}}),
    )
    .await?;
    assert_eq!(complete(&s, &active).await?.last["state"], "done");
    assert!(
        timeout(Duration::from_millis(80), socket.accept())
            .await
            .is_err()
    );
    let mut too_long = old;
    too_long.window_minutes = Some(61);
    assert!(validate(&s, &too_long).await.is_err());
    Ok(())
}

#[tokio::test]
async fn backups_are_serial_per_node_and_a_queued_timeout_never_reaches_the_executor() -> Result<()>
{
    let (_dir, s, socket) = fixture().await?;
    // The test has no delivery consumers. Inspect the queued notice in SQLite.
    s.node
        .db
        .save(
            "channels",
            &json!({
                "channels":{"webhook":{"enabled":true}},
                "rules":{"local":{"routes":{"urgent":["webhook"]}}}
            }),
        )
        .await?;
    let slot = now();
    let first = queue(&s, "first", slot, 5).await?;
    let busy = next(&socket, "first").await?;
    let second = queue(&s, "second", slot, 5).await?;
    let expired = queue(&s, "third", now() - 59, 1).await?;
    assert_eq!(complete(&s, &expired).await?.last["state"], "skipped");
    assert!(
        timeout(Duration::from_millis(80), socket.accept())
            .await
            .is_err()
    );
    result(
        busy,
        json!({"data":{"id":"first:prod","snapshot":"a".repeat(64)}}),
    )
    .await?;
    let later = next(&socket, "second").await?;
    result(
        later,
        json!({"data":{"id":"second:prod","snapshot":"b".repeat(64)}}),
    )
    .await?;
    for j in [first, second] {
        assert_eq!(complete(&s, &j).await?.last["state"], "done");
    }
    // The durable result is visible before the notification by design.
    let notices = timeout(Duration::from_secs(3), async {
        loop {
            let notices = s
                .node
                .db
                .run(|db| {
                    let mut query = db.prepare(
                        "SELECT message FROM deliveries
                     WHERE node='local' AND channel='webhook' AND state='waiting'",
                    )?;
                    Ok(query
                        .query_map([], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?)
                })
                .await?;
            if !notices.is_empty() {
                return Ok::<_, anyhow::Error>(notices);
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("third:prod") && notices[0].contains(WINDOW_END));
    Ok(())
}

#[tokio::test]
async fn scheduled_verification_keeps_the_known_receipt_after_lost_or_mismatched_results()
-> Result<()> {
    for outcome in [
        "lost",
        "other-hash",
        "other-instance",
        "unchecked",
        "unverified",
        "verified",
    ] {
        let (_dir, s, socket) = fixture().await?;
        s.node
            .db
            .save(
                "channels",
                &json!({
                    "channels":{"webhook":{"enabled":true}},
                    "rules":{"local":{"routes":{"urgent":["webhook"]}}}
                }),
            )
            .await?;
        let job = queue_backup(&s, "first", now(), 5, true).await?;
        let hash = "f".repeat(64);
        result(
            next(&socket, "first").await?,
            json!({"data":{
                "id":"first:prod", "snapshot":hash, "index_pending":true
            }}),
        )
        .await?;
        let (mut client, _) = timeout(Duration::from_secs(3), socket.accept()).await??;
        let cmd: Value = serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
        assert_eq!(cmd["action"], "backup-verify");
        assert_eq!(cmd["data"]["snapshot"], hash);
        assert_eq!(cmd["data"]["id"], "first:prod");
        assert_eq!(cmd["data"]["destination"], "d".repeat(64));
        if outcome == "lost" {
            drop(client);
        } else {
            let mut item = json!({"id":"first:prod", "snapshot":hash, "checked":now()});
            match outcome {
                "other-hash" => item["snapshot"] = json!("c".repeat(64)),
                "other-instance" => item["id"] = json!("other:prod"),
                "unchecked" => item["checked"] = json!(0),
                _ => {}
            }
            result(
                client,
                json!({"data":{"item":item, "result":{"data_verified":outcome!="unverified"}}}),
            )
            .await?;
        }
        let last = complete(&s, &job).await?.last;
        let audit = s.node.db.events(Some("backup".into()), 2).await?;
        assert_eq!(audit.len(), 2);
        assert_eq!(audit[1]["outcome"], "done");
        assert_eq!(
            audit[0]["outcome"],
            if outcome == "verified" {
                "done"
            } else {
                "unknown"
            }
        );
        if outcome == "verified" {
            assert_eq!(last["state"], "done");
            assert_eq!(last["targets"][0]["success"], true);
        } else {
            assert_eq!(last["state"], "unknown", "{outcome}");
            let message = field(&last["targets"][0], "message");
            assert!(message.contains(&hash) && message.contains("только проверку"));
            assert!(!message.contains("создана и проверена"));
            timeout(Duration::from_secs(3), async {
                loop {
                    let notices = s.notify.call(&s.node, "deliveries", json!({})).await?;
                    if let Some(sent) = notices.as_array().and_then(|rows| rows.first()) {
                        assert_eq!(sent["channel"], "webhook");
                        assert!(field(sent, "message").contains(message));
                        break Ok::<_, anyhow::Error>(());
                    }
                    sleep(Duration::from_millis(10)).await;
                }
            })
            .await??;
        }
        assert!(
            timeout(Duration::from_millis(75), socket.accept())
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn scheduled_backup_preserves_an_unindexed_receipt_without_recapture() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let job = queue(&s, "first", now(), 5).await?;
    let hash = "f".repeat(64);
    result(
        next(&socket, "first").await?,
        json!({"data":{
            "id":"first:prod", "snapshot":hash, "index_pending":true
        }}),
    )
    .await?;
    let state = complete(&s, &job).await?;
    assert_eq!(state.last["state"], "done");
    let message = field(&state.last["targets"][0], "message");
    assert!(message.contains(&hash) && message.contains("сверки индекса"));
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn scheduled_capture_requires_a_matching_receipt_even_without_verification() -> Result<()> {
    for data in [
        json!({}),
        json!({"id":"first:prod","snapshot":"invalid"}),
        json!({"id":"second:prod","snapshot":"b".repeat(64)}),
    ] {
        let (_dir, s, socket) = fixture().await?;
        let job = queue(&s, "first", now(), 5).await?;
        assert!(!job.verify);
        result(next(&socket, "first").await?, json!({"data":data})).await?;
        let completed = complete(&s, &job).await?;
        assert_eq!(completed.last["state"], "unknown");
        assert_eq!(completed.last["targets"][0]["success"], false);
        assert!(
            timeout(Duration::from_millis(100), socket.accept())
                .await
                .is_err()
        );
        for kind in ["backup", "schedule"] {
            let rows = s.node.db.events(Some(kind.into()), 10).await?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["outcome"], "unknown");
        }
    }
    Ok(())
}

#[tokio::test]
async fn backup_missing_reply_is_unknown_for_schedule_and_audit() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let job = queue(&s, "first", now(), 5).await?;
    result(next(&socket, "first").await?, json!({})).await?;
    let state = complete(&s, &job).await?;
    assert_eq!(state.last["state"], "unknown");
    assert!(field(&state.last["targets"][0], "message").contains("сверьте последний снимок"));
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    for kind in ["backup", "schedule"] {
        let rows = s.node.db.events(Some(kind.into()), 10).await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["outcome"], "unknown");
    }
    Ok(())
}

#[tokio::test]
async fn audit_or_final_save_failure_cannot_repeat_a_backup_or_stick_running() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let job = queue(&s, "first", now(), 5).await?;
    let client = next(&socket, "first").await?;
    s.node
        .db
        .run(|db| {
            db.execute_batch(
                "CREATE TEMP TRIGGER fail_status BEFORE UPDATE ON kv WHEN OLD.k LIKE 'job:%'
            AND NEW.v LIKE '%\"running\":null%' BEGIN SELECT RAISE(FAIL,'blocked'); END;
            CREATE TEMP TRIGGER fail_audit BEFORE INSERT ON events WHEN NEW.kind='schedule'
            BEGIN SELECT RAISE(FAIL,'audit'); END;",
            )?;
            Ok(())
        })
        .await?;
    result(
        client,
        json!({"data":{"id":"first:prod","snapshot":"a".repeat(64)}}),
    )
    .await?;
    sleep(Duration::from_millis(200)).await;
    assert!(
        s.node
            .db
            .load::<Job>(&job.key())
            .await?
            .unwrap()
            .running
            .is_some()
    );
    s.node
        .db
        .run(|db| {
            db.execute_batch("DROP TRIGGER fail_status")?;
            Ok(())
        })
        .await?;
    assert_eq!(complete(&s, &job).await?.last["state"], "done");
    assert!(
        timeout(Duration::from_millis(150), socket.accept())
            .await
            .is_err()
    );
    assert!(
        s.node
            .db
            .events(Some("schedule".into()), 20)
            .await?
            .is_empty()
    );
    assert_eq!(
        start(&s, &job.id, now(), true, None).await?["state"],
        "running"
    );
    result(
        next(&socket, "first").await?,
        json!({"error":"Связь с агентом потеряна"}),
    )
    .await?;
    assert_eq!(complete(&s, &job).await?.last["state"], "unknown");
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn paused_jobs_do_not_leave_the_queue_and_only_an_admission_failure_is_retried() -> Result<()>
{
    let (_dir, s, socket) = fixture().await?;
    let first = queue(&s, "first", now(), 5).await?;
    let busy = next(&socket, "first").await?;
    let second = queue(&s, "second", now(), 5).await?;
    manage(&s, "job-pause", json!({"id":second.id,"paused":true})).await?;
    result(
        busy,
        json!({"error":"Уже выполняется операция над проектом"}),
    )
    .await?;
    result(
        next(&socket, "first").await?,
        json!({"data":{"id":"first:prod","snapshot":"a".repeat(64)}}),
    )
    .await?;
    assert_eq!(complete(&s, &first).await?.last["state"], "done");
    let skipped = complete(&s, &second).await?;
    assert_eq!(skipped.last["state"], "skipped");
    assert_eq!(skipped.last["targets"][0]["message"], PAUSED);
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    let last = queue(&s, "third", now(), 5).await?;
    drop(next(&socket, "third").await?);
    let unknown = complete(&s, &last).await?;
    assert_eq!(unknown.last["state"], "unknown");
    assert!(field(&unknown.last["targets"][0], "message").contains("сверьте последний снимок"));
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn migrated_jobs_accept_revision_zero_only_once_and_never_clear_pause_on_edit() -> Result<()>
{
    let (_dir, s, socket) = fixture().await?;
    let responder = tokio::spawn(async move {
        while let Ok((mut client, _)) = socket.accept().await {
            let len = client.read_u32().await.unwrap();
            let mut bytes = vec![0; len as usize];
            client.read_exact(&mut bytes).await.unwrap();
            let request: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(request["action"], "backup-status");
            result(
                client,
                json!({"data":{"installed":true,"data_verification":true,"backup_protocol":2,"index_protection":true,
                "destination":"d".repeat(64)}}),
            )
            .await
            .unwrap();
        }
    });
    let id = Uuid::new_v4();
    let raw = json!({"id":id,"title":"Night","action":"backup","targets":["local"],
        "instance":"first:prod","zone":"UTC","cron":"0 3 * * *","paused":true});
    s.node.db.save(&format!("job:{id}"), &raw).await?;
    let mut stale = raw.clone();
    stale["paused"] = json!(false);
    assert!(manage(&s, "job-save", json!({"job":stale})).await.is_err());
    stale["revision"] = json!(0);
    assert!(manage(&s, "job-save", json!({"job":stale})).await.is_err());
    assert!(
        manage(&s, "job-run", json!({"id":id,"revision":0}))
            .await
            .is_err()
    );
    stale["backup"] = json!({"release":"a".repeat(32),"destination":"d".repeat(64),"running":true});
    assert!(manage(&s, "job-save", json!({"job":stale})).await.is_err());
    stale["backup"]["lineage"] = json!("b".repeat(32));
    for (field, wrong) in [
        ("release", json!("b".repeat(32))),
        ("lineage", json!("e".repeat(32))),
        ("destination", json!("e".repeat(64))),
        ("running", json!(false)),
    ] {
        let mut changed = stale.clone();
        changed["backup"][field] = wrong;
        assert!(
            manage(&s, "job-save", json!({"job":changed}))
                .await
                .is_err()
        );
    }
    let renamed = manage(&s, "job-save", json!({"job":stale})).await?;
    assert_eq!(renamed["revision"], 1);
    assert!(renamed["paused"] == true);
    assert!(manage(&s, "job-save", json!({"job":stale})).await.is_err());
    for operation in ["job-run", "job-pause", "job-delete"] {
        assert!(
            manage(&s, operation, json!({"id":id,"paused":false,"revision":0}))
                .await
                .is_err()
        );
    }
    manage(
        &s,
        "job-pause",
        json!({"id":id,"paused":false,"revision":1}),
    )
    .await?;
    let current = s.node.db.load::<Job>(&format!("job:{id}")).await?.unwrap();
    assert!(!current.paused && current.next[0] > now() && current.revision == 2);
    responder.abort();
    Ok(())
}

#[tokio::test]
async fn active_legacy_backup_cannot_dispatch_until_the_owner_confirms_the_target() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let id = Uuid::new_v4();
    let key = format!("job:{id}");
    let at = now();
    let old = json!({"id":id,"title":"Night","action":"backup","targets":["local"],
        "instance":"first:prod","zone":"UTC","cron":"0 3 * * *","next":[at]});
    s.node.db.save(&key, &old).await?;
    let job: Job = serde_json::from_value(old)?;
    start(&s, &job.id, at, false, None).await?;
    let ended = complete(&s, &job).await?;
    assert_eq!(ended.last["state"], "failed");
    assert_eq!(ended.last["targets"][0]["message"], UNREVIEWED);
    assert!(ended.next[0] > at && ended.backup.is_none());
    // Older clients may omit revision. Reading, pausing and removing remain
    // possible, but neither a manual run nor a resume may infer consent.
    let command = json!({"id":id});
    assert_eq!(
        manage(&s, "job-run", command.clone())
            .await
            .unwrap_err()
            .to_string(),
        UNREVIEWED
    );
    manage(&s, "job-pause", json!({"id":id,"paused":true})).await?;
    assert_eq!(
        manage(&s, "job-pause", json!({"id":id,"paused":false}))
            .await
            .unwrap_err()
            .to_string(),
        UNREVIEWED
    );
    let stored = s.node.db.load::<Job>(&key).await?.unwrap();
    assert!(stored.paused && stored.backup.is_none());
    manage(&s, "job-delete", command).await?;
    assert!(s.node.db.load::<Job>(&key).await?.is_none());
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn retention_newest_due_window_survives_a_missed_day() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    s.node
        .db
        .save(
            "channels",
            &json!({
                "channels":{"webhook":{"enabled":true}},
                "rules":{"local":{"routes":{"urgent":["webhook"]}}}
            }),
        )
        .await?;
    let at = now() / 60 * 60;
    let due = at - 60;
    let clock = jiff::Timestamp::from_second(due)?.to_zoned(jiff::tz::TimeZone::UTC);
    let cron = format!("{} {} * * *", clock.minute(), clock.hour());
    let old = due - 2 * 86400;
    let job = Job {
        id: Uuid::new_v4().to_string(),
        title: "Night".into(),
        action: "backup".into(),
        targets: vec!["local".into()],
        instance: "first:prod".into(),
        cron: cron.clone(),
        zone: "UTC".into(),
        backup: Some(crate::backups::Approval {
            destination: "d".repeat(64),
            release: "b".repeat(32),
            lineage: "b".repeat(32),
            running: true,
        }),
        next: Schedule::parse(&cron, "UTC")?.next(old - 60)?,
        notify: true,
        ..Job::default()
    };
    s.node.db.save(&job.key(), &job).await?;
    start(&s, &job.id, at, false, None).await?;
    result(
        next(&socket, "first").await?,
        json!({"data":{"id":"first:prod","snapshot":"a".repeat(64)}}),
    )
    .await?;
    let saved = complete(&s, &job).await?;
    assert_eq!(saved.last["state"], "done");
    assert_eq!(saved.skipped, 2);
    let key = format!("backup-skipped:{}", job.id);
    assert_eq!(s.node.db.load::<i64>(&key).await?, Some(old));
    let message = s
        .node
        .db
        .run(|db| {
            Ok(db.query_row("SELECT message FROM deliveries", [], |row| {
                row.get::<_, String>(0)
            })?)
        })
        .await?;
    assert!(message.contains("пропущено запусков до последнего срока: 2"));
    assert_eq!(saved.next[0], due + 86400);
    assert_eq!(
        start(&s, &job.id, at, false, None).await?["state"],
        "skipped"
    );
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn old_windows_are_counted_without_stealing_todays_upcoming_or_closed_slot() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let at = now() / 60 * 60;
    for (delta, missed, offset) in [(-60, 2, 0), (300, 3, 86400)] {
        let due = at - delta;
        let clock = jiff::Timestamp::from_second(due)?.to_zoned(jiff::tz::TimeZone::UTC);
        let cron = format!("{} {} * * *", clock.minute(), clock.hour());
        let job = Job {
            id: Uuid::new_v4().to_string(),
            title: "Night".into(),
            action: "backup".into(),
            targets: vec!["local".into()],
            instance: "first:prod".into(),
            cron: cron.clone(),
            zone: "UTC".into(),
            backup: Some(crate::backups::Approval {
                destination: "d".repeat(64),
                release: "b".repeat(32),
                lineage: "b".repeat(32),
                running: true,
            }),
            next: Schedule::parse(&cron, "UTC")?.next(due - 2 * 86400 - 60)?,
            ..Job::default()
        };
        s.node.db.save(&job.key(), &job).await?;
        start(&s, &job.id, at, false, None).await?;
        let saved = complete(&s, &job).await?;
        assert_eq!(saved.last["state"], "skipped");
        assert_eq!(saved.skipped, missed);
        assert_eq!(saved.next[0], due + offset);
        assert!(
            timeout(Duration::from_millis(100), socket.accept())
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn removing_a_backup_target_cannot_be_undone_by_an_inflight_edit_or_claim() -> Result<()> {
    let (_dir, s, _) = fixture().await?;
    let db = &s.node.db;
    let mut stale = Job {
        id: Uuid::new_v4().to_string(),
        action: "backup".into(),
        targets: vec!["local".into()],
        instance: "first:prod".into(),
        revision: 1,
        backup: Some(crate::backups::Approval {
            destination: "d".repeat(64),
            release: "a".repeat(32),
            lineage: "b".repeat(32),
            running: true,
        }),
        ..Default::default()
    };
    stale.save(db, None).await?;
    db.run(|db| {
        let tx = db.transaction()?;
        crate::backups::detach_jobs(&tx, "local", "first:prod", &"b".repeat(32))?;
        tx.execute("DELETE FROM kv WHERE k='instance:first:prod'", [])?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    stale.running = Some(Uuid::new_v4());
    assert!(stale.save(db, Some(1)).await.is_err());
    stale.running = None;
    stale.revision += 1;
    assert!(stale.save(db, Some(1)).await.is_err());
    let current = db.load::<Job>(&stale.key()).await?.unwrap();
    assert!(current.paused && current.backup.is_none() && current.running.is_none());
    assert_eq!(current.revision, 2);
    stale.id = Uuid::new_v4().to_string();
    assert!(stale.save(db, None).await.is_err());
    assert!(db.load::<Job>(&stale.key()).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn daily_release_retries_only_the_busy_destination() -> Result<()> {
    for backlog in [63, 64] {
        let home = tempfile::tempdir()?;
        let path = home.path().join("panel.db");
        let db = Store::open(&path)?;
        db.save(
            "channels",
            &json!({
                "channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
                "rules":{"local":{"routes":{"updates":["mail","webhook"]}}}
            }),
        )
        .await?;
        db.run(move |db| {
            for _ in 0..backlog {
                db.execute(
                    "INSERT INTO deliveries(ts,channel,node,message,state,due,tries)
                    VALUES(1,'webhook','local','old','waiting',1,0)",
                    [],
                )?;
            }
            Ok(())
        })
        .await?;
        drop(db);
        for (i, version) in ["99.0.1", "99.0.1", "99.0.1", "99.0.2"]
            .into_iter()
            .enumerate()
        {
            let (_dir, mut s, socket) = fixture_with_store(Store::open(&path)?).await?;
            s.rollout = crate::rollout::Rollout::new(s.node.clone(), s.fleet.clone());
            let db = &s.node.db;
            let responder = async move {
                for action in ["status", "check", "status"] {
                    let (mut client, _) = socket.accept().await?;
                    let op: Value =
                        serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
                    assert_eq!(op["op"], "update");
                    assert_eq!(op["action"], action);
                    result(
                        client,
                        json!({"data":{"current":env!("CARGO_PKG_VERSION"),"available":version,
                        "checked":now(),"configured":true,"checked_track":"installed"}}),
                    )
                    .await?;
                }
                Ok::<_, anyhow::Error>(())
            };
            db.save("last-update-check", &(now() - 86500)).await?;
            timeout(Duration::from_secs(5), async {
                tokio::try_join!(responder, tick(&s, now() / 60))
            })
            .await??;
            if i == 0 {
                assert_eq!(
                    db.load::<String>("notified-panel-version").await?.is_some(),
                    backlog == 63
                );
                db.run(|db| {
                    db.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
                    Ok(())
                })
                .await?;
            }
        }
        let db = Store::open(&path)?;
        assert_eq!(db.events(Some("update".into()), 20).await?.len(), 2);
        assert_eq!(
            db.load::<String>("notified-panel-version")
                .await?
                .as_deref(),
            Some("99.0.2")
        );
        db.run(|db| {
            for version in ["99.0.1", "99.0.2"] {
                let counts = db.query_row(
                    "SELECT count(*),count(DISTINCT channel) FROM deliveries
                    WHERE instr(message, ?1)>0",
                    [version],
                    |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
                )?;
                assert_eq!(counts, (2, 2));
            }
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn scheduled_inventory_waits_for_ssh_and_rechecks_its_claim() -> Result<()> {
    for outcome in ["ready", "paused", "edited", "expired"] {
        let (_dir, s, socket) = fixture().await?;
        let job = Job {
            id: Uuid::new_v4().to_string(),
            action: "inventory".into(),
            targets: vec!["local".into()],
            running: Some(Uuid::new_v4()),
            boot: Some(s.maintenance.boot),
            revision: 1,
            ..Job::default()
        };
        s.node.db.save(&job.key(), &job).await?;
        let observer = s.node.clone();
        let ssh = tokio::spawn(async move {
            observer
                .call(
                    "ssh-protection-sample",
                    json!({"since":now()-600,"journal":true}),
                )
                .await
        });
        let (mut client, _) = timeout(Duration::from_secs(3), socket.accept()).await??;
        let packet: Value =
            serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
        assert_eq!(packet["action"], "ssh-protection-sample");
        let manual = scan(&s, "local", "inventory", false).await.unwrap_err();
        assert!(manual.to_string().contains("Уже выполняется проверка"));
        let slot = scan_slot(&s, "local").await;
        let until = tokio::time::Instant::now()
            + if outcome == "expired" {
                Duration::ZERO
            } else {
                Duration::from_secs(300)
            };
        let work = scheduled_scan(&s, &job, "local", "inventory", until);
        tokio::pin!(work);
        if outcome == "expired" {
            assert!(
                timeout(Duration::from_secs(1), &mut work)
                    .await?
                    .unwrap_err()
                    .is::<SkippedScan>()
            );
        } else {
            // Poll until the job holds the node's scan slot, while the
            // independent SSH reader still holds its shared check permit.
            tokio::select! {
                biased;
                early = &mut work => panic!("scan finished behind SSH: {early:?}"),
                _ = std::future::ready(()) => {}
            }
            assert_eq!(slot.available_permits(), 0);
            if outcome != "ready" {
                let mut changed = job.clone();
                changed.paused = outcome == "paused";
                changed.revision += u64::from(outcome == "edited");
                s.node.db.save(&job.key(), &changed).await?;
            }
        }
        result(
            client,
            json!({"data":{"at":now(),"journal":[],"partial":false}}),
        )
        .await?;
        timeout(Duration::from_secs(3), ssh).await???;
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let worker = tokio::spawn(async move {
            while let Ok((mut client, _)) = socket.accept().await {
                let packet: Value =
                    serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
                let reply = match field(&packet, "op") {
                    "software" => {
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        json!(crate::software::Scan::default())
                    }
                    "system_units" | "inventory" => json!([]),
                    next => bail!("unexpected command {next}"),
                };
                result(client, json!({"data":reply})).await?;
            }
            Ok::<_, anyhow::Error>(())
        });
        if outcome != "expired" {
            let finished = timeout(Duration::from_secs(3), work).await?;
            if outcome == "ready" {
                finished?;
            } else {
                assert!(finished.unwrap_err().is::<SkippedScan>());
            }
        }
        worker.abort();
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            usize::from(outcome == "ready")
        );
        assert_eq!(s.node.checks.available_permits(), 1);
        assert_eq!(slot.available_permits(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn simultaneous_daily_scans_wait_for_the_node_and_respect_pause() -> Result<()> {
    for pause in [false, true] {
        let (_dir, s, socket) = fixture().await?;
        let db = &s.node.db;
        db.save("check-updates", &false).await?;
        let at = now() / 60 * 60 + 180;
        let cron = format!("{} {} * * *", (at / 60) % 60, (at / 3600) % 24);
        let save = async |action: &str, source: &str| -> Result<Job> {
            let request = json!({"job":{"title":action, "action":action,"targets":["local"],
                "zone":"UTC","cron":cron,"source":source}});
            Ok(serde_json::from_value(
                manage(&s, "job-save", request).await?,
            )?)
        };
        let inventory = save("inventory", "").await?;
        let packages = save("updates", "packages").await?;
        assert_eq!((inventory.next[0], packages.next[0]), (at, at));
        // This is the same semaphore a running manual scan holds. No sleeps
        // or assumptions about which of the two workers gets scheduled first.
        let permit = scan_slot(&s, "local").await.acquire_owned().await?;
        tick(&s, at / 60).await?;
        assert!(scan(&s, "local", "inventory", false).await.is_err());
        if pause {
            manage(&s, "job-pause", json!({"id":inventory.id, "paused":true})).await?;
        }
        let broker = tokio::spawn(async move {
            let mut scans = 0;
            while let Ok((mut client, _)) = socket.accept().await {
                let request: Value =
                    serde_json::from_slice(&crate::broker::read_packet(&mut client).await?)?;
                let reply = match field(&request, "op") {
                    "software" => {
                        scans += 1;
                        json!(crate::software::Scan::default())
                    }
                    "system_units" | "inventory" => json!([]),
                    "update" => json!({"configured":false,"current":env!("CARGO_PKG_VERSION")}),
                    other => bail!("unexpected command {other}"),
                };
                result(client, json!({"data":reply})).await?;
                if scans > 2 {
                    bail!("extra scan")
                }
            }
            Ok::<_, anyhow::Error>(())
        });
        drop(permit);
        let inventory = complete(&s, &inventory).await?;
        let packages = complete(&s, &packages).await?;
        broker.abort();
        assert_eq!(
            inventory.last["state"],
            if pause { "skipped" } else { "done" },
            "{}",
            inventory.last
        );
        assert_eq!(inventory.skipped, u32::from(pause));
        assert_eq!(packages.last["state"], "done", "{}", packages.last);
        assert_eq!(
            (inventory.next[0], packages.next[0]),
            (at + 86400, at + 86400)
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_manual_copy_keeps_its_own_result_and_notifies_once_per_missed_slot() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let db = &s.node.db;
    db.save(
        "channels",
        &json!({
            "channels":{"webhook":{"enabled":true}},
            "rules":{"local":{"routes":{"urgent":["webhook"]}}}
        }),
    )
    .await?;
    let at = now() / 60 * 60;
    let job = Job {
        id: Uuid::new_v4().to_string(),
        title: "Nightly".into(),
        action: "backup".into(),
        backup: Some(crate::backups::Approval {
            destination: "d".repeat(64),
            release: "a".repeat(32),
            lineage: "b".repeat(32),
            running: true,
        }),
        targets: vec!["local".into()],
        instance: "first:prod".into(),
        zone: "UTC".into(),
        next: vec![at],
        cron: format!("{} {} * * *", (at / 60) % 60, (at / 3600) % 24),
        window_minutes: Some(5),
        notify: true,
        ..Job::default()
    };
    validate(&s, &job).await?;
    db.save(&job.key(), &job).await?;
    let run = start(&s, &job.id, at - 1, true, None).await?;
    let held = next(&socket, "first").await?;
    for _ in 0..2 {
        assert_eq!(
            start(&s, &job.id, at, false, None).await?["state"],
            "skipped"
        );
    }
    let busy = db.load::<Job>(&job.key()).await?.unwrap();
    assert_eq!(json!(busy.running), run["id"]);
    assert_eq!(busy.skipped, 1);
    assert_eq!(busy.next[0], at + 86400);
    result(
        held,
        json!({"data":{"id":"first:prod","snapshot":"a".repeat(64)}}),
    )
    .await?;
    let ended = complete(&s, &job).await?;
    assert_eq!(ended.last["state"], "done");
    assert_eq!(ended.skipped, 1);
    let count = db
        .run(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM deliveries WHERE channel='webhook' AND state='waiting'
         AND message LIKE '%Пропуск резервной копии%first:prod%'",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .await?;
    assert_eq!(count, 1);
    Ok(())
}

#[tokio::test]
async fn scheduled_journal_report_does_not_promise_space_before_rotation() -> Result<()> {
    let (_dir, s, server) = fixture().await?;
    let job = Job {
        action: "cleanup".into(),
        ..Default::default()
    };
    let worker = async {
        let (mut client, _) = server.accept().await?;
        let request = crate::broker::read_packet(&mut client).await?;
        assert!(matches!(
            serde_json::from_slice::<crate::broker::Task>(&request)?,
            crate::broker::Task::Cleanup { confirm: None, .. }
        ));
        result(
            client,
            json!({"data":{"journal":true,"count":2,"bytes":42}}),
        )
        .await
    };
    let (message, _) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(one(&s, &job, "local", now() / 60, None, true), worker)
    })
    .await??;
    assert!(message.contains("42 байт") && message.contains("заранее неизвестен"));
    Ok(())
}

#[tokio::test]
async fn retention_recreated_name_does_not_inherit_the_previous_backup_schedule() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    let key = "instance:first:prod";
    let mut app = s.node.db.load::<Value>(key).await?.unwrap();
    s.node.db.delete(key).await?;
    app["runtime"]["release"] = json!("c".repeat(32));
    app["runtime"].as_object_mut().unwrap().remove("lineage");
    app["config"]["source"] = json!("new.yaml");
    s.node.db.save(key, &app).await?;
    let job = queue(&s, "first", now(), 5).await?;
    assert!(
        timeout(Duration::from_millis(150), socket.accept())
            .await
            .is_err()
    );
    let ended = complete(&s, &job).await?;
    assert!(ended.paused && ended.backup.is_none());
    Ok(())
}

#[tokio::test]
async fn target_state_drift_skips_the_backup_before_any_executor_call() -> Result<()> {
    let (_dir, s, socket) = fixture().await?;
    s.node.services.all.write().await[0].running = false;
    let job = queue(&s, "first", now(), 5).await?;
    let ended = complete(&s, &job).await?;
    assert_eq!(ended.last["state"], "failed");
    assert_eq!(
        ended.last["targets"][0]["message"],
        crate::backups::RECONFIRM
    );
    assert!(
        timeout(Duration::from_millis(100), socket.accept())
            .await
            .is_err()
    );
    Ok(())
}
