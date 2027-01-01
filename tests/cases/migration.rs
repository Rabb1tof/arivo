//! Exercise the real transport and placement state machine with separate
//! databases. Only host mutation is replaced by a scripted broker stream.
use super::*;
use crate::util::field;
use crate::{
    broker::{read_packet, write_packet},
    placement::Placements,
};
use std::sync::atomic::AtomicBool;
use tokio::net::UnixStream;

#[derive(Default)]
pub(super) struct Counter {
    pub deployment: std::sync::Mutex<Option<crate::deploy::Deployment>>,
    pub started: AtomicUsize,
    pub committed: AtomicUsize,
    pub resumed: AtomicUsize,
    pub changed: AtomicBool,
    pub old_executor: AtomicBool,
    pub accepted: AtomicUsize,
}

fn shop(instance: &str) -> Result<crate::deploy::Deployment> {
    Ok(serde_json::from_value(json!({
        "config":{"project":"shop","instance":instance,"service":"web","method":"compose","source":"compose.yaml"},
        "runtime":{"release":if instance=="prod"{"a".repeat(32)}else{"b".repeat(32)},
          "targets":["docker:shop-web"],"running":true,"changed":1,"revision":""}
    }))?)
}

async fn answer(sock: &mut UnixStream, body: Value) -> Result<()> {
    write_packet(sock, &serde_json::to_vec(&json!({"data":body}))?).await
}

pub(super) async fn serve(
    mut sock: UnixStream,
    op: String,
    data: Value,
    c: Arc<Counter>,
) -> Result<()> {
    if op == "export" && data["request"]["target"] == "shop:sqlite" {
        return crate::backups::migration::trial::source(&mut sock, data).await;
    }
    if op == "import" && data["source"]["request"]["target"] == "shop:sqlite" {
        return crate::backups::migration::trial::destination(&mut sock, data).await;
    }
    match op.as_str(){
        "source"=>{
            let changed=c.changed.load(O::SeqCst);
            let active=if changed{"f"}else{"e"};
            let running=data["target"]!="shop:stopped" || changed;
            let mut source=json!({
                "request":data,"running":running,"arch":std::env::consts::ARCH,"docker":"27.0.0","compose":"2.30.0","restic":"0.16.4",
                "version":"1.0","service":"web","template":"","vars":["API_KEY"],"domains":["hidden.test"],
                "original_ports":[],"publish":10080,"port":8080,"local_port":0,"health":"/ready",
                "git":true,"registries":1,"volumes":{"data":2097152},"bytes":2097152,"free":999999999u64,
                "databases":1,"release":"a".repeat(32),"identity":active.repeat(64),"stamp":"b".repeat(64),"archive_hash":"c".repeat(64),
                "images":{"web":{"id":format!("sha256:{}","d".repeat(64)),"fetch":"","bytes":2048}}
            });
            if data["target"]=="shop:extended" {
                let database="p".repeat(52);
                source["images"][&database]=source["images"]["web"].clone();
                if !c.old_executor.load(O::SeqCst) {
                    source["long_exports"]=json!(true);
                }
            }
            if data["target"]=="shop:tagged" {
                source["template"]=json!("filebrowser");
                source["service"]=json!("app");
                source["images"]=json!({"app":source["images"]["web"]});
                // Keep all hashes and the release identical to exercise a
                // stale or omitted marker independently of the payload.
                if !c.old_executor.load(O::SeqCst) {
                    source["image_tag"]=json!("latest");
                }
            }
            if data["target"]=="shop:immich" {
                source["template"]=json!("immich");
                source["service"]=json!("app");
                source["images"]=json!({"app":source["images"]["web"]});
                source["builtin_revision"]=json!(crate::util::digest(crate::templates::source("immich")?));
            }
            answer(&mut sock,source).await
        }
        "destination"|"warm"=>answer(&mut sock,json!({"arch":std::env::consts::ARCH,"docker":"27.0.0",
            "compose":"2.30.0","restic":"0.16.4","free":9876543210u64,"required":333333333,"bind":10081,
            "transfer_v2":data.get("image_tag").is_some() || data.get("builtin_revision").is_some() || data["long_exports"]==true && !c.old_executor.load(O::SeqCst),
            "transfer_v3":(data.get("image_tag").is_some() || data.get("builtin_revision").is_some()) && !c.old_executor.load(O::SeqCst),
            "proxy":"none","missing":0,"protected":true})).await,
        "export"=>{
            c.started.fetch_add(1,O::SeqCst);
            answer(&mut sock,json!({"total":4,"password":"do-not-persist-transfer-key"})).await?;
            loop{
                let frame:Value=serde_json::from_slice(&read_packet(&mut sock).await?)?;
                match field(&frame,"op"){
                    "pull"=>answer(&mut sock,json!({"block":"do-not-persist-volume-data"})).await?,
                    "seal"=>answer(&mut sock,json!("copied")).await?,
                    "arm"|"pulse"=>answer(&mut sock,json!(true)).await?,
                    "cancel"=>{
                        c.resumed.fetch_add(1,O::SeqCst);
                        return answer(&mut sock,json!({"source_running":true})).await
                    }
                    "finish"=>{
                        if let Some(item) = c.deployment.lock().unwrap().as_mut(){
                            item.runtime.running=data["request"]["moving"]==false;
                        }
                        return answer(&mut sock,json!({"finished":true,"source_running":data["request"]["moving"]==false})).await
                    }
                    _=>bail!("unexpected source request")
                }
            }
        }
        "import"=>{
            assert_eq!(data["ticket"]["password"],"do-not-persist-transfer-key");
            let id=field(&data["source"]["request"],"target");
            answer(&mut sock,json!(true)).await?;
            loop{
                let frame:Value=serde_json::from_slice(&read_packet(&mut sock).await?)?;
                match field(&frame,"op"){
                    "block"=>{
                        assert_eq!(frame["data"]["block"],"do-not-persist-volume-data");
                        answer(&mut sock,json!(4)).await?
                    }
                    "restore"=>{
                        assert_eq!(frame["data"],"copied");
                        if id.ends_with(":corrupt"){
                            return write_packet(&mut sock,br#"{"error":"checksum mismatch"}"#).await
                        }
                        answer(&mut sock,json!({"ready":true,"checks":{"isolated":true}})).await?
                    }
                    "commit"=>{
                        c.committed.fetch_add(1,O::SeqCst);
                        if id.ends_with(":lost"){return Ok(())}
                        if id.ends_with(":written"){
                            c.accepted.fetch_add(1,O::SeqCst);
                            return answer(&mut sock,json!({"committed":false,"requires_review":true})).await
                        }
                        if id.ends_with(":legacy"){
                            return answer(&mut sock,json!({"committed":false,"clean":true})).await
                        }
                        if id=="shop:new"{ *c.deployment.lock().unwrap()=Some(shop("new")?); }
                        return answer(&mut sock,json!({"committed":!id.ends_with(":bad"),"clean":true,"before_start":id.ends_with(":bad"),
                            "release":"b".repeat(32),"id":id,"checks":{"isolated":true,"databases":1}})).await
                    }
                    "cancel"=>return answer(&mut sock,json!(true)).await,
                    _=>bail!("unexpected target request")
                }
            }
        }
        _=>bail!("unexpected migration operation")
    }
}

async fn invoke(c: &Cluster, store: &Placements, op: &str, data: Value) -> Result<Value> {
    let out = store.call(&c.hub.node, &c.fleet, op, data).await?;
    let encoded = out.to_string();
    assert!(
        !encoded.contains("do-not-persist")
            && !encoded.contains("registry_manifests")
            && !encoded.contains("image_tag")
            && !encoded.contains("builtin_revision")
            && !encoded.contains("long_exports")
            && !encoded.contains("archive_hash")
            && !encoded.contains("stamp")
            && !encoded.contains("password")
    );
    Ok(out)
}

async fn wait(c: &Cluster, store: &Placements, data: Value) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(80), async {
        loop {
            let answer = invoke(c, store, "migration-status", data.clone()).await?;
            if answer["state"] != "running" {
                return Ok::<_, anyhow::Error>(answer);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

#[tokio::test]
async fn long_dump_contract_is_confirmed_by_both_live_executors_before_export() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let review = json!({"source":c.first.id,"node":c.second.id,"instance":"shop:prod","as_instance":"extended","mode":"copy"});
    let review_now = || invoke(&c, &store, "migration-review", review.clone());
    for server in [&c.first, &c.second] {
        server
            .machine
            .migrations
            .old_executor
            .store(true, O::SeqCst);
        assert!(
            review_now()
                .await
                .unwrap_err()
                .to_string()
                .to_lowercase()
                .contains("update")
        );
        server
            .machine
            .migrations
            .old_executor
            .store(false, O::SeqCst);
    }
    let plan = review_now().await?;
    let start = json!({"source":c.first.id,"node":c.second.id,"id":plan["id"],"confirm_data":true,"confirm_parallel":true,"confirm_pause":true});
    for server in [&c.first.id, &c.second.id] {
        let (tx, mut rx) = mpsc::channel(1);
        let old = Arc::new(Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop: watch::channel(false).0,
            logs: Default::default(),
            version: "0.18.0-rc.2".into(),
            operation_protocol: 1,
        });
        let live = c
            .fleet
            .links
            .write()
            .await
            .insert(server.clone(), old)
            .unwrap();
        let error = invoke(&c, &store, "migration-start", start.clone())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("dump names"));
        for op in ["destination", "warm", "export", "import"] {
            let marker = json!({"long_exports":true});
            let request = if op == "import" {
                json!({"source":marker})
            } else {
                marker
            };
            let failure = Tunnel::default()
                .request(
                    &c.hub.node,
                    &c.fleet,
                    server,
                    plan["id"].as_str().unwrap(),
                    op,
                    request,
                )
                .await
                .unwrap_err();
            assert!(failure.to_string().contains("dump names"));
        }
        assert!(rx.try_recv().is_err());
        c.fleet.links.write().await.insert(server.clone(), live);
    }
    c.second
        .machine
        .migrations
        .old_executor
        .store(true, O::SeqCst);
    invoke(&c, &store, "migration-start", start.clone()).await?;
    assert_eq!(wait(&c, &store, start.clone()).await?["state"], "failed");
    assert_eq!(c.first.machine.migrations.started.load(O::SeqCst), 0);
    c.second
        .machine
        .migrations
        .old_executor
        .store(false, O::SeqCst);
    let mut next = start;
    next["id"] = review_now().await?["id"].clone();
    invoke(&c, &store, "migration-start", next.clone()).await?;
    assert_eq!(wait(&c, &store, next).await?["state"], "done");
    assert_eq!(c.first.machine.migrations.started.load(O::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn template_transfers_recheck_both_live_protocols_and_executors_before_pausing() -> Result<()>
{
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let review = json!({"source":c.first.id,"node":c.second.id,"instance":"shop:prod",
        "as_instance":"tagged","mode":"move"});
    let review_now = || invoke(&c, &store, "migration-review", review.clone());
    let from = &c.first.machine.migrations;
    let to = &c.second.machine.migrations;
    let upgrade = |err: anyhow::Error| {
        assert_eq!(
            crate::problem::presentation(&err).unwrap().key,
            IMAGE_TAG_UPGRADE.0
        );
    };
    to.old_executor.store(true, O::SeqCst);
    upgrade(review_now().await.unwrap_err());
    to.old_executor.store(false, O::SeqCst);
    let plan = review_now().await?;
    let mut immich = review.clone();
    immich["as_instance"] = json!("immich");
    to.old_executor.store(true, O::SeqCst);
    let denied = invoke(&c, &store, "migration-review", immich.clone())
        .await
        .unwrap_err();
    assert_eq!(
        crate::problem::presentation(&denied).unwrap().key,
        "server.backup.template"
    );
    to.old_executor.store(false, O::SeqCst);
    let immich_plan = invoke(&c, &store, "migration-review", immich.clone()).await?;
    let mut start = json!({"source":c.first.id,"node":c.second.id,"id":plan["id"],
        "confirm_data":true,"confirm_stop":true,"confirm_pause":true});
    let source = Tunnel::default().request(&c.hub.node,&c.fleet,&c.first.id,
        text(&plan,"id")?,"source",json!({"id":"shop:prod","target":"shop:tagged","moving":true,"protected":true,"bind":0})).await?;
    let tagged = Tunnel::for_source(&serde_json::from_value(source)?);
    for server in [&c.first.id, &c.second.id] {
        let (tx, mut rx) = mpsc::channel(1);
        let old = Arc::new(Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop: watch::channel(false).0,
            logs: Default::default(),
            version: "0.19.0".into(),
            operation_protocol: 2,
        });
        let live = c
            .fleet
            .links
            .write()
            .await
            .insert(server.clone(), old)
            .unwrap();
        let link = Tunnel::default();
        link.check_transfer(&c.fleet, server).await?;
        if server == &c.second.id {
            // A 0.19 destination cannot use the new built-in even when
            // there is no explicit tag. Nothing may reach export.
            let denied = tokio::time::timeout(
                Duration::from_secs(2),
                invoke(&c, &store, "migration-review", immich.clone()),
            )
            .await?
            .unwrap_err();
            assert_eq!(
                crate::problem::presentation(&denied).unwrap().key,
                "server.backup.template"
            );
            assert_eq!(from.started.load(O::SeqCst), 0);
            let mut resume = start.clone();
            resume["id"] = immich_plan["id"].clone();
            let denied = invoke(&c, &store, "migration-start", resume)
                .await
                .unwrap_err();
            assert_eq!(
                crate::problem::presentation(&denied).unwrap().key,
                "server.backup.template"
            );
            assert_eq!(from.started.load(O::SeqCst), 0);
        }
        upgrade(
            invoke(&c, &store, "migration-start", start.clone())
                .await
                .unwrap_err(),
        );
        for op in ["destination", "warm", "export", "import"] {
            let marker = json!({"image_tag":"latest"});
            let body = if op == "import" {
                json!({"source":marker})
            } else {
                marker
            };
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                link.request(&c.hub.node, &c.fleet, server, text(&plan, "id")?, op, body),
            )
            .await?;
            upgrade(result.unwrap_err());
        }
        for op in ["restore", "commit", "finish"] {
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                tagged.request(
                    &c.hub.node,
                    &c.fleet,
                    server,
                    text(&plan, "id")?,
                    op,
                    Value::Null,
                ),
            )
            .await?;
            upgrade(result.unwrap_err());
        }
        assert!(rx.try_recv().is_err());
        c.fleet.links.write().await.insert(server.clone(), live);
    }

    // Both directions of a same-release selection drift, and a destination
    // whose executor lost support after review, must fail before export.
    for (before, after, old_target) in [
        (false, true, false),
        (true, false, false),
        (false, false, true),
    ] {
        from.old_executor.store(before, O::SeqCst);
        start["id"] = review_now().await?["id"].clone();
        from.old_executor.store(after, O::SeqCst);
        to.old_executor.store(old_target, O::SeqCst);
        invoke(&c, &store, "migration-start", start.clone()).await?;
        assert_eq!(wait(&c, &store, start.clone()).await?["state"], "failed");
        assert_eq!(from.started.load(O::SeqCst), 0);
        assert_eq!(to.committed.load(O::SeqCst), 0);
        to.old_executor.store(false, O::SeqCst);
    }
    start["id"] = review_now().await?["id"].clone();
    invoke(&c, &store, "migration-start", start.clone()).await?;
    assert_eq!(wait(&c, &store, start).await?["state"], "done");
    assert_eq!(from.started.load(O::SeqCst), 1);
    assert_eq!(to.committed.load(O::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn migration_checks_both_peer_versions_before_review_start_and_each_transfer() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let review = json!({"source":c.first.id,"node":c.second.id,"instance":"shop:prod","as_instance":"new","mode":"move"});
    let plan = invoke(&c, &store, "migration-review", review.clone()).await?;
    let start = json!({"source":c.first.id,"node":c.second.id,"id":plan["id"],"confirm_data":true,"confirm_stop":true,"confirm_pause":true});
    for server in [&c.first.id, &c.second.id] {
        // Simulate a reconnect with an older binary after the owner has
        // reviewed the plan. No frame may reach this connection.
        let (tx, mut rx) = mpsc::channel(1);
        let old = Arc::new(Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop: watch::channel(false).0,
            logs: Default::default(),
            version: "0.17.0-rc.1".into(),
            operation_protocol: 0,
        });
        let saved = c
            .fleet
            .links
            .write()
            .await
            .insert(server.clone(), old)
            .unwrap();
        for (op, data) in [("migration-review", &review), ("migration-start", &start)] {
            let error =
                tokio::time::timeout(Duration::from_secs(2), invoke(&c, &store, op, data.clone()))
                    .await?
                    .unwrap_err()
                    .to_string();
            assert!(error.contains("0.18"), "{error}");
        }
        let link = Tunnel::default();
        for op in ["ping", "warm", "export", "import", "commit"] {
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                link.request(
                    &c.hub.node,
                    &c.fleet,
                    server,
                    plan["id"].as_str().unwrap(),
                    op,
                    json!({}),
                ),
            )
            .await?;
            assert!(result.unwrap_err().to_string().contains("0.18"));
        }
        assert!(rx.try_recv().is_err());
        let (tx, mut legacy_requests) = mpsc::channel(1);
        let previous = Arc::new(Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop: watch::channel(false).0,
            logs: Default::default(),
            version: "0.18.0-rc.1".into(),
            operation_protocol: 0,
        });
        c.fleet.links.write().await.insert(server.clone(), previous);
        for op in ["destination", "warm", "export", "import"] {
            let input = if op == "import" {
                json!({"source":{"custom_logging":true}})
            } else {
                json!({"custom_logging":true})
            };
            let refusal = tokio::time::timeout(
                Duration::from_secs(2),
                link.request(
                    &c.hub.node,
                    &c.fleet,
                    server,
                    plan["id"].as_str().unwrap(),
                    op,
                    input,
                ),
            )
            .await?
            .unwrap_err();
            assert!(refusal.to_string().contains("0.18.0-rc.2"));
        }
        assert!(legacy_requests.try_recv().is_err());
        c.fleet.links.write().await.insert(server.clone(), saved);
    }
    assert_eq!(c.first.machine.migrations.started.load(O::SeqCst), 0);
    assert_eq!(c.second.machine.migrations.committed.load(O::SeqCst), 0);
    assert_eq!(
        invoke(&c, &store, "migration-status", start).await?["state"],
        "review"
    );
    Ok(())
}

#[tokio::test]
async fn relay_binds_the_two_nodes_never_returns_keys_and_deduplicates_an_approved_move()
-> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    // Both agents have already discovered services. The next periodic
    // refresh is not scheduled in this fixture and must not be required.
    *c.first.machine.migrations.deployment.lock().unwrap() = Some(shop("prod")?);
    c.first.machine.node.refresh_services().await?;
    assert_eq!(
        c.fleet.call(&c.first.id, "projects", &json!({})).await?[0]["runtime"]["running"],
        true
    );
    c.second
        .machine
        .node
        .metrics
        .inventory_version
        .store(1, O::Release);
    let review = json!({"source":c.first.id,"node":c.second.id,"instance":"shop:prod","as_instance":"new","mode":"move"});
    let plan = invoke(&c, &store, "migration-review", review).await?;
    assert_eq!(plan["migration"]["source_instance"], "shop:prod");
    assert_eq!(plan["instance"], "shop:new");
    let start = json!({"source":c.first.id,"node":c.second.id,"id":plan["id"],"confirm_data":true,"confirm_stop":true,"confirm_pause":true});
    for k in ["confirm_pause", "confirm_stop", "confirm_data"] {
        let mut bad = start.clone();
        bad[k] = json!(false);
        assert!(invoke(&c, &store, "migration-start", bad).await.is_err());
    }
    assert!(
        invoke(&c, &store, "placement-start", json!({"id":plan["id"]}))
            .await
            .is_err()
    );
    assert!(
        invoke(
            &c,
            &store,
            "placement-stop",
            json!({"id":plan["id"],"confirm_stop":true})
        )
        .await
        .is_err()
    );
    let mut switched = start.clone();
    switched["node"] = json!("local");
    assert!(
        invoke(&c, &store, "migration-start", switched.clone())
            .await
            .is_err()
    );
    assert!(
        invoke(&c, &store, "migration-status", switched)
            .await
            .is_err()
    );
    let mut device = c.fleet.device(&c.first.id).await?;
    let key = format!("device:{}", device.id);
    device.control = false;
    c.hub.node.db.save(&key, &device).await?;
    assert!(
        invoke(&c, &store, "migration-start", start.clone())
            .await
            .is_err()
    );
    device.control = true;
    c.hub.node.db.save(&key, &device).await?;
    let mut labels = crate::review_text::ReviewText::default();
    let wire = store.migration_summary(&start, &mut labels)?;
    assert!(wire.to_string().contains("shop:new"));
    for (tag, marker) in [
        ("en", "stops a running source app"),
        ("ru", "остановит работающий исходный инстанс"),
        ("de", "stoppt Arivo eine laufende Quellinstanz"),
    ] {
        let summary = crate::language::resolve("panel", tag)
            .scope(async {
                let mut local = crate::review_text::ReviewText::default();
                let same = store.migration_summary(&start, &mut local).unwrap();
                assert_eq!(same, wire);
                local.show(&same)
            })
            .await;
        assert!(field(&summary["Данные и ключи"], "value").contains(marker));
        assert!(summary["Назначение"].get("value").is_none());
    }
    let (a, b) = tokio::join!(
        invoke(&c, &store, "migration-start", start.clone()),
        invoke(&c, &store, "migration-start", start.clone())
    );
    assert_eq!(a?["id"], b?["id"]);
    let complete = wait(&c, &store, start.clone()).await?;
    assert_eq!(complete["state"], "done", "{complete}");
    assert_eq!(complete["migration"]["source_running"], false);
    let dest = c.fleet.call(&c.second.id, "projects", &json!({})).await?;
    let original = c.fleet.call(&c.first.id, "projects", &json!({})).await?;
    assert_eq!(dest[0]["id"], "shop:new");
    assert_eq!(original[0]["id"], "shop:prod");
    assert_eq!(
        (
            &dest[0]["runtime"]["running"],
            &original[0]["runtime"]["running"]
        ),
        (&json!(true), &json!(false))
    );
    assert_eq!(complete["migration"]["checks"]["databases"], 1);
    assert_eq!(c.first.machine.migrations.started.load(O::SeqCst), 1);
    assert_eq!(c.second.machine.migrations.committed.load(O::SeqCst), 1);
    assert_eq!(
        invoke(&c, &store, "migration-start", start.clone()).await?,
        complete
    );
    assert!(
        c.fleet
            .call(&c.first.id, "transfer-data", &json!({}))
            .await
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    let restarted = Placements::default();
    assert_eq!(
        invoke(&c, &restarted, "migration-status", start.clone()).await?["state"],
        "done"
    );
    assert!(
        invoke(&c, &restarted, "migration-start", start)
            .await
            .is_err()
    );
    assert_eq!(
        invoke(&c, &restarted, "placements", json!({})).await?[0]["id"],
        plan["id"]
    );
    for node in [&c.hub.node, &c.first.machine.node, &c.second.machine.node] {
        let leaks=node.db.run(|db|{
            Ok(db.query_row("SELECT (SELECT count(*) FROM operations WHERE result LIKE '%do-not-persist%')+
            (SELECT count(*) FROM kv WHERE v LIKE '%do-not-persist%')+(SELECT count(*) FROM events WHERE message LIKE '%do-not-persist%')",[],|row|row.get::<_,i64>(0))?)
        }).await?;
        assert_eq!(leaks, 0);
    }
    Ok(())
}

#[tokio::test]
async fn restore_source_on_failure_but_never_retry_an_ambiguous_activation() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    for (instance, expected, resumes) in [
        ("bad", "failed", 1),
        ("corrupt", "failed", 2),
        ("copy", "done", 2),
        ("written", "unknown", 2),
        ("legacy", "unknown", 2),
        ("stale", "failed", 2),
        ("lost", "unknown", 2),
    ] {
        let mode = if instance == "copy" { "copy" } else { "move" };
        let plan=invoke(&c,&store,"migration-review",json!({
            "source":"local","node":c.second.id,"instance":"shop:prod","mode":mode,"as_instance":instance})).await?;
        let mut start = json!({"source":"local","node":c.second.id,"id":plan["id"],"confirm_data":true,"confirm_stop":true,"confirm_pause":true});
        if mode == "copy" {
            assert!(
                invoke(&c, &store, "migration-start", start.clone())
                    .await
                    .is_err()
            );
            start["confirm_parallel"] = json!(true);
        }
        if instance == "stale" {
            c.hub.migrations.changed.store(true, O::SeqCst)
        }
        invoke(&c, &store, "migration-start", start.clone()).await?;
        let status = wait(&c, &store, start.clone()).await?;
        assert_eq!(status["state"], expected, "{status}");
        let dispatched = c.hub.migrations.started.load(O::SeqCst);
        for (tag, warning, retry) in [
            ("en", "Do not start a second", "did not retry"),
            ("ru", "Не включайте второй", "Повторного запуска не было"),
            ("de", "keine zweite Instanz", "nicht wiederholt"),
        ] {
            let view = crate::language::resolve("panel", tag)
                .scope(invoke(&c, &store, "migration-status", start.clone()))
                .await?;
            assert_eq!(view["state"], status["state"]);
            assert_eq!(view["id"], status["id"]);
            assert_eq!(
                view["migration"]["source_running"],
                status["migration"]["source_running"]
            );
            let step = &view["targets"][0];
            assert!(!field(step, "message").contains("L-"));
            if expected == "unknown" {
                assert_eq!(step["presentation"]["key"], "server.transfer.unknown");
                assert!(field(step, "message").contains(warning));
                assert!(field(step, "message").contains(retry));
            }
        }
        assert_eq!(c.hub.migrations.started.load(O::SeqCst), dispatched);
        if instance == "copy" || instance == "bad" || instance == "corrupt" {
            assert_eq!(status["migration"]["source_running"], true)
        }
        if matches!(instance, "lost" | "written" | "legacy") {
            assert!(status["migration"]["source_running"].is_null())
        }
        assert_eq!(c.hub.migrations.resumed.load(O::SeqCst), resumes);
        assert_eq!(invoke(&c, &store, "migration-start", start).await?, status);
    }
    // The audit append follows the final plan update. Wait for the last
    // entry instead of sleeping or polling the operation by starting it.
    let events = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let rows = c.hub.node.db.events(Some("migration".into()), 10).await?;
            if rows.len() >= 7 {
                break Ok::<_, anyhow::Error>(rows);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    assert_eq!(events.len(), 7);
    let last = &events[0];
    assert_eq!(last["outcome"], "failed");
    assert_eq!(last["target"], "shop:prod");
    assert_eq!(
        last["presentation"]["args"]["message"]["key"],
        "server.transfer.unknown"
    );
    assert!(!json!(events).to_string().contains("do-not-persist"));
    for (tag, retry) in [
        ("en", "did not retry"),
        ("ru", "Повторного запуска не было"),
        ("de", "nicht wiederholt"),
    ] {
        let mut view = json!(events);
        crate::language::resolve("panel", tag)
            .scope(async {
                crate::store::present("events", &mut view);
            })
            .await;
        for key in ["id", "ts", "target", "outcome", "message", "presentation"] {
            assert_eq!(view[0][key], last[key]);
        }
        assert!(field(&view[0]["display"], "message").contains(retry));
    }
    assert_eq!(c.hub.migrations.started.load(O::SeqCst), 6);
    assert_eq!(c.second.machine.migrations.committed.load(O::SeqCst), 5);
    assert_eq!(c.second.machine.migrations.accepted.load(O::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn real_encrypted_snapshot_crosses_two_mtls_agents_and_opens_sqlite_over_http() -> Result<()>
{
    if !crate::backups::migration::trial::enabled() {
        return Ok(());
    }
    let c = Cluster::new(false, false).await?;
    let placements = Placements::default();
    let review=invoke(&c,&placements,"migration-review",json!({
        "source":c.first.id,"node":c.second.id,"instance":"shop:prod","as_instance":"sqlite","mode":"copy"
    })).await?;
    let request = json!({"source":c.first.id,"node":c.second.id,"id":review["id"],
        "confirm_data":true,"confirm_pause":true,"confirm_parallel":true});
    invoke(&c, &placements, "migration-start", request.clone()).await?;
    let result = wait(&c, &placements, request).await?;
    assert_eq!(result["state"], "done", "{result}");
    assert!(
        result["migration"]["sent"]
            .as_u64()
            .is_some_and(|n| n > 1024 * 1024)
    );
    assert_eq!(result["migration"]["sent"], result["migration"]["total"]);
    assert_eq!(result["migration"]["checks"]["databases"], 1);
    assert_eq!(result["migration"]["source_running"], true);
    Ok(())
}

#[tokio::test]
async fn stale_stopped_source_is_rechecked_and_unknown_is_not_reported_as_stopped() -> Result<()> {
    for live in [false, true] {
        let c = Cluster::new(false, false).await?;
        let store = Placements::default();
        let review=invoke(&c,&store,"migration-review",json!({
            "source":"local","node":c.first.id,"instance":"shop:prod","as_instance":"stopped","mode":"move"
        })).await?;
        assert_eq!(review["migration"]["source_running"], false);
        if live {
            *c.hub.migrations.deployment.lock().unwrap() = Some(shop("prod")?);
            c.hub.node.sync_instances.store(true, O::Release);
            assert!(c.hub.node.deployment("shop:prod").await?.runtime.running);
        }
        c.hub.migrations.changed.store(true, O::SeqCst);
        let req = json!({"source":"local","node":c.first.id,"id":review["id"],"confirm_data":true});
        let initial = invoke(&c, &store, "migration-start", req.clone()).await?;
        assert!(initial["migration"]["source_running"].is_null());
        let reply = wait(&c, &store, req).await?;
        assert_eq!(reply["state"], "failed");
        assert_eq!(
            reply["migration"]["source_running"],
            if live { json!(true) } else { Value::Null }
        );
        assert_eq!(c.hub.migrations.started.load(O::SeqCst), 0);
        assert_eq!(c.first.machine.migrations.committed.load(O::SeqCst), 0);
    }
    Ok(())
}
