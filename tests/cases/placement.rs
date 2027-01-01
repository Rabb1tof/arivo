use super::*;
use crate::placement::{Placements, pin_summary, reviewed_template_pins};

#[test]
fn tagged_placement_requires_a_complete_bounded_image_review() -> Result<()> {
    let id = format!("sha256:{}", "a".repeat(64));
    let pin = json!({"service":"app","reference":"vendor/app:v1.2.3","manifest":id,"config":id});
    let review =
        |rows| reviewed_template_pins(&json!({"template_pins":rows}), "it-tools", "v1.2.3");
    let checked = review(json!([pin]))?;
    assert!(pin_summary(&checked).contains(&id));
    assert!(reviewed_template_pins(&json!({"template_pins":[pin]}), "it-tools", "latest").is_err());
    let linked = |rows| reviewed_template_pins(&json!({"template_pins":rows}), "n8n", "v1.2.3");
    let mut runner = pin.clone();
    runner["service"] = json!("runner");
    runner["reference"] = json!("vendor/runner:v1.2.3");
    assert!(linked(json!([pin])).is_err());
    assert_eq!(linked(json!([pin, runner]))?.len(), 2);
    runner["reference"] = json!("vendor/runner:v1.2.4");
    assert!(linked(json!([pin, runner])).is_err());
    for rows in [json!([]), json!([pin, pin]), json!(vec![pin.clone(); 33])] {
        assert!(review(rows).is_err());
    }
    for (field, invalid) in [
        ("service", "other"),
        ("reference", "user:password@registry.test/app:v1.2.3"),
        ("manifest", ""),
        ("config", "unverified"),
        ("env", "private"),
    ] {
        let mut bad = pin.clone();
        bad[field] = json!(invalid);
        assert!(review(json!([bad])).is_err());
    }
    Ok(())
}

#[test]
fn proposed_no_restart_must_match_every_reviewed_image() -> Result<()> {
    let id = format!("sha256:{}", "a".repeat(64));
    let row = |service: &str| {
        json!({"service":service,"change":"tag",
        "from":format!("vendor/{service}:2.1.0"),"to":format!("vendor/{service}:2.1.1"),
        "current_digest":id,"next_digest":id})
    };
    let mut plan = json!({"template":"n8n","proposed_tag":"2.1.1","changed":true,
        "selection_only":true,"major":false,"unknown_version":false,"services":[row("app"),row("runner")]});
    crate::placement::template_images(&plan)?;
    for service in [0, 1] {
        let mut bad = plan.clone();
        bad["services"][service]["next_digest"] = json!(format!("sha256:{}", "b".repeat(64)));
        assert!(crate::placement::template_images(&bad).is_err());
        bad["selection_only"] = json!(false);
        crate::placement::template_images(&bad)?;
    }
    plan["selection_only"] = json!(false);
    assert!(crate::placement::template_images(&plan).is_err());
    plan["proposed_tag"] = Value::Null;
    crate::placement::template_images(&plan)?; // A catalog can change only configuration.
    plan["selection_only"] = json!(true);
    assert!(crate::placement::template_images(&plan).is_err());
    Ok(())
}

fn draft() -> Value {
    json!({"method":"compose","project":"site","instance":"prod","service":"web",
         "source":"compose.yaml","port":8080,"memory":144,"env":{"TOKEN":"fixture-private-value"}})
}

async fn invoke(c: &Cluster, store: &Placements, op: &str, data: Value) -> Result<Value> {
    let out = store.call(&c.hub.node, &c.fleet, op, data).await?;
    assert!(!out.to_string().contains("fixture-private-value"));
    assert!(out.get("fingerprint").is_none() && out.get("config").is_none());
    Ok(out)
}

async fn done(c: &Cluster, store: &Placements, id: &Value) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let result = invoke(c, store, "placements", json!({"id":id})).await?;
            if result["state"] != "running" {
                return Ok::<_, anyhow::Error>(result);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?
}

#[tokio::test]
async fn settings_copy_cannot_replace_the_sources_reviewed_database_layout() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let review = json!({"mode":"copy","source":"local","targets":[c.first.id],
        "instance":"photos:prod","data_ready":true});
    let config = serde_json::from_value(json!({
        "template":"immich","method":"compose","service":"app","project":"photos",
        "instance":"prod","port":2283,"source":"templates/immich/compose.yaml",
        "env":{"DB_PASSWORD":"fixture-private-value"}
    }))?;
    let mut item = crate::deploy::Deployment {
        config,
        runtime: crate::deploy::Runtime::default(),
    };
    // Older releases stored only the version, which did not change when
    // the PostgreSQL mount moved. Neither missing nor different hashes work.
    let revision = crate::util::digest(crate::templates::source("immich")?);
    for hash in [String::new(), revision] {
        item.config.template_hash = hash;
        c.hub.node.db.save("instance:photos:prod", &item).await?;
        let denied = invoke(&c, &store, "placement-review", review.clone())
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&denied).unwrap().key,
            "server.backup.template"
        );
    }
    // The test executor returns this value as its built-in revision.
    item.config.template_hash = "a".repeat(64);
    c.hub.node.db.save("instance:photos:prod", &item).await?;
    let plan = invoke(&c, &store, "placement-review", review).await?;
    assert_eq!(plan["state"], "review");
    assert_eq!(c.first.machine.gate.calls.load(O::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn headscale_requires_an_independent_domain_and_identity_on_each_server() -> Result<()> {
    use crate::deploy::{Config, Deployment};
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let cfg = json!({"template":"headscale","method":"compose","service":"app","project":"mesh",
        "instance":"prod","port":8080,"source":"templates/headscale/compose.yaml","domains":["mesh.test"]});
    let config: Config = serde_json::from_value(cfg.clone())?;
    config.validate()?;
    let item = Deployment {
        config,
        runtime: crate::deploy::Runtime::default(),
    };
    c.hub.node.db.save("instance:mesh:prod", &item).await?;
    for data in [
        json!({"mode":"deploy","targets":[c.first.id,c.second.id],"config":cfg}),
        json!({"mode":"copy","source":"local","targets":[c.first.id],"instance":"mesh:prod","data_ready":true}),
        json!({"mode":"move","source":"local","targets":[c.first.id],"instance":"mesh:prod","data_ready":true}),
    ] {
        let err = invoke(&c, &store, "placement-review", data)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Headscale"), "{err}");
    }
    assert!(c.first.machine.node.tasks.list().is_empty());
    assert!(c.second.machine.node.tasks.list().is_empty());
    Ok(())
}

#[tokio::test]
async fn fleet_deploy_preflights_every_grant_and_binds_the_confirmed_config() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    for targets in [
        json!([]),
        json!(["local", "local"]),
        json!(["local", "unknown"]),
        json!(vec!["ghost"; 17]),
    ] {
        assert!(
            invoke(
                &c,
                &store,
                "placement-review",
                json!({"mode":"deploy","targets":targets,"config":draft()})
            )
            .await
            .is_err()
        );
    }
    let mut device = c.fleet.device(&c.first.id).await?;
    device.control = false;
    let key = format!("device:{}", device.id);
    c.hub.node.db.save(&key, &device).await?;
    let review = json!({"mode":"deploy","targets":["local",device.id],"config":draft()});
    assert!(
        invoke(&c, &store, "placement-review", review.clone())
            .await
            .is_err()
    );
    assert!(
        c.fleet
            .transfer_source(&device.id, "site:prod")
            .await
            .is_err()
    );
    device.control = true;
    c.hub.node.db.save(&key, &device).await?;
    let plan = invoke(&c, &store, "placement-review", review.clone()).await?;
    assert_eq!(plan["targets"][1]["changes"], 1);
    let id = plan["id"].clone();
    assert!(c.hub.node.deployments().await?.is_empty());
    assert!(c.first.machine.node.deployments().await?.is_empty());
    device.control = false;
    c.hub.node.db.save(&key, &device).await?;
    let start = json!({"id":id,"config":draft()});
    assert!(
        invoke(&c, &store, "placement-start", start.clone())
            .await
            .is_err()
    );
    device.control = true;
    c.hub.node.db.save(&key, &device).await?;
    let mut modified = start.clone();
    modified["config"]["env"]["TOKEN"] = json!("changed");
    assert!(
        invoke(&c, &store, "placement-start", modified)
            .await
            .is_err()
    );
    let (a, b) = tokio::join!(
        invoke(&c, &store, "placement-start", start.clone()),
        invoke(&c, &store, "placement-start", start.clone())
    );
    assert_eq!(a?["id"], b?["id"]);
    let status = done(&c, &store, &id).await?;
    assert_eq!(status["state"], "done", "{status}");
    assert_eq!(invoke(&c, &store, "placement-start", start).await?, status);
    for node in [&c.hub.node, &c.first.machine.node] {
        assert_eq!(node.deployments().await?.len(), 1);
        assert_eq!(
            node.deployment("site:prod").await?.config.env["TOKEN"],
            "fixture-private-value"
        );
        assert_eq!(node.tasks.list().len(), 1);
    }
    assert!(c.second.machine.node.deployments().await?.is_empty());
    assert!(
        invoke(&c, &store, "placement-review", review)
            .await
            .is_err()
    );
    assert_eq!(
        invoke(&c, &store, "placements", json!({})).await?[0],
        status
    );
    Ok(())
}

#[tokio::test]
async fn group_review_pins_one_git_revision_and_rejects_different_heads() -> Result<()> {
    let mut config = draft();
    config["repo"] = json!("https://example.test/team/site.git");
    config["branch"] = json!("main");
    for different in [true, false] {
        let c = Cluster::new(false, different).await?;
        let store = Placements::default();
        let review = invoke(
            &c,
            &store,
            "placement-review",
            json!({
                "mode":"deploy","targets":["local",c.first.id],"config":config
            }),
        )
        .await;
        if different {
            assert!(
                review
                    .unwrap_err()
                    .to_string()
                    .contains("Git branch changed")
            );
            assert!(c.hub.node.deployments().await?.is_empty());
            continue;
        }
        let plan = review?;
        assert_eq!(plan["revision"], "a".repeat(40));
        invoke(
            &c,
            &store,
            "placement-start",
            json!({"id":plan["id"],"config":config}),
        )
        .await?;
        let status = done(&c, &store, &plan["id"]).await?;
        assert_eq!(status["state"], "done", "{status}");
        for node in [&c.hub.node, &c.first.machine.node] {
            assert_eq!(
                node.deployment("site:prod").await?.runtime.revision,
                "a".repeat(40)
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn fleet_partial_failure_keeps_success_and_does_not_stop_any_source() -> Result<()> {
    let c = Cluster::new(false, true).await?;
    let store = Placements::default();
    let review = json!({"mode":"deploy","targets":["local",c.first.id],"config":draft()});
    let id = invoke(&c, &store, "placement-review", review).await?["id"].clone();
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":id,"config":draft()}),
    )
    .await?;
    let result = done(&c, &store, &id).await?;
    assert_eq!(result["state"], "partial", "{result}");
    assert_eq!(result["targets"][0]["state"], "done");
    assert_eq!(result["targets"][1]["state"], "failed");
    assert!(
        invoke(
            &c,
            &store,
            "placement-stop",
            json!({"id":id,"confirm_stop":true})
        )
        .await
        .is_err()
    );
    assert!(c.hub.node.deployment("site:prod").await?.runtime.running);
    assert!(c.first.machine.node.deployments().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn lost_stop_reply_keeps_destination_done_without_offering_a_second_stop() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let source = c.first.id.clone();
    let original = invoke(
        &c,
        &store,
        "placement-review",
        json!({"mode":"deploy","targets":[source],"config":draft()}),
    )
    .await?;
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":original["id"],"config":draft()}),
    )
    .await?;
    assert_eq!(done(&c, &store, &original["id"]).await?["state"], "done");
    let migration=invoke(&c,&store,"placement-review",json!({"mode":"move","source":source,"targets":[c.second.id],"instance":"site:prod","data_ready":true})).await?;
    let id = &migration["id"];
    invoke(&c, &store, "placement-start", json!({"id":id})).await?;
    assert_eq!(done(&c, &store, id).await?["state"], "done");
    let gate = &c.first.machine.gate;
    gate.lose_stop.store(true, O::SeqCst);
    let request = json!({"id":id,"confirm_stop":true});
    let lost = invoke(&c, &store, "placement-stop", request.clone())
        .await
        .unwrap_err();
    assert!(lost.is::<crate::broker::MissingMutationReply>(), "{lost}");
    for _ in 0..2 {
        let seen = invoke(&c, &store, "placements", json!({"id":id})).await?;
        assert_eq!(seen["state"], "unknown");
        assert_eq!(seen["targets"][0]["state"], "done");
        assert!(
            invoke(&c, &store, "placement-stop", request.clone())
                .await
                .is_err()
        );
    }
    assert_eq!(gate.stops.load(O::SeqCst), 1);
    assert!(
        c.second
            .machine
            .node
            .deployment("site:prod")
            .await?
            .runtime
            .running
    );
    Ok(())
}

#[tokio::test]
async fn move_between_agents_never_returns_variables_and_requires_confirmed_healthy_destination()
-> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let source = c.first.id.clone();
    let key = "site:prod";
    let p = invoke(
        &c,
        &store,
        "placement-review",
        json!({"mode":"deploy","targets":[source],"config":draft()}),
    )
    .await?;
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":p["id"],"config":draft()}),
    )
    .await?;
    assert_eq!(done(&c, &store, &p["id"]).await?["state"], "done");
    let first = &c.first.machine.node;
    let second = &c.second.machine.node;
    let original = first.deployment(key).await?;
    assert!(
        c.fleet
            .call(&source, "transfer-source", &json!({"id":key}))
            .await
            .is_err()
    );
    assert!(
        first
            .call(
                "transfer-source",
                json!({"id":key,"request_id":uuid::Uuid::new_v4().to_string()})
            )
            .await
            .is_err()
    );
    let mut review = json!({"mode":"move","source":source,"targets":[c.second.id],"instance":key});
    assert!(
        invoke(&c, &store, "placement-review", review.clone())
            .await
            .is_err()
    );
    review["data_ready"] = json!(true);
    for bad in [json!([source]), json!(["local", c.second.id])] {
        let mut duplicate = review.clone();
        duplicate["targets"] = bad;
        assert!(
            invoke(&c, &store, "placement-review", duplicate)
                .await
                .is_err()
        );
    }
    let p = invoke(&c, &store, "placement-review", review).await?;
    let id = p["id"].clone();
    let stop = json!({"id":id,"confirm_stop":true});
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    let mut changed = original.clone();
    changed.config.memory = 256;
    first.db.save("instance:site:prod", &changed).await?;
    assert!(
        invoke(&c, &store, "placement-start", json!({"id":id}))
            .await
            .is_err()
    );
    assert!(second.deployments().await?.is_empty());
    first.db.save("instance:site:prod", &original).await?;
    invoke(&c, &store, "placement-start", json!({"id":id})).await?;
    let r = done(&c, &store, &id).await?;
    assert_eq!(r["state"], "done", "{r}");
    assert_eq!(r["variables"], 1);
    let dest = second.deployment(key).await?;
    assert_eq!(original.config.env, dest.config.env);
    assert_eq!(dest.config.memory, 144);
    assert!(first.deployment(key).await?.runtime.running);
    assert!(
        invoke(&c, &store, "placement-stop", json!({"id":id}))
            .await
            .is_err()
    );
    let mut stale = dest.clone();
    stale.runtime.release = "different".into();
    second.db.save("instance:site:prod", &stale).await?;
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    assert!(first.deployment(key).await?.runtime.running);
    // rc.1 accepted a worker by name only. The source must stay available
    // when an old or downgraded agent cannot prove the current image.
    *c.second.machine.gate.publication.lock().unwrap() = Some(json!({"verified":true}));
    second.db.save("instance:site:prod", &dest).await?;
    let refusal = invoke(&c, &store, "placement-stop", stop.clone())
        .await
        .unwrap_err();
    assert!(refusal.to_string().contains("0.18.0-rc.2"));
    assert!(first.deployment(key).await?.runtime.running);
    *c.second.machine.gate.publication.lock().unwrap() = None;
    // Same release and a live process are insufficient after a failed
    // publication. The mTLS destination must refuse before calling Stop.
    let mut pending = dest.clone();
    pending.runtime.publication_pending = true;
    second.db.save("instance:site:prod", &pending).await?;
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    assert!(first.deployment(key).await?.runtime.running);
    pending.runtime.publication_pending = false;
    pending
        .config
        .domains
        .push("changed.example.test".to_owned());
    second.db.save("instance:site:prod", &pending).await?;
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    assert!(first.deployment(key).await?.runtime.running);
    second.db.save("instance:site:prod", &dest).await?;
    first.db.save("instance:site:prod", &changed).await?;
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    assert!(first.deployment(key).await?.runtime.running);
    first.db.save("instance:site:prod", &original).await?;
    assert_eq!(
        invoke(&c, &store, "placement-stop", stop.clone()).await?["state"],
        "stopped"
    );
    assert!(!first.deployment(key).await?.runtime.running);
    assert!(second.deployment(key).await?.runtime.running);
    assert!(invoke(&c, &store, "placement-stop", stop).await.is_err());
    Ok(())
}

#[tokio::test]
async fn worker_move_checks_image_support_even_with_a_public_udp_port() -> Result<()> {
    for udp in [false, true] {
        require_worker_support(udp, false).await?;
    }
    Ok(())
}

#[tokio::test]
async fn worker_move_requires_the_loaded_systemd_command_at_review_and_stop() -> Result<()> {
    require_worker_support(false, true).await
}

async fn require_worker_support(udp: bool, native: bool) -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let mut config = draft();
    config["port"] = json!(0);
    if native {
        config["method"] = json!("systemd");
        config["source"] = json!("worker");
    }
    if udp {
        config["ports"] = json!([{"host":19053,"target":5053,"protocol":"udp","public":true}]);
    }
    let initial = invoke(
        &c,
        &store,
        "placement-review",
        json!({"mode":"deploy","targets":[c.first.id],"config":config}),
    )
    .await?;
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":initial["id"],"config":config}),
    )
    .await?;
    assert_eq!(done(&c, &store, &initial["id"]).await?["state"], "done");
    let review = json!({"source":c.first.id,"targets":[c.second.id],"instance":"site:prod","mode":"move","data_ready":true});
    if native {
        let legacy = &c.second.machine.gate.legacy_systemd;
        legacy.store(true, O::SeqCst);
        assert!(
            invoke(&c, &store, "placement-review", review.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("systemd")
        );
        legacy.store(false, O::SeqCst);
    }
    let required = if native { "systemd" } else { "0.18.0-rc.2" };
    let plan = invoke(&c, &store, "placement-review", review.clone()).await?;
    assert_eq!(plan["parallel_required"], true);
    let start = json!({"id":plan["id"],"confirm_parallel":true});
    let (tx, mut rx) = mpsc::channel(2);
    let old = Arc::new(Link {
        tx,
        id: AtomicU64::new(1),
        replies: Default::default(),
        last: watch::channel(Arc::new(Snapshot::default())).0,
        services: watch::channel(()).0,
        stop: watch::channel(false).0,
        logs: Default::default(),
        version: if native {
            env!("CARGO_PKG_VERSION")
        } else if udp {
            "0.18.0-rc.2"
        } else {
            "0.18.0-rc.1"
        }
        .into(),
        operation_protocol: u32::from(native),
    });
    let target = &c.second.id;
    let saved = c
        .fleet
        .links
        .write()
        .await
        .insert(target.clone(), old.clone())
        .unwrap();
    for (op, data) in [
        ("placement-review", review.clone()),
        ("placement-start", start.clone()),
    ] {
        let failure = tokio::time::timeout(Duration::from_secs(2), invoke(&c, &store, op, data))
            .await?
            .unwrap_err();
        assert!(failure.to_string().contains(required), "{failure:#}");
        assert!(rx.try_recv().is_err());
    }
    assert!(
        c.first
            .machine
            .node
            .deployment("site:prod")
            .await?
            .runtime
            .running
    );
    assert_eq!(c.second.machine.gate.calls.load(O::SeqCst), 0);
    let late = tokio::time::timeout(
        Duration::from_secs(2),
        c.fleet.call_guarded(
            target,
            "deploy",
            &json!({"config":config}),
            if native {
                crate::placement::MoveGuard::Systemd
            } else {
                crate::placement::MoveGuard::Images
            },
        ),
    )
    .await?
    .unwrap_err();
    assert!(late.to_string().contains(required) && rx.try_recv().is_err());
    // Copy does not offer a cutover, so the verified-image gate must not
    // prevent an independent deployment on a previous agent.
    let mut copy = review;
    copy["mode"] = json!("copy");
    let inspect = invoke(&c, &store, "placement-review", copy);
    tokio::pin!(inspect);
    let frame = tokio::select! {
        sent=rx.recv()=>sent.unwrap().unwrap(),
        reply=&mut inspect=>panic!("copy failed before preflight: {reply:?}"),
        _=tokio::time::sleep(Duration::from_secs(5))=>panic!("missing copy preflight"),
    };
    assert_eq!(frame.kind, "preview");
    let response = json!({"hash":"a".repeat(64),"missing":[],"changes":[]});
    old.replies
        .lock()
        .await
        .remove(&frame.id)
        .unwrap()
        .send_replace(Frame {
            id: frame.id,
            kind: "result".into(),
            payload: serde_json::to_vec(&response)?,
            ..Default::default()
        });
    let independent = inspect.await?;
    assert_eq!(independent["mode"], "copy");
    assert_eq!(independent["parallel_required"], true);
    c.fleet
        .links
        .write()
        .await
        .insert(target.clone(), saved.clone());
    assert!(
        invoke(&c, &store, "placement-start", json!({"id":plan["id"]}))
            .await
            .is_err()
    );
    invoke(&c, &store, "placement-start", start).await?;
    assert_eq!(done(&c, &store, &plan["id"]).await?["state"], "done");
    // A reconnect after a successful deploy must not downgrade the proof
    // required to turn off the source.
    let stop = json!({"id":plan["id"],"confirm_stop":true});
    c.fleet.links.write().await.insert(target.clone(), old);
    let refused = tokio::time::timeout(
        Duration::from_secs(2),
        invoke(&c, &store, "placement-stop", stop.clone()),
    )
    .await?
    .unwrap_err();
    assert!(refused.to_string().contains(required) && rx.try_recv().is_err());
    c.fleet.links.write().await.insert(target.clone(), saved);
    for incomplete in [json!(true), json!({"verified":true,"images_verified":true})] {
        *c.second.machine.gate.publication.lock().unwrap() = Some(incomplete);
        assert!(
            invoke(&c, &store, "placement-stop", stop.clone())
                .await
                .is_err()
        );
    }
    assert_eq!(c.first.machine.gate.stops.load(O::SeqCst), 0);
    *c.second.machine.gate.publication.lock().unwrap() = None;
    assert_eq!(
        invoke(&c, &store, "placement-stop", stop).await?["state"],
        "stopped"
    );
    Ok(())
}

#[tokio::test]
async fn configuration_only_background_copy_requires_explicit_parallel_consent() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let mut config = draft();
    config["port"] = json!(0);
    let group = invoke(
        &c,
        &store,
        "placement-review",
        json!({"mode":"deploy","targets":[c.first.id,c.second.id],"config":config}),
    )
    .await?;
    assert_eq!(group["parallel_required"], true);
    assert!(
        invoke(
            &c,
            &store,
            "placement-start",
            json!({"id":group["id"],"config":config}),
        )
        .await
        .is_err()
    );
    assert!(c.first.machine.node.tasks.list().is_empty());
    assert!(c.second.machine.node.tasks.list().is_empty());
    let initial = invoke(
        &c,
        &store,
        "placement-review",
        json!({
            "mode":"deploy","targets":[c.first.id],"config":config
        }),
    )
    .await?;
    assert!(initial.get("parallel_required").is_none());
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":initial["id"],"config":config}),
    )
    .await?;
    assert_eq!(done(&c, &store, &initial["id"]).await?["state"], "done");
    let plan=invoke(&c,&store,"placement-review",json!({
        "source":c.first.id,"targets":[c.second.id],"instance":"site:prod","mode":"copy","data_ready":true
    })).await?;
    assert_eq!(plan["parallel_required"], true);
    let original = c.first.machine.node.deployment("site:prod").await?;
    let transfer = json!({"source":c.first.id,"targets":[c.second.id],"instance":"site:prod","mode":"move","data_ready":true});
    for running in [false, true] {
        let mut uncertain = original.clone();
        uncertain.runtime.running = running;
        uncertain.runtime.publication_pending = true;
        uncertain.runtime.recovery = "start".into();
        c.first
            .machine
            .node
            .db
            .save("instance:site:prod", &uncertain)
            .await?;
        assert!(
            invoke(&c, &store, "placement-review", transfer.clone())
                .await
                .is_err()
        );
        let approved = json!({"id":plan["id"], "confirm_parallel":true});
        assert!(
            invoke(&c, &store, "placement-start", approved)
                .await
                .is_err()
        );
        assert_eq!(c.second.machine.gate.calls.load(O::SeqCst), 0);
    }
    c.first
        .machine
        .node
        .db
        .save("instance:site:prod", &original)
        .await?;
    assert!(
        invoke(&c, &store, "placement-start", json!({"id":plan["id"]}))
            .await
            .is_err()
    );
    assert!(c.second.machine.node.deployments().await?.is_empty());
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":plan["id"],"confirm_parallel":true}),
    )
    .await?;
    assert_eq!(done(&c, &store, &plan["id"]).await?["state"], "done");
    assert!(
        c.first
            .machine
            .node
            .deployment("site:prod")
            .await?
            .runtime
            .running
    );
    Ok(())
}

#[tokio::test]
async fn lost_deploy_ack_requires_both_receipt_and_live_release_before_stopping_source()
-> Result<()> {
    let mut c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let source = invoke(
        &c,
        &store,
        "placement-review",
        json!({
            "mode":"deploy","targets":["local"],"config":draft()
        }),
    )
    .await?;
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":source["id"],"config":draft()}),
    )
    .await?;
    assert_eq!(done(&c, &store, &source["id"]).await?["state"], "done");
    let review = invoke(
        &c,
        &store,
        "placement-review",
        json!({
            "mode":"move","source":"local","instance":"site:prod",
            "targets":[c.first.id],"data_ready":true
        }),
    )
    .await?;
    let id = &review["id"];
    let key = review["targets"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let gate = c.first.machine.gate.clone();
    gate.armed.store(true, O::SeqCst);
    let start = json!({"id":id});
    let stop = json!({"id":id,"confirm_stop":true});
    invoke(&c, &store, "placement-start", start.clone()).await?;
    tokio::time::timeout(Duration::from_secs(8), gate.started.notified()).await?;
    c.fleet.link(&c.first.id).await?.stop.send_replace(true);
    let lost = done(&c, &store, id).await?;
    assert_eq!(lost["state"], "unknown");
    assert_eq!(lost["targets"][0]["state"], "unknown");
    assert!(lost["targets"][0].get("receipt").is_none());
    assert_eq!(
        invoke(&c, &store, "placement-start", start.clone()).await?,
        lost
    );
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    gate.resume.notify_one();
    let node = c.first.machine.node.clone();
    tokio::time::timeout(Duration::from_secs(8), async {
        while node.operation_active(&key) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let item = node.deployment("site:prod").await?;
    assert!(item.runtime.running);
    let request = key.clone();
    let (hash, record): (String, String) = node
        .db
        .run(move |conn| {
            Ok(conn.query_row(
                "SELECT fingerprint,result FROM operations WHERE id=?",
                [request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await?;
    // The presence of a running instance alone cannot acknowledge the request.
    let mut wrong: Value = serde_json::from_str(&record)?;
    wrong["ok"]["runtime"]["release"] = json!("0".repeat(32));
    let replace = |value: String| {
        let key = key.clone();
        node.db.run(move |conn| {
            assert_eq!(
                conn.execute(
                    "UPDATE operations SET result=? WHERE id=?",
                    rusqlite::params![value, key]
                )?,
                1
            );
            Ok(())
        })
    };
    replace(wrong.to_string()).await?;
    c.first.join.abort();
    let auth = c.first.config.clone();
    let agent = node.clone();
    c.first.join = tokio::spawn(async move { session(&agent, &auth).await });
    tokio::time::timeout(Duration::from_secs(8), async {
        while c.fleet.link(&c.first.id).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let query = json!({"action":"placement-deploy","payload":{"request_id":key,"id":"site:prod","fingerprint":hash}});
    let mut other = query.clone();
    other["payload"]["fingerprint"] = json!("0".repeat(64));
    assert_eq!(
        c.fleet.care_receipt(&c.first.id, &other).await?["state"],
        "unknown"
    );
    other["payload"]["fingerprint"] = json!("invalid");
    assert!(c.fleet.care_receipt(&c.first.id, &other).await.is_err());
    assert_eq!(
        invoke(&c, &store, "placements", start.clone()).await?["state"],
        "unknown"
    );
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    assert!(c.hub.node.deployment("site:prod").await?.runtime.running);
    replace(record).await?;
    let confirmed = c.fleet.care_receipt(&c.first.id, &query).await?;
    assert_eq!(
        confirmed["result"]["runtime"]["release"],
        item.runtime.release
    );
    assert!(!confirmed.to_string().contains("fixture-private-value"));
    assert!(confirmed["result"].get("config").is_none());
    let recovered = invoke(&c, &store, "placement-start", start.clone()).await?;
    assert_eq!(recovered["state"], "done");
    assert_eq!(recovered["targets"][0]["request_id"], key);
    assert_eq!(invoke(&c, &store, "placements", start).await?, recovered);
    assert_eq!(gate.calls.load(O::SeqCst), 1);
    assert_eq!(
        invoke(&c, &store, "placement-stop", stop).await?["state"],
        "stopped"
    );
    assert!(!c.hub.node.deployment("site:prod").await?.runtime.running);
    Ok(())
}

#[tokio::test]
async fn external_route_handover_requires_explicit_owner_attestation_for_exact_fresh_destination()
-> Result<()> {
    for (native, domains) in [(false, true), (true, true), (true, false)] {
        check_public_handover(native, domains).await?;
    }
    Ok(())
}

async fn check_public_handover(native: bool, domains: bool) -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let store = Placements::default();
    let mut cfg = draft();
    if native {
        cfg["method"] = json!("systemd");
        cfg["source"] = json!("web");
    }
    if domains {
        cfg["domains"] = json!(["app.example.test", "alias.example.test"]);
    } else {
        cfg["publish"] = json!(18080);
    }
    let create = invoke(
        &c,
        &store,
        "placement-review",
        json!({"mode":"deploy","targets":[c.first.id],"config":cfg}),
    )
    .await?;
    invoke(
        &c,
        &store,
        "placement-start",
        json!({"id":create["id"],"config":cfg}),
    )
    .await?;
    assert_eq!(done(&c, &store, &create["id"]).await?["state"], "done");
    let plan = invoke(
        &c,
        &store,
        "placement-review",
        json!({"mode":"move","source":c.first.id,
        "targets":[c.second.id],"instance":"site:prod","data_ready":true}),
    )
    .await?;
    let id = &plan["id"];
    invoke(&c, &store, "placement-start", json!({"id":id})).await?;
    assert_eq!(done(&c, &store, id).await?["state"], "done");
    let primary = &c.first.machine.node;
    let check = json!({"id":id,"review_stop":true});
    let stop = json!({"id":id,"confirm_stop":true});
    let response = &c.second.machine.gate.publication;
    if native {
        for incomplete in [
            json!(true),
            json!({"verified":true,"external":[],"publication":"a".repeat(64)}),
        ] {
            *response.lock().unwrap() = Some(incomplete);
            assert!(
                invoke(&c, &store, "placement-stop", stop.clone())
                    .await
                    .is_err()
            );
        }
        assert_eq!(c.first.machine.gate.stops.load(O::SeqCst), 0);
        *response.lock().unwrap() = None;
    }
    if !domains {
        assert_eq!(
            invoke(&c, &store, "placement-stop", stop).await?["state"],
            "stopped"
        );
        assert_eq!(c.first.machine.gate.stops.load(O::SeqCst), 1);
        return Ok(());
    }
    // A prior agent acknowledged only process health, not the route type.
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    let proof = |host: &str, stamp: &str| {
        json!({"verified":true,"systemd_verified":native,
        "images_verified":!native,"bindings_verified":!native,"external":[host],"publication":stamp.repeat(64)})
    };
    *response.lock().unwrap() = Some(proof("app.example.test", "a"));
    let refused = store
        .delegated_stop(&c.hub.node, &c.fleet, id.as_str().unwrap())
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("The owner") && !refused.to_string().contains("example.test")
    );
    let first = invoke(&c, &store, "placements", check.clone()).await?;
    assert_eq!(first["stop_check"]["external"], json!(["app.example.test"]));
    assert!(first["stop_check"]["expires"].as_i64().unwrap() > now());
    assert!(
        invoke(&c, &store, "placement-stop", stop.clone())
            .await
            .is_err()
    );
    let mut confirm = stop.clone();
    confirm["external_ticket"] = first["stop_check"]["ticket"].clone();
    assert!(
        invoke(&c, &store, "placement-stop", confirm.clone())
            .await
            .is_err()
    );
    confirm["confirm_external"] = json!(true);
    let next = invoke(&c, &store, "placements", check.clone()).await?;
    assert_ne!(first["stop_check"]["ticket"], next["stop_check"]["ticket"]);
    assert!(
        invoke(&c, &store, "placement-stop", confirm.clone())
            .await
            .is_err()
    );
    confirm["external_ticket"] = next["stop_check"]["ticket"].clone();
    let ordinary = invoke(&c, &store, "placements", json!({"id":id})).await?;
    assert!(ordinary["stop_check"].is_null());
    *response.lock().unwrap() = Some(proof("app.example.test", "b"));
    assert!(
        invoke(&c, &store, "placement-stop", confirm.clone())
            .await
            .is_err()
    );
    *response.lock().unwrap() = Some(proof("alias.example.test", "a"));
    assert!(
        invoke(&c, &store, "placement-stop", confirm.clone())
            .await
            .is_err()
    );
    assert!(primary.deployment("site:prod").await?.runtime.running);
    let reviewed = invoke(&c, &store, "placements", check).await?;
    confirm["external_ticket"] = reviewed["stop_check"]["ticket"].clone();
    assert_eq!(
        invoke(&c, &store, "placement-stop", confirm.clone()).await?["state"],
        "stopped"
    );
    assert!(!primary.deployment("site:prod").await?.runtime.running);
    assert!(invoke(&c, &store, "placement-stop", confirm).await.is_err());
    Ok(())
}
