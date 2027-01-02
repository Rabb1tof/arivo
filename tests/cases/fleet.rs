//! Use the real hub, SQLite, mTLS streams and command dispatcher. Only the
//! privileged executor is represented by a socket fixture.
use super::*;
use crate::{broker::Task, rollout::Rollout, update::Op};
use std::sync::atomic::{AtomicUsize, Ordering as O};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

const TARGET: &str = "99.0.0";

#[tokio::test]
async fn docker_episode_committed_after_inventory_reaches_next_snapshot() -> Result<()> {
    use crate::broker::{read_packet, write_packet};
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("executor.sock");
    let listener = UnixListener::bind(&socket)?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        Some(socket),
    );
    let (tx, mut rx) = mpsc::channel(4);
    let mut reported = None;
    send_snapshot(&node, &tx, &mut reported).await?;
    assert_eq!(rx.try_recv()?.kind, "snapshot");
    assert!(rx.try_recv().is_err());
    let id = "a".repeat(64);
    let at = now();
    let executor = async {
        loop {
            let (mut client, _) = listener.accept().await?;
            let call: Task = serde_json::from_slice(&read_packet(&mut client).await?)?;
            let data = match call {
                Task::SystemUnits => json!([]),
                Task::DeploymentIndex => json!({}),
                Task::Inventory { .. } => json!([{"name":"worker","container":id,
                    "state":"exited","image":"private-image","engine":"engine"}]),
                Task::DockerEvents { .. } => {
                    // The metrics sampler sees the new inventory while the broker is still busy.
                    let version = node.metrics.inventory_version.load(O::Acquire);
                    assert!(version > 0);
                    node.metrics.latest.send_replace(Arc::new(Snapshot {
                        inventory_version: version,
                        ..Default::default()
                    }));
                    send_snapshot(&node, &tx, &mut reported).await?;
                    let snapshot = rx.try_recv()?;
                    assert_eq!(snapshot.kind, "snapshot");
                    assert_eq!(
                        serde_json::from_slice::<Snapshot>(&snapshot.payload)?.inventory_version,
                        version
                    );
                    assert!(rx.try_recv().is_err());
                    json!({"to":at,"events":[{"ns":at * 1_000_000_000, "hash":id,
                        "name":"worker","action":"die","exit":137}]})
                }
                _ => panic!("unexpected broker request"),
            };
            write_packet(&mut client, &serde_json::to_vec(&json!({"data":data}))?).await?;
            if matches!(call, Task::DockerEvents { .. }) {
                return Ok::<(), anyhow::Error>(());
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(node.refresh_services(), executor)
    })
    .await??;
    let saved = node
        .db
        .load::<Value>(crate::docker_events::EPISODES)
        .await?
        .unwrap();
    assert_eq!(saved[0]["hash"], id);
    assert_eq!(saved[0]["count"], 1);
    send_snapshot(&node, &tx, &mut reported).await?;
    assert_eq!(rx.try_recv()?.kind, "snapshot");
    let episode = rx
        .try_recv()
        .expect("next heartbeat must deliver the committed episode");
    assert_eq!(episode.kind, "docker-episodes");
    let rows: Value = serde_json::from_slice(&episode.payload)?;
    assert_eq!(rows, saved);
    assert!(!rows.to_string().contains("private-image"));
    // The agent only knows that it queued the frame. The hub can still reject
    // its database write, without disconnecting or sending an acknowledgement.
    let hub = Store::open(Path::new(":memory:"))?;
    let agent = uuid::Uuid::new_v4().to_string();
    let key = format!("docker-episodes:{agent}");
    let (_stop, live) = watch::channel(false);
    let busy = hub.occupy_queue()?;
    let save = crate::docker_events::import_writer(&agent, &episode.payload, live.clone())?;
    assert!(hub.run(save).await.is_err());
    drop(busy);
    assert!(hub.load::<Value>(&key).await?.is_none());
    send_snapshot(&node, &tx, &mut reported).await?;
    assert_eq!(rx.try_recv()?.kind, "snapshot");
    assert!(rx.try_recv().is_err());
    node.metrics
        .latest
        .send_modify(|s| Arc::make_mut(s).inventory_version += 1);
    send_snapshot(&node, &tx, &mut reported).await?;
    assert_eq!(rx.try_recv()?.kind, "snapshot");
    let retry = rx
        .try_recv()
        .expect("next inventory must retry the rejected episode");
    assert_eq!(retry.kind, "docker-episodes");
    assert_eq!(retry.payload, episode.payload);
    hub.run(crate::docker_events::import_writer(
        &agent,
        &retry.payload,
        live,
    )?)
    .await?;
    assert_eq!(hub.load::<Value>(&key).await?, Some(saved));
    send_snapshot(&node, &tx, &mut reported).await?;
    assert_eq!(rx.try_recv()?.kind, "snapshot");
    assert!(rx.try_recv().is_err());
    // A reconnected hub still receives the saved state without another inventory scan.
    send_snapshot(&node, &tx, &mut None).await?;
    assert_eq!(rx.try_recv()?.kind, "snapshot");
    assert_eq!(rx.try_recv()?.payload, episode.payload);
    Ok(())
}

#[tokio::test]
async fn docker_episode_from_replaced_session_cannot_reopen_recovered_alert() -> Result<()> {
    let hub = Store::open(Path::new(":memory:"))?;
    let agent = uuid::Uuid::new_v4().to_string();
    let key = format!("docker-episodes:{agent}");
    let at = now();
    let mut rows = json!([{"target":"docker:worker","hash":"a".repeat(64),"check":"exit",
        "token":at * 1_000_000_000,"count":1,"first":at,"last":at,"times":[at],"resolved":null}]);
    let (old, first) = watch::channel(false);
    // Hold an accepted frame after validation but before its database write.
    let delayed = crate::docker_events::import_writer(&agent, &serde_json::to_vec(&rows)?, first)?;
    old.send_replace(true);
    let (_stop, current) = watch::channel(false);
    rows[0]["resolved"] = json!(at);
    let latest = crate::docker_events::import_writer(&agent, &serde_json::to_vec(&rows)?, current)?;
    hub.run(latest).await?;
    hub.run(delayed).await?;
    assert_eq!(hub.load::<Value>(&key).await?, Some(rows));
    Ok(())
}

#[path = "migration.rs"]
mod migration;
#[path = "placement.rs"]
mod placement;
#[derive(Default)]
struct DeploymentGate {
    legacy_systemd: std::sync::atomic::AtomicBool,
    lose_stop: std::sync::atomic::AtomicBool,
    lose_apply: std::sync::atomic::AtomicBool,
    stops: AtomicUsize,
    armed: std::sync::atomic::AtomicBool,
    publication: std::sync::Mutex<Option<Value>>,
    started: tokio::sync::Notify,
    resume: tokio::sync::Notify,
    calls: AtomicUsize,
}
struct Machine {
    _dir: tempfile::TempDir,
    node: Node,
    upgrades: Arc<AtomicUsize>,
    status_reads: Arc<AtomicUsize>,
    release_status: Arc<std::sync::Mutex<Value>>,
    migrations: Arc<migration::Counter>,
    gate: Arc<DeploymentGate>,
    socket: tokio::task::JoinHandle<()>,
}
impl Drop for Machine {
    fn drop(&mut self) {
        self.socket.abort()
    }
}
impl Machine {
    fn new(fail_first: bool) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("executor.sock");
        let listener = UnixListener::bind(&path)?;
        let node = Node::new(
            Store::open(&dir.path().join("state.db"))?,
            dir.path().into(),
            Some(path),
        );
        let upgrades = Arc::new(AtomicUsize::new(0));
        let count = upgrades.clone();
        let status_reads = Arc::new(AtomicUsize::new(0));
        let reads = status_reads.clone();
        let release_status = Arc::new(std::sync::Mutex::new(json!({})));
        let status = release_status.clone();
        let migrations = Arc::new(migration::Counter::default());
        let transfers = migrations.clone();
        let gate = Arc::new(DeploymentGate::default());
        let deployment_gate = gate.clone();
        let socket = tokio::spawn(async move {
            let mut last = "idle";
            let mut attempt = None;
            let mut active = std::collections::BTreeMap::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                let len = stream.read_u32().await.unwrap();
                assert!(len <= 1024 * 1024);
                let mut buf = vec![0; len as usize];
                stream.read_exact(&mut buf).await.unwrap();
                let call: Task = serde_json::from_slice(&buf).unwrap();
                if let Task::Migration { operation, data } = call {
                    let counters = transfers.clone();
                    tokio::spawn(async move {
                        let _ = migration::serve(stream, operation, data, counters).await;
                    });
                    continue;
                }
                if let Task::Logs { target } = &call {
                    assert!(matches!(
                        target.as_str(),
                        "systemd:weather.service" | "server:journal"
                    ));
                    let ready = br#"{"data":true}"#;
                    stream.write_u32(ready.len() as u32).await.unwrap();
                    stream.write_all(ready).await.unwrap();
                    stream
                        .write_all("INFO запись удалённой службы\n".as_bytes())
                        .await
                        .unwrap();
                    // Closing this stream simulates the end of one journal source.
                    continue;
                }
                let deployment = transfers.deployment.lock().unwrap().clone();
                if let Some(item) = &deployment {
                    active.insert(item.config.id(), item.clone());
                }
                let r = match call {
                    // A scan that reached the executor loses its reply.
                    Task::Software => continue,
                    Task::ExportLogs {
                        target,
                        lines,
                        language,
                    } => json!({"target":target,"lines":lines,"language":language}),
                    Task::DeploymentIndex => json!(
                        active
                            .iter()
                            .map(|(key, item): (&String, &crate::deploy::Deployment)| {
                                (key, item.fingerprint().unwrap())
                            })
                            .collect::<std::collections::BTreeMap<_, _>>()
                    ),
                    Task::ReadDeployment { id, fingerprint } => {
                        assert_eq!(active[&id].fingerprint().unwrap(), fingerprint);
                        json!(active[&id])
                    }
                    Task::Preview { config, create } => {
                        assert!(create);
                        assert!(!active.contains_key(&config.id()));
                        let revision = if config.repo.is_empty() {
                            String::new()
                        } else if fail_first {
                            "b".repeat(40)
                        } else {
                            "a".repeat(40)
                        };
                        let mut result = json!({"changes":[{"service":"api"}],"hash":"a".repeat(64),"missing":[],"revision":revision});
                        if config.method == crate::deploy::Method::Systemd
                            && !deployment_gate.legacy_systemd.load(O::SeqCst)
                        {
                            result["systemd_verification"] = json!(true);
                        }
                        result
                    }
                    Task::Deploy {
                        config,
                        create,
                        preview,
                        ..
                    } => {
                        assert!(create.is_some());
                        deployment_gate.calls.fetch_add(1, O::SeqCst);
                        if deployment_gate.armed.swap(false, O::SeqCst) {
                            deployment_gate.started.notify_one();
                            deployment_gate.resume.notified().await;
                        }
                        if config.method == crate::deploy::Method::Compose {
                            assert_eq!(preview, Some("a".repeat(64)));
                        }
                        if fail_first {
                            let packet = br#"{"error":"application unavailable"}"#;
                            stream.write_u32(packet.len() as u32).await.unwrap();
                            stream.write_all(packet).await.unwrap();
                            continue;
                        }
                        let k = config.id();
                        let result = crate::deploy::Deployment {
                            config: *config,
                            runtime: crate::deploy::Runtime {
                                release: uuid::Uuid::new_v4().simple().to_string(),
                                revision: create.unwrap(),
                                running: true,
                                changed: now(),
                                ..Default::default()
                            },
                        };
                        assert!(active.insert(k, result.clone()).is_none());
                        json!(result)
                    }
                    Task::Inventory { .. } if deployment.is_some() => {
                        let running = deployment.unwrap().runtime.running;
                        json!([{"name":"shop-web","container":"0".repeat(64),"image":"sample:1",
                            "state":if running{"running"}else{"exited"}}])
                    }
                    Task::Inventory { .. } | Task::SystemUnits => json!([]),
                    Task::CheckWorkerSource { id, identity } => {
                        let item = &active[&id];
                        assert_eq!(item.config.port, 0);
                        json!(crate::placement::identity(item).unwrap() == identity)
                    }
                    Task::CheckInstance {
                        id,
                        release,
                        expected_config,
                    } => {
                        assert_eq!(active[&id].runtime.release, release);
                        assert_eq!(active[&id].config_version(), expected_config);
                        deployment_gate
                            .publication
                            .lock()
                            .unwrap()
                            .clone()
                            .unwrap_or_else(|| {
                                let native=active[&id].config.method==crate::deploy::Method::Systemd;
                                json!({"verified":active[&id].runtime.running,
                                "systemd_verified":native,"images_verified":!native,"bindings_verified":!native})
                            })
                    }
                    Task::Lifecycle {
                        id,
                        action: crate::deploy::Change::Stop,
                    } => {
                        let item = active.get_mut(&id).unwrap();
                        item.runtime.running = false;
                        deployment_gate.stops.fetch_add(1, O::SeqCst);
                        if deployment_gate.lose_stop.load(O::SeqCst) {
                            continue;
                        }
                        json!(item)
                    }
                    Task::Update {
                        action: Op::Status, ..
                    } => {
                        let mut result = json!({"current":if last=="done"{TARGET}else{env!("CARGO_PKG_VERSION")},"configured":true,"available":TARGET,"last":{"state":last,"time":now()-15,"request_id":attempt}});
                        reads.fetch_add(1, O::SeqCst);
                        let custom = status.lock().unwrap().clone();
                        if custom["slow"] == true {
                            tokio::time::sleep(Duration::from_secs(4)).await;
                        }
                        for (key, value) in custom.as_object().unwrap() {
                            result[key] = value.clone();
                        }
                        result
                    }
                    Task::Update {
                        action: Op::Apply,
                        expected,
                        request_id,
                        ..
                    } => {
                        assert_eq!(expected.as_deref(), Some(TARGET));
                        assert!(request_id.is_some() && request_id != attempt);
                        attempt = request_id;
                        let n = count.fetch_add(1, O::SeqCst);
                        last = if n == 0 && fail_first {
                            "reverted"
                        } else {
                            "done"
                        };
                        if deployment_gate.lose_apply.swap(false, O::SeqCst) {
                            // Accepted by the executor. The mTLS agent must
                            // propagate the missing reply, not retry Apply.
                            continue;
                        }
                        json!({"state":"queued","request_id":attempt})
                    }
                    _ => panic!("unexpected privileged operation"),
                };
                let bytes = serde_json::to_vec(&json!({"data":r})).unwrap();
                stream.write_u32(bytes.len() as u32).await.unwrap();
                stream.write_all(&bytes).await.unwrap();
            }
        });
        Ok(Self {
            _dir: dir,
            node,
            upgrades,
            status_reads,
            release_status,
            migrations,
            gate,
            socket,
        })
    }
    fn count(&self) -> usize {
        self.upgrades.load(O::SeqCst)
    }
}
struct Agent {
    machine: Machine,
    config: Arc<AgentConfig>,
    join: tokio::task::JoinHandle<Result<()>>,
    id: String,
}
impl Drop for Agent {
    fn drop(&mut self) {
        self.join.abort()
    }
}
async fn add(f: &Fleet, addr: SocketAddr, name: &str, fail: bool) -> Result<Agent> {
    let request=f.manage("invite",json!({"address":addr.to_string(),"local":true,"name":name,"control":true,"updates":true})).await?;
    let encoded = request["code"].as_str().unwrap();
    let config = enroll(
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?,
        true,
        true,
    )
    .await?;
    let id = config.id.clone();
    let m = Machine::new(fail)?;
    let server = m.node.clone();
    let config = Arc::new(config);
    let auth = config.clone();
    let join = tokio::spawn(async move { session(&server, &auth).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.link(&id).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(Agent {
        machine: m,
        config,
        join,
        id,
    })
}
struct Cluster {
    hub: Machine,
    fleet: Fleet,
    first: Agent,
    second: Agent,
}
impl Cluster {
    async fn new(hub_fails: bool, agents_fail: bool) -> Result<Self> {
        let hub = Machine::new(hub_fails)?;
        let fleet = Fleet::new(hub.node.db.clone());
        let addr = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let mut a = add(&fleet, addr, "a", agents_fail).await?;
        let mut b = add(&fleet, addr, "b", agents_fail).await?;
        // The dashboard enumerates registered devices in persistent ID order.
        if a.id > b.id {
            std::mem::swap(&mut a, &mut b);
        }
        Ok(Self {
            hub,
            fleet,
            first: a,
            second: b,
        })
    }
    fn driver(&self) -> Rollout {
        Rollout::new(self.hub.node.clone(), self.fleet.clone())
    }
    async fn plan(&self) -> Result<Rollout> {
        let r = self.driver();
        let v = r
            .call(
                "start-release",
                json!({"version":TARGET,"ids":[self.second.id,self.first.id,"local"]}),
            )
            .await?;
        assert_eq!(v["plan"]["steps"][0]["id"], "local");
        assert_eq!(v["plan"]["steps"][1]["id"], self.first.id);
        Ok(r)
    }
    fn counts(&self) -> [usize; 3] {
        [
            self.hub.count(),
            self.first.machine.count(),
            self.second.machine.count(),
        ]
    }
}
#[tokio::test]
async fn hub_rollback_pauses_both_agents() -> Result<()> {
    let c = Cluster::new(true, false).await?;
    let r = c.plan().await?;
    assert!(
        r.call("start-release", json!({"version":TARGET,"ids":["local"]}))
            .await
            .is_err()
    );
    assert!(r.tick().await?);
    assert!(r.tick().await?);
    assert!(!r.tick().await?);
    let status = r.call("release", json!({})).await?;
    assert_eq!(status["plan"]["steps"][0]["state"], "reverted");
    assert_eq!(c.counts(), [1, 0, 0]);
    Ok(())
}
#[tokio::test]
async fn agent_failure_pauses_next_and_retry_skips_updated_hub() -> Result<()> {
    let c = Cluster::new(false, true).await?;
    let first = c.plan().await?;
    assert!(first.tick().await?);
    drop(first);
    // Simulate process re-creation with the same database while the hub updates.
    let r = c.driver();
    for _ in 0..3 {
        assert!(r.tick().await?)
    }
    assert!(!r.tick().await?);
    let status = r.call("release", json!({})).await?;
    assert_eq!(status["plan"]["steps"][0]["state"], "done");
    assert_eq!(status["plan"]["steps"][1]["state"], "reverted");
    assert_eq!(status["plan"]["steps"][2]["state"], "waiting");
    assert_eq!(c.counts(), [1, 1, 0]);
    let plan = &status["plan"];
    let retry = json!({"plan_id":plan["id"],"version":plan["version"],"generation":plan["generation"],
        "track":plan["track"],"step":1,"server":plan["steps"][1]["id"]});
    for (field, stale) in [
        ("plan_id", json!(uuid::Uuid::new_v4())),
        ("server", json!("local")),
        ("track", json!("stable")),
        ("step", json!(2)),
        ("version", json!("0.0.1")),
        ("generation", json!(19)),
    ] {
        let mut bad = retry.clone();
        bad[field] = stale;
        assert!(r.call("retry-release", bad).await.is_err());
        assert_eq!(r.call("release", json!({})).await?["plan"], *plan);
    }
    r.call("retry-release", retry.clone()).await?;
    for _ in 0..4 {
        assert!(r.tick().await?)
    }
    assert_eq!(c.counts(), [1, 2, 1]);
    assert!(r.call("retry-release", retry).await.is_err());
    let next = r.call("release", json!({})).await?;
    let current = &next["plan"];
    assert_ne!(plan["generation"], current["generation"]);
    r.call("retry-release", json!({"plan_id":current["id"],"version":current["version"],
        "generation":current["generation"],"track":current["track"],"step":2,"server":current["steps"][2]["id"]})).await?;
    for _ in 0..2 {
        assert!(r.tick().await?)
    }
    assert!(!r.tick().await?);
    assert_eq!(c.counts(), [1, 2, 2]);
    Ok(())
}
#[tokio::test]
async fn remote_apply_losing_its_reply_is_reconciled_after_hub_restart() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let rollout = c.plan().await?;
    c.first.machine.gate.lose_apply.store(true, O::SeqCst);
    for _ in 0..3 {
        assert!(rollout.tick().await?);
    }
    let pending = c.hub.node.db.load::<Value>("rollout").await?.unwrap();
    let step = &pending["steps"][1];
    assert_eq!(step["id"], c.first.id);
    assert_eq!(step["state"], "applying");
    assert!(step["request_id"].is_string());
    assert_eq!(c.counts(), [1, 1, 0]);
    drop(rollout);
    let reads = c.first.machine.status_reads.load(O::SeqCst);
    assert!(c.driver().tick().await?);
    assert_eq!(c.first.machine.status_reads.load(O::SeqCst), reads + 1);
    let after = c.hub.node.db.load::<Value>("rollout").await?.unwrap();
    assert_eq!(after["steps"][1]["state"], "done");
    assert_eq!(after["steps"][1]["request_id"], step["request_id"]);
    assert_eq!(after["steps"][2]["state"], "waiting");
    assert_eq!(c.counts(), [1, 1, 0]);
    Ok(())
}

#[tokio::test]
async fn disconnected_agent_does_not_get_a_queued_action() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let r = c.plan().await?;
    for _ in 0..2 {
        r.tick().await?;
    }
    c.fleet.manage("revoke", json!({"id":c.first.id})).await?;
    assert!(r.tick().await?);
    assert!(!r.tick().await?);
    assert_eq!(c.counts(), [1, 0, 0]);
    assert!(r.call("retry-release", json!({})).await.is_err());
    Ok(())
}
#[tokio::test]
async fn join_timeout_describes_the_actual_destination_without_exposing_the_invitation()
-> Result<()> {
    let mut code: Invitation = serde_json::from_value(json!({
        "address":"edge.example.test:9542","ca":"test-ca","secret":"test-only-secret","expires":now()+60
    }))?;
    assert!(!code.local);
    for local in [false, true] {
        code.local = local;
        let timeout = join_tcp_error(&code, std::io::ErrorKind::TimedOut);
        let refused = join_tcp_error(&code, std::io::ErrorKind::ConnectionRefused);
        let other = join_tcp_error(&code, std::io::ErrorKind::NotConnected);
        for (tag, tunnel, check, refusal) in [
            ("en", "local tunnel", "Check IP address", "refused"),
            ("de", "lokalen Tunnel", "IP-Adresse prüfen", "abgelehnt"),
            ("ru", "локальный туннель", "Проверить IP", "отклонил"),
        ] {
            crate::language::resolve("cli", tag)
                .scope(async {
                    for error in [&timeout, &refused, &other] {
                        let message = error.to_string();
                        assert!(message.contains(&code.address) && message.contains("TCP"));
                        assert_eq!(message.contains(tunnel), local);
                        assert_eq!(message.contains(check), !local);
                        let body = crate::problem::payload(error, 400).to_string();
                        assert!(!body.contains(&code.secret) && !body.contains(&code.ca));
                    }
                    assert!(timeout.to_string().contains("10 "));
                    assert!(
                        refused.to_string().contains(refusal)
                            && !refused.to_string().contains("10 ")
                    );
                })
                .await;
        }
    }
    for invalid in [
        "host\nsecret:8732",
        "user:credential@host:8732",
        "host/path:8732",
        "host:8732?secret",
    ] {
        assert!(Fleet::invitation_port(invalid).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn expired_invite_is_rejected_before_connection() -> Result<()> {
    let invite = Invitation {
        address: "127.0.0.1:1".into(),
        local: true,
        ca: String::new(),
        secret: String::new(),
        expires: now() - 1,
    };
    assert!(
        enroll(invite, true, true)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("expired")
    );
    Ok(())
}
#[tokio::test]
async fn monitoring_and_update_grants_are_separate() {
    assert!(!Fleet::at_least("0.10.0-rc.1", (0, 11, 0)));
    assert!(Fleet::at_least("0.11.0-rc.1", (0, 11, 0)));
    assert!(!Fleet::at_least("0.11.0", (0, 11, 1)));
    assert!(Fleet::at_least("0.11.1-rc.1", (0, 11, 1)));
    assert!(!Fleet::at_least("0.16.0-rc.1", (0, 17, 0)));
    assert!(Fleet::at_least("0.17.0-rc.1", (0, 17, 0)));
    for data in [
        json!({"action":"save","verify_account":true}),
        json!({"action":"save","defer_host":true}),
        json!({"action":"confirm-host"}),
        json!({"action":"repositories","private":true}),
        json!({"action":"repositories","page":2}),
    ] {
        assert!(Fleet::needs_git_verification(&data));
    }
    assert!(!Fleet::needs_git_verification(&json!({"action":"refs"})));
    assert!(!Fleet::needs_git_verification(
        &json!({"action":"save","kind":"registry"})
    ));
    for version in ["0.9.9", "0.3.3", "unknown"] {
        assert!(!Fleet::supports_storage(version));
    }
    for version in ["0.10.0-rc.1", "0.10.0", "1.0.0"] {
        assert!(Fleet::supports_storage(version));
    }
    for op in [
        "overview",
        "history",
        "traffic",
        "services",
        "usage",
        "events",
        "projects",
        "unit-info",
        "code-profiles",
        "disk-overview",
        "disk-history",
    ] {
        assert!(Fleet::allowed(op, false, false), "{op}");
    }
    for op in [
        "save-rule",
        "client-list",
        "client-issue",
        "package-requirements",
        "dependency-plan",
        "deploy",
        "lifecycle",
        "service-config",
        "service-restart",
        "cleanup-run",
        "unit-apply",
        "personal-preview",
        "disk-mount",
        "disk-scan",
        "disk-devices",
        "system-update",
        "bind-domains",
    ] {
        assert!(!Fleet::allowed(op, false, true), "{op}");
    }
    assert!(Fleet::allowed("deploy", true, false));
    assert!(!Fleet::allowed("system-update", true, false));
    assert!(Fleet::allowed("system-update", true, true));
}

#[tokio::test]
async fn remote_log_frames_cross_mtls_and_drop_releases_the_subscription() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let agent = &c.first;
    let service = crate::services::Service {
        id: "systemd:weather.service".into(),
        name: "weather.service".into(),
        kind: "systemd".into(),
        running: true,
        description: "sample".into(),
        state: "running".into(),
        autostart: String::new(),
        stack: String::new(),
        managed_by: None,
        group: Default::default(),
        docker: None,
        policy: Default::default(),
    };
    agent.machine.node.services.all.write().await.push(service);
    let link = c.fleet.link(&agent.id).await?;
    assert!(!Fleet::allowed("log-export", false, false));
    assert!(Fleet::allowed("service-log-export", false, false));
    for (op, target) in [
        ("log-export", "server:journal"),
        ("service-log-export", "systemd:weather.service"),
    ] {
        for tag in ["de", "en", "ru"] {
            let data = json!({"target":target,"lines":500,"_arivo_language":"unsupported"});
            let value = crate::language::resolve("panel", tag)
                .scope(c.fleet.call(&agent.id, op, &data))
                .await?;
            assert_eq!(value, json!({"target":target,"lines":500,"language":tag}));
            assert_eq!(data["_arivo_language"], "unsupported");
        }
    }
    let mut reader = c.fleet.log(&agent.id, "systemd:weather.service").await?;
    let row = tokio::time::timeout(Duration::from_secs(5), reader.next())
        .await?
        .unwrap();
    assert_eq!(row.text, "INFO запись удалённой службы\n");
    assert!(!row.gap && !row.end);
    let end = tokio::time::timeout(Duration::from_secs(5), reader.next())
        .await?
        .unwrap();
    assert!(end.end);
    drop(reader);
    assert!(link.logs.lock().unwrap().is_empty());
    let mut journal = c.fleet.log(&agent.id, "server:journal").await?;
    let record = tokio::time::timeout(Duration::from_secs(5), journal.next())
        .await?
        .unwrap();
    assert_eq!(record.text, "INFO запись удалённой службы\n");
    drop(journal);
    assert!(link.logs.lock().unwrap().is_empty());
    let subscribe = |tag| {
        crate::language::resolve("panel", tag)
            .scope(c.fleet.log(&agent.id, "systemd:missing.service"))
    };
    let (en, ru, de) = tokio::try_join!(subscribe("en"), subscribe("ru"), subscribe("de"))?;
    for (mut reader, expected) in [
        (en, "Service not found"),
        (ru, "Сервис не найден"),
        (de, "Dienst nicht gefunden"),
    ] {
        let result = tokio::time::timeout(Duration::from_secs(5), reader.next())
            .await?
            .unwrap();
        assert!(result.end && result.text.is_empty());
        assert_eq!(result.error, expected);
        assert_eq!(result.error_key, "server.ops.service_missing");
    }
    assert!(link.logs.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn remote_actions_record_the_authenticated_panel_peer_and_resist_client_spoofing()
-> Result<()> {
    let c = Cluster::new(false, false).await?;
    let agent = &c.first;
    let trace = crate::trace::Trace::from_peer(Some("192.0.2.77".parse()?), "Firefox/120");
    let payload = json!({"request_id":uuid::Uuid::new_v4().to_string(),"minutes":5,
        "_arivo_request":{"ip":"198.51.100.1","login":"fake"}});
    trace
        .scope(async {
            crate::trace::Trace::user("operator");
            c.fleet.call(&agent.id, "save-storage", &payload).await
        })
        .await?;
    let event = agent
        .machine
        .node
        .db
        .events(Some("service".into()), 1)
        .await?
        .remove(0);
    assert_eq!(event["ip"], "192.0.2.77");
    assert_eq!(event["login"], "operator");
    assert_eq!(event["client"], "Firefox");
    assert_eq!(event["outcome"], "done");
    assert!(!event.to_string().contains("fake"));
    Ok(())
}

#[tokio::test]
async fn broken_invitation_record_does_not_expose_database_details_to_a_peer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let fleet = Fleet::new(db.clone());
    let invitation = random_token(32);
    db.save(&format!("invite:{}", digest(&invitation)), &"broken")
        .await?;
    let error = fleet
        .enroll(Request::new(Frame {
            payload: invitation.into_bytes(),
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::Internal);
    assert_eq!(error.message(), "Could not communicate with the node");
    assert_eq!(db.list::<Device>("device:").await?.len(), 0);
    Ok(())
}

#[tokio::test]
async fn scheduled_snapshot_only_defers_before_the_agent_dispatches() -> Result<()> {
    let c = Cluster::new(false, false).await?;
    let id = &c.first.id;
    let hold = c.first.machine.node.checks.acquire().await?;
    let request = json!({"defer_if_busy":true});
    assert_eq!(
        c.fleet.call(id, "software-snapshot", &request).await?,
        json!({"deferred":"checks"})
    );
    assert!(
        c.fleet
            .call(id, "software-snapshot", &json!({}))
            .await
            .is_err()
    );
    drop(hold);
    assert!(
        c.fleet
            .call(id, "software-snapshot", &request)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn remote_deploy_cursor_survives_an_empty_tail_and_offline_gap() -> Result<()> {
    use crate::notify::{Rules, remote_activity};
    let c = Cluster::new(false, false).await?;
    let node = &c.first.id;
    let rules: Rules = serde_json::from_value(json!({"routes":{"deploy":["webhook"]}}))?;
    let db = &c.hub.node.db;
    db.save(
        "channels",
        &json!({
            "channels":{"webhook":{"enabled":true}}, "rules":{(node):rules}
        }),
    )
    .await?;
    remote_activity(db, &c.fleet, node, "box", &rules).await?;
    db.run(|c| {
        for _ in 0..64 {
            c.execute(
                "INSERT INTO deliveries(ts,channel,node,message,state,due,tries)
                VALUES(1,'webhook','local','old','waiting',1,0)",
                [],
            )?;
        }
        Ok(())
    })
    .await?;
    let source = &c.first.machine.node.db;
    source.audit("deploy", "held by full queue").await?;
    remote_activity(db, &c.fleet, node, "box", &rules).await?;
    source.audit("project", "while hub offline").await?;
    let db = Store::open(&c.hub._dir.path().join("state.db"))?;
    db.run(|db| {
        db.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
        Ok(())
    })
    .await?;
    for _ in 0..2 {
        remote_activity(&db, &c.fleet, node, "box", &rules).await?;
    }
    let messages: String = db
        .run(|db| {
            Ok(db.query_row(
                "SELECT group_concat(message) FROM deliveries WHERE state='waiting'",
                [],
                |r| r.get(0),
            )?)
        })
        .await?;
    assert_eq!(messages.matches("held by full queue").count(), 1);
    assert_eq!(messages.matches("while hub offline").count(), 1);
    Ok(())
}

#[tokio::test]
async fn per_agent_alerts_do_not_mix_traffic_or_deployment_events() -> Result<()> {
    use crate::notify::{Notifications, Rules, remote_activity};
    let c = Cluster::new(false, false).await?;
    let rules: Rules = serde_json::from_value(json!({
        "routes":{"deploy":["webhook"],"load":["mail"],"urgent":["discord"]},"traffic_gb":1
    }))?;
    let db = &c.hub.node.db;
    db.save("channels", &json!({
        "channels":{"webhook":{"enabled":true},"mail":{"enabled":true},"discord":{"enabled":true}},
        "rules":{(c.first.id.clone()):rules,(c.second.id.clone()):rules}
    })).await?;
    let channels = Notifications::default();
    let before = channels.call(&c.hub.node, "channels", json!({})).await?;
    for (channel, language) in [("mail", "de"), ("discord", "ru")] {
        channels
            .call(
                &c.hub.node,
                "channel-set",
                json!({"channel":channel, "config":{"language":language,"language_revision":before["channels"][channel]["language_revision"]}}),
            )
            .await?;
    }
    for agent in [&c.first, &c.second] {
        let local = &agent.machine.node;
        let mut sample = Snapshot {
            ts: now(),
            ..Default::default()
        };
        sample.host.interface = "ens3".into();
        local.metrics.latest.send_replace(Arc::new(sample));
        local.db.audit("deploy", "old release").await?;
        remote_activity(db, &c.fleet, &agent.id, "example", &rules).await?;
    }
    let first = &c.first.machine.node;
    first.db.audit("project", "release on A").await?;
    c.second
        .machine
        .node
        .db
        .audit("error", "issue on B")
        .await?;
    first
        .db
        .run(|conn| {
            conn.execute(
                "INSERT INTO daily VALUES(?1,'ens3',900000000,100000000)",
                [now() / 86400 * 86400],
            )?;
            Ok(())
        })
        .await?;
    for _ in 0..2 {
        remote_activity(db, &c.fleet, &c.first.id, "A", &rules).await?;
        remote_activity(db, &c.fleet, &c.second.id, "B", &rules).await?;
    }
    let entries = Notifications::default()
        .call(&c.hub.node, "deliveries", json!({}))
        .await?;
    let rows = entries.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (node, channel, language, header, detail) in [
        (
            &c.first.id,
            "webhook",
            "en",
            "Project change · A",
            "release on A",
        ),
        (
            &c.first.id,
            "mail",
            "de",
            "A · Datenvolumen erreicht",
            "Limit  1 GB",
        ),
        (&c.second.id, "discord", "ru", "Ошибка · B", "issue on B"),
    ] {
        let row = rows
            .iter()
            .find(|d| d["node"] == *node && d["channel"] == channel)
            .unwrap();
        assert_eq!(row["language"], language);
        let message = row["message"].as_str().unwrap();
        assert!(
            message.starts_with(header) && message.contains(detail),
            "{channel} · {message}"
        );
    }
    assert!(first.db.load::<Value>("channels").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn telegram_selected_agent_uses_its_own_metrics_history_projects_traffic_and_events()
-> Result<()> {
    use crate::metrics::{Host, Snapshot, Usage};
    let c = Cluster::new(false, false).await?;
    let hub = &c.hub.node;
    let agent = &c.first.machine.node;
    let local = Snapshot {
        ts: now(),
        host: Host {
            name: "hub-only".into(),
            cores: 1,
            ..Default::default()
        },
        usage: Usage {
            cpu: Some(10.),
            ..Default::default()
        },
        ..Default::default()
    };
    hub.metrics.latest.send_replace(Arc::new(local));
    let remote = Arc::new(Snapshot {
        ts: now(),
        host: Host {
            name: "edge-real".into(),
            cores: 3,
            total: 2 << 30,
            capacity: 16 << 30,
            interface: "ens0".into(),
            ..Default::default()
        },
        usage: Usage {
            cpu: Some(50.),
            ram: Some(1 << 30),
            disk: Some(3 << 30),
            ..Default::default()
        },
        services: [(
            "docker:edge-task".to_owned(),
            Usage {
                ram: Some(1 << 28),
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    });
    let edge = &c.first.id;
    agent.metrics.latest.send_replace(remote.clone());
    c.fleet.link(edge).await?.last.send_replace(remote);
    let name = c.fleet.device(edge).await?.name;
    agent.db.run(|db|{
        db.execute("INSERT INTO daily VALUES(?1,'ens0',805306368,268435456)",[now()/86400*86400])?;
        for i in 1..=35 {
            db.execute("INSERT INTO samples(resolution,ts,series,cpu,ram,disk,elapsed) VALUES (60,?,'host',50,100,200,60)",[now()/60*60-i*60])?;
        }
        Ok(())
    }).await?;
    let item = crate::deploy::Deployment {
        config: serde_json::from_value(
            json!({"project":"edge","instance":"prod","method":"docker","source":"app:edge","env":{"KEY":"edge-env-private"}}),
        )?,
        runtime: crate::deploy::Runtime {
            running: true,
            targets: vec!["docker:edge-task".into()],
            ..Default::default()
        },
    };
    agent.db.save("instance:edge:prod", &item).await?;
    for kind in ["alert", "deploy", "security"] {
        agent.db.audit(kind, format!("only-edge-{kind}")).await?;
        hub.db.audit(kind, format!("hub-only-{kind}")).await?;
    }
    crate::notify::Notifications::check_connected_bot(hub, &c.fleet, edge, &name).await
}

#[tokio::test]
async fn installer_prerelease_checks_each_remote_pin_before_queue_and_before_dispatch() -> Result<()>
{
    let c = Cluster::new(false, false).await?;
    let driver = c.driver();
    let target = "99.0.0-rc.3";
    *c.hub.release_status.lock().unwrap() = json!({"official":true,"pinned":true,"pinned_version":target,"available":target,"prerelease_supported":true});
    *c.first.machine.release_status.lock().unwrap() = json!({"official":true,"pinned":true,
        "available":target,"checked_track":"installed","pinned_version":"0.11.0-rc.1"});
    *c.second.machine.release_status.lock().unwrap() =
        json!({"official":false,"pinned":false,"prerelease_supported":false});
    let view = driver.call("release", json!({})).await?;
    let nodes = view["nodes"].as_array().unwrap();
    let first = nodes.iter().find(|r| r["id"] == c.first.id).unwrap();
    assert_eq!(first["track_reason_key"], "server.rollout.different_pin");
    assert!(
        first["track_reason"]
            .as_str()
            .unwrap()
            .contains("Prereleases")
    );
    for (tag, text) in [("ru", "Предрелизы"), ("de", "Vorabversionen")] {
        let reply = crate::language::resolve("panel", tag)
            .scope(driver.call("release", json!({})))
            .await?;
        let row = reply["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == c.first.id)
            .unwrap();
        assert!(row["track_reason"].as_str().unwrap().contains(text));
        for key in [
            "id",
            "version",
            "track_unsupported",
            "track_reason_key",
            "update_available",
        ] {
            assert_eq!(row[key], first[key]);
        }
        assert!(reply["plan"].is_null());
        assert_eq!(c.counts(), [0, 0, 0]);
    }
    assert!(first["track_unsupported"] == true && first["update_available"] == false);
    assert!(
        nodes
            .iter()
            .any(|r| r["id"] == c.second.id && r["update_available"] == true)
    );
    let payload = json!({"version":target,"ids":["local",c.first.id],"track":"installed","accept_prerelease":true});
    assert!(
        driver
            .call("start-release", payload.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("Prereleases")
    );
    assert!(driver.call("release", json!({})).await?["plan"].is_null());
    // Simulate an interrupted queue produced before this guard existed.
    c.hub
        .node
        .db
        .save(
            "rollout",
            &json!({"version":target,"track":"installed",
        "steps":[{"id":c.first.id,"name":"old pin","state":"waiting","since":0,"message":""}]}),
        )
        .await?;
    assert!(!driver.tick().await?);
    driver.call("release", json!({})).await?;
    let saved: Value = c.hub.node.db.load("rollout").await?.unwrap();
    for (tag, label) in [
        ("en", "Prereleases"),
        ("ru", "Предрелизы"),
        ("de", "Vorabversionen"),
    ] {
        let view = crate::language::resolve("panel", tag)
            .scope(driver.call("release", json!({})))
            .await?;
        let step = &view["plan"]["steps"][0];
        assert_eq!(step["state"], "failed");
        assert_eq!(
            step["labels"]["message"]["key"],
            "server.rollout.different_pin"
        );
        assert!(step["message"].as_str().unwrap().contains(label));
        assert_eq!(
            c.hub.node.db.load::<Value>("rollout").await?.unwrap(),
            saved
        );
    }
    assert!(
        driver
            .call("retry-release", json!({"accept_prerelease":true}))
            .await
            .is_err()
    );
    assert_eq!(c.counts(), [0, 0, 0]);
    *c.first.machine.release_status.lock().unwrap() =
        json!({"official":true,"pinned":true,"pinned_version":target});
    let next = driver.call("start-release", payload).await?;
    assert_eq!(next["plan"]["steps"][1]["id"], c.first.id);
    // A changed installer source invalidates the waiting step too.
    *c.first.machine.release_status.lock().unwrap() = json!({"official":true,"pinned":false});
    let mut plan = next["plan"].clone();
    plan["steps"][0]["state"] = json!("done");
    c.hub.node.db.save("rollout", &plan).await?;
    assert!(!driver.tick().await?);
    let response = driver
        .call("release-track", json!({"track":"prerelease"}))
        .await?;
    assert!(response["release"]["available"].is_null());
    *c.hub.release_status.lock().unwrap() =
        json!({"official":true,"pinned":true,"available":target,"checked_track":"prerelease"});
    let rejected = driver
        .call(
            "start-release",
            json!({"version":target,"ids":["local",c.second.id],
        "track":"prerelease","accept_prerelease":true}),
        )
        .await
        .unwrap_err();
    assert!(
        rejected
            .to_string()
            .contains("does not support prereleases")
    );
    let selected = driver
        .call(
            "start-release",
            json!({"version":target,"ids":["local",c.first.id],
        "track":"prerelease","accept_prerelease":true}),
        )
        .await?;
    assert_eq!(selected["plan"]["track"], "prerelease");
    assert_eq!(c.counts(), [0, 0, 0]);
    Ok(())
}

#[tokio::test]
async fn prerelease_status_only_probes_candidates_and_waits_for_slow_agents_in_parallel()
-> Result<()> {
    let c = Cluster::new(false, false).await?;
    let driver = c.driver();
    let local = env!("CARGO_PKG_VERSION");
    *c.hub.release_status.lock().unwrap() = json!({"official":true,"prerelease_supported":true,
        "available":local,"checked_track":"prerelease"});
    driver
        .call("release-track", json!({"track":"prerelease"}))
        .await?;
    for agent in [&c.first, &c.second] {
        assert_eq!(agent.machine.status_reads.load(O::SeqCst), 0);
        *agent.machine.release_status.lock().unwrap() = json!({"slow":true});
    }
    *c.hub.release_status.lock().unwrap() = json!({"official":true,"prerelease_supported":true,
        "available":"99.0.0-rc.3","checked_track":"prerelease"});
    let result = tokio::time::timeout(
        Duration::from_millis(3600),
        driver.call("release", json!({})),
    )
    .await??;
    assert_eq!(result["nodes"][0]["update_available"], true);
    for agent in [&c.first, &c.second] {
        assert_eq!(agent.machine.status_reads.load(O::SeqCst), 1);
        let row = result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == agent.id)
            .unwrap();
        assert_eq!(row["update_available"], false);
        assert!(crate::util::field(row, "track_reason").contains("connection"));
    }
    assert_eq!(c.counts(), [0, 0, 0]);
    Ok(())
}
