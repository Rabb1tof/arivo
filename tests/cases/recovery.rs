use super::*;
use crate::broker::Task;
use crate::store::Store;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};
fn deployment() -> Result<Deployment> {
    let config: Config = serde_json::from_value(
        json!({"project":"api","instance":"prod","method":"docker","repo":"https://example.org/studio/api.git","source":"Dockerfile","branch":"dev"}),
    )?;
    config.validate()?;
    Ok(Deployment {
        config,
        runtime: Runtime {
            release: uuid::Uuid::new_v4().simple().to_string(),
            running: true,
            targets: vec!["docker:api".into()],
            revision: "a".repeat(40),
            changed: now(),
            ..Default::default()
        },
    })
}
async fn packet(listener: &UnixListener) -> Result<(tokio::net::UnixStream, Task)> {
    let (mut client, _) = listener.accept().await?;
    let mut buf = vec![0; client.read_u32().await? as usize];
    client.read_exact(&mut buf).await?;
    Ok((client, serde_json::from_slice(&buf)?))
}
async fn respond(mut client: tokio::net::UnixStream, data: Value) -> Result<()> {
    let bytes = serde_json::to_vec(&json!({"data":data}))?;
    client.write_u32(bytes.len() as u32).await?;
    client.write_all(&bytes).await?;
    Ok(())
}

#[tokio::test]
async fn first_project_list_uses_live_targets_before_background_discovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let socket = dir.path().join("broker.sock");
    let listener = UnixListener::bind(&socket)?;
    let mut live = deployment()?;
    live.runtime.running = false;
    let mut stopped = deployment()?;
    stopped.config.instance = "stopped".into();
    stopped.runtime.targets = vec!["docker:stopped".into()];
    db.save("instance:api:prod", &live).await?;
    db.save("instance:api:stopped", &stopped).await?;
    let node = Node::new(db, dir.path().to_owned(), Some(socket));

    // The updater can hold the executor lock during the first discovery.
    // The first browser request after it completes must not see an empty cache.
    let mut scans = 0;
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        for _ in 0..2 {
            let query = node.call("projects", json!({}));
            tokio::pin!(query);
            let rows = loop {
                let (client, task) = tokio::select! {
                    reply = &mut query => break reply?,
                    incoming = packet(&listener) => incoming?,
                };
                let data = match task {
                    Task::DeploymentIndex => json!({
                        "api:prod":live.fingerprint()?,
                        "api:stopped":stopped.fingerprint()?,
                    }),
                    Task::SystemUnits => json!([]),
                    Task::Inventory { .. } => {
                        scans += 1;
                        json!([
                            {"name":"api","container":"a".repeat(64),"state":"running"},
                            {"name":"stopped","container":"b".repeat(64),"state":"exited"}
                        ])
                    }
                    _ => panic!("unexpected broker request"),
                };
                respond(client, data).await?;
            };
            let rows = rows.as_array().unwrap();
            assert_eq!(rows.len(), 2);
            for (id, running) in [("api:prod", true), ("api:stopped", false)] {
                let app = rows.iter().find(|row| row["id"] == id).unwrap();
                assert_eq!(app["runtime"]["running"], running, "{id}");
            }
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    assert_eq!(scans, 1, "the second request should reuse the inventory");
    Ok(())
}

#[tokio::test]
async fn domain_change_waits_for_background_recovery_but_not_for_another_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let socket = dir.path().join("broker.sock");
    let listener = UnixListener::bind(&socket)?;
    let node = Node::new(db, dir.path().to_owned(), Some(socket));
    let mut item = deployment()?;
    item.config.port = 8080;
    let id = item.config.id();
    let read = node.deployments();
    tokio::pin!(read);
    let request =
        json!({"id":id, "domains":["new.example.org"],"expected_config":item.config_version()});

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let (index, task) = tokio::select! {
            _ = &mut read => panic!("read skipped pending recovery"),
            incoming = packet(&listener) => incoming?,
        };
        assert!(matches!(task, Task::DeploymentIndex));
        let write = node.project_call("bind-domains", request.clone());
        tokio::pin!(write);
        tokio::select! {
            biased;
            result = &mut write => panic!("write rejected during recovery: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        respond(index, json!({(id.clone()):item.fingerprint()?})).await?;
        let (client, task) = tokio::select! {
            _ = &mut read => panic!("recovery skipped manifest"),
            incoming = packet(&listener) => incoming?,
        };
        assert!(matches!(task, Task::ReadDeployment { .. }));
        respond(client, json!(item)).await?;
        assert_eq!(read.await?.len(), 1);
        let (client, task) = tokio::select! {
            result = &mut write => panic!("no bind request: {result:?}"),
            incoming = packet(&listener) => incoming?,
        };
        let Task::Bind {
            domains,
            expected_config,
            ..
        } = task
        else {
            panic!("expected bind")
        };
        assert_eq!(expected_config, item.config_version());
        assert_eq!(domains, ["new.example.org"]);
        let error = node
            .project_call("bind-domains", request)
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.task.bind"
        );
        item.config.domains = domains;
        respond(client, json!(item)).await?;
        assert_eq!(write.await?["domains"], json!(["new.example.org"]));
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    Ok(())
}

#[tokio::test]
async fn after_broker_commit_failed_sqlite_write_must_be_reconciled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = Store::open(&root.join("db"))?;
    let socket = root.join("mock.sock");
    let listener = UnixListener::bind(&socket)?;
    let n = Node::new(db.clone(), root.to_owned(), Some(socket.clone()));
    db.run(|c|Ok(c.execute_batch("CREATE TRIGGER simulate_full BEFORE INSERT ON kv WHEN NEW.k LIKE 'instance:%' BEGIN SELECT RAISE(FAIL,'test disk full'); END;")?)).await?;
    let d = deployment()?;
    let request = json!({"config":d.config,"request_id":uuid::Uuid::new_v4()});
    let write = async {
        let (client, task) = packet(&listener).await?;
        assert!(matches!(task, Task::DeploymentIndex));
        respond(client, json!(crate::runtime::deployment_index(root)?)).await?;
        let (client, task) = packet(&listener).await?;
        assert!(matches!(task, Task::Deploy { .. }));
        std::fs::create_dir_all(crate::runtime::control_dir(root, &d))?;
        crate::runtime::save(root, &d)?;
        respond(client, json!(d)).await
    };
    let (response, done) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(n.call("deploy", request), write)
    })
    .await?;
    done?;
    let error = response.unwrap_err();
    assert!(
        error.to_string().contains("Reconcile the instance state")
            && error
                .chain()
                .any(|e| e.to_string().contains("test disk full")),
        "{error:#}"
    );
    let public = crate::problem::executor_reply(&error);
    assert_eq!(public["presentation"]["key"], "server.deploy.database");
    assert!(!public.to_string().contains("test disk full"));
    let de = crate::language::resolve("panel", "de")
        .scope(async { crate::problem::from_executor(&public).unwrap().to_string() })
        .await;
    assert!(de.contains("Instanzzustand"));
    db.run(|c| Ok(c.execute_batch("DROP TRIGGER simulate_full")?))
        .await?;
    drop(n);
    drop(db);
    let n = Node::new(
        Store::open(&root.join("db"))?,
        root.to_owned(),
        Some(socket),
    );
    let refresh = async {
        let (mut inventory, mut deployment) = (false, false);
        while !inventory || !deployment {
            let (client, t) = packet(&listener).await?;
            match t {
                Task::SystemUnits => respond(client, json!([])).await?,
                Task::Inventory { .. } => {
                    inventory = true;
                    respond(client,json!([{"name":"api","container":"a".repeat(64),"state":"running","image":"fixture"}])).await?;
                }
                Task::DeploymentIndex => {
                    respond(client, json!(crate::runtime::deployment_index(root)?)).await?
                }
                Task::ReadDeployment { id, fingerprint } => {
                    let active = crate::runtime::active(root, &id)?;
                    assert_eq!(active.fingerprint()?, fingerprint);
                    respond(client, json!(active)).await?;
                    deployment = true;
                }
                _ => panic!("unexpected task"),
            }
        }
        Ok::<(), anyhow::Error>(())
    };
    let (res, ok) = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        tokio::join!(n.refresh_services(), refresh)
    })
    .await?;
    res?;
    ok?;
    assert!(
        n.services
            .all
            .read()
            .await
            .iter()
            .any(|s| s.id == "docker:api"
                && s.running
                && s.managed_by.as_deref() == Some("api:prod"))
    );
    assert_eq!(
        crate::runtime::active(root, "api:prod")?.runtime.release,
        d.runtime.release
    );
    let live = n.call("projects", json!({})).await?;
    assert_eq!(
        live.as_array().unwrap().len(),
        1,
        "active.json exists, running service discovered but projects empty"
    );
    Ok(())
}
#[tokio::test]
async fn refresh_replaces_a_stale_snapshot_and_honors_only_explicit_deletions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = Store::open(&root.join("db"))?;
    let socket = root.join("broker.sock");
    let listener = UnixListener::bind(&socket)?;
    let mut active = deployment()?;
    active
        .config
        .env
        .insert("SETTING".into(), "new-value".into());
    std::fs::create_dir_all(crate::runtime::control_dir(root, &active))?;
    crate::runtime::save(root, &active)?;
    db.save("instance:api:prod", &deployment()?).await?;
    for (removed, missing) in [(false, false), (false, true), (true, true)] {
        let state = crate::runtime::state_dir(root, "api:prod");
        if missing && !removed {
            std::fs::remove_file(state.join("active.json"))?;
        }
        if removed {
            std::fs::write(state.join("removed"), "api:prod")?;
        }
        let n = Node::new(db.clone(), root.to_owned(), Some(socket.clone()));
        let broker = async {
            let (client, task) = packet(&listener).await?;
            assert!(matches!(task, Task::DeploymentIndex));
            respond(client, json!(crate::runtime::deployment_index(root)?)).await?;
            if !missing {
                let (client, task) = packet(&listener).await?;
                assert!(matches!(task, Task::ReadDeployment { .. }));
                respond(client, json!(active)).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (items, ok) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(n.deployments(), broker)
        })
        .await?;
        ok?;
        let items = items?;
        assert_eq!(items.is_empty(), removed);
        if !removed {
            assert_eq!(items[0].config.env["SETTING"], "new-value");
            assert!(!items[0].exposed().to_string().contains("new-value"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn deleting_last_git_instance_forgets_only_its_hook_and_pending_pushes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let n = Node::new(db.clone(), dir.path().to_owned(), None);
    let prod = deployment()?;
    let mut dev = deployment()?;
    dev.config.instance = "dev".into();
    let mut image = deployment()?;
    image.config.instance = "manual".into();
    image.config.repo.clear();
    let mut other = deployment()?;
    other.config.project = "api-extra".into();
    for item in [&prod, &dev, &image, &other] {
        db.save(&format!("instance:{}", item.config.id()), item)
            .await?;
    }
    for name in ["api", "api-extra"] {
        let hook = Hook {
            project: name.into(),
            id: random_token(18),
            key: random_token(32),
            rule: Rule {
                mode: "existing".into(),
                watch: vec!["prod".into()],
                ..Default::default()
            },
        };
        db.save(&format!("hook:{name}"), &hook).await?;
        db.save(&format!("pending-push:{name}"), &json!({"project":name}))
            .await?;
    }
    n.forget_instance(&prod).await?;
    let hook: Hook = db.load("hook:api").await?.unwrap();
    assert_eq!(hook.rule.mode, "off");
    assert!(hook.rule.watch.is_empty());
    assert!(n.deployment("api:prod").await.is_err());
    n.forget_instance(&dev).await?;
    assert!(db.load::<Hook>("hook:api").await?.is_none());
    assert!(db.load::<Value>("pending-push:api").await?.is_none());
    assert_eq!(
        db.load::<Hook>("hook:api-extra").await?.unwrap().rule.watch,
        ["prod"]
    );
    assert!(db.load::<Value>("pending-push:api-extra").await?.is_some());
    assert_eq!(n.deployments().await?.len(), 2);
    assert_eq!(
        n.deployment("api:manual").await?.runtime.release,
        image.runtime.release
    );
    Ok(())
}

#[tokio::test]
async fn remove_instance_rejects_missing_choice_and_stale_confirmation_before_executor()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let n = Node::new(db.clone(), dir.path().to_owned(), None);
    let prod = deployment()?;
    db.save("instance:api:prod", &prod).await?;
    let valid = json!({"id":"api:prod","confirmation":"api:prod","expected_release":prod.runtime.release,
        "expected_changed":prod.runtime.changed,"previous_domains":[],"delete_data":false,
        "expected_publish":0,"expected_others":[]});
    for (field, invalid, expected) in [
        (
            "confirmation",
            json!("api:dev"),
            "server.deploy.confirm_removal",
        ),
        ("delete_data", json!("false"), "server.deploy.data"),
        (
            "expected_release",
            json!("other"),
            "server.deploy.remove_changed",
        ),
        (
            "expected_publish",
            json!(18080),
            "server.deploy.remove_changed",
        ),
        (
            "expected_others",
            json!(["dev"]),
            "server.deploy.remove_changed",
        ),
        (
            "expected_changed",
            json!(prod.runtime.changed - 1),
            "server.deploy.remove_changed",
        ),
        (
            "previous_domains",
            json!(["old.test"]),
            "server.deploy.remove_changed",
        ),
    ] {
        for value in [None, Some(invalid)] {
            let mut request = valid.clone();
            if let Some(value) = value {
                request[field] = value;
            } else {
                request.as_object_mut().unwrap().remove(field);
            }
            let error = n
                .project_call("remove-instance", request)
                .await
                .unwrap_err();
            assert_eq!(
                crate::problem::presentation(&error).unwrap().key,
                expected,
                "{field}: {error}"
            );
        }
    }
    for old in [
        json!({"id":"api:prod","action":"remove"}),
        json!({"id":"api:prod","action":"remove","delete_data":true}),
    ] {
        assert!(
            n.project_call("lifecycle", old)
                .await
                .unwrap_err()
                .to_string()
                .contains("stopped child instance")
        );
    }
    assert_eq!(
        n.deployment("api:prod").await?.fingerprint()?,
        prod.fingerprint()?
    );
    Ok(())
}

#[tokio::test]
async fn retry_after_cancelled_git_delivery_must_not_disappear() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let db = Store::open(&root.join("db"))?;
    let socket = root.join("mock.sock");
    let listener = UnixListener::bind(&socket)?;
    let n = Node::new(db.clone(), root.to_owned(), Some(socket));
    let h = Hook {
        project: "api".into(),
        id: random_token(18),
        key: random_token(32),
        rule: Rule {
            mode: "existing".into(),
            watch: vec!["prod".into()],
            ..Default::default()
        },
    };
    db.save("hook:api", &h).await?;
    let mut d = deployment()?;
    d.config.repo = "ssh://git@code.example.org:2222/studio/mobile/api.git".into();
    db.save("instance:api:prod", &d).await?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("x-gitlab-event", "Push Hook".parse()?);
    headers.insert("x-gitlab-token", h.key.parse()?);
    let body = serde_json::to_vec(
        &json!({"project":{"git_http_url":"https://code.example.org/git/studio/mobile/api.git",
            "git_ssh_url":d.config.repo, "path_with_namespace":"studio/mobile/api"},
            "ref":"refs/heads/dev","after":"b".repeat(40)}),
    )?;
    let receive = async {
        loop {
            let (client, t) = packet(&listener).await?;
            match t {
                Task::DeploymentIndex => respond(client, json!({})).await?,
                Task::SystemUnits => respond(client, json!([])).await?,
                Task::Inventory { .. } => return Ok::<_, anyhow::Error>(client),
                _ => panic!("no work should have started"),
            }
        }
    };
    let hold = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::select! {
         r=n.webhook(&h.id,&headers,&body)=>panic!("unexpected response {r:?}"),
         stream=receive=>stream
        }
    })
    .await??;
    assert!(n.tasks.list().is_empty());
    let pending = n.webhook(&h.id, &headers, &body).await?;
    assert_eq!(pending["queued"], true);
    let inventory =
        json!([{"name":"api","container":"a".repeat(64),"state":"running","image":"fixture"}]);
    respond(hold, inventory.clone()).await?;
    let finish = async {
        let (client, task) = packet(&listener).await?;
        let Task::Deploy { check, .. } = task else {
            bail!("expected one deploy")
        };
        let revision = "b".repeat(40);
        assert_eq!(check, Some(crate::versions::git_check(&d, &revision)));
        let mut next = d.clone();
        next.runtime.revision = revision.clone();
        next.runtime.release = uuid::Uuid::new_v4().simple().to_string();
        respond(client, json!(next)).await?;
        loop {
            let (client, t) = packet(&listener).await?;
            match t {
                Task::SystemUnits => respond(client, json!([])).await?,
                Task::Inventory { .. } => {
                    respond(client, inventory).await?;
                    break;
                }
                _ => panic!("unexpected second job"),
            }
        }
        let guard = n.jobs.acquire().await?;
        assert_eq!(
            n.db.load::<Deployment>("instance:api:prod")
                .await?
                .unwrap()
                .runtime
                .revision,
            revision
        );
        drop(guard);
        let done = n.webhook(&h.id, &headers, &body).await?;
        assert_eq!(done["duplicate"], true);
        assert_eq!(done["queued"], false);
        assert_eq!(n.tasks.list().len(), 1);
        let other = serde_json::to_vec(&json!({"project":{
            "git_http_url":"https://code.example.org/git/studio/web/api.git",
            "git_ssh_url":"ssh://git@code.example.org:2222/studio/web/api.git",
            "path_with_namespace":"studio/web/api"},"ref":"refs/heads/dev","after":"c".repeat(40)}))?;
        let ignored = n.webhook(&h.id, &headers, &other).await?;
        assert_eq!(ignored["failed"], true);
        assert_eq!(n.tasks.list().len(), 1);
        Ok::<(), anyhow::Error>(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), finish).await??;
    Ok(())
}

#[tokio::test]
async fn returning_to_an_old_git_revision_is_not_a_repeat_of_the_original_delivery() -> Result<()> {
    for identified in [true, false] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let db = Store::open(&root.join("db"))?;
        let socket = root.join("events.sock");
        let listener = UnixListener::bind(&socket)?;
        let node = Node::new(db.clone(), root.to_owned(), Some(socket));
        let hook = Hook {
            project: "api".into(),
            id: random_token(18),
            key: random_token(32),
            rule: Rule {
                mode: "existing".into(),
                watch: vec!["prod".into()],
                ..Default::default()
            },
        };
        let mut current = deployment()?;
        db.save("hook:api", &hook).await?;
        db.save("instance:api:prod", &current).await?;
        let mut applications = 0;
        for (index, sha, duplicate) in [
            (1, "b", false),
            (2, "c", false),
            (3, "b", false),
            (3, "b", true),
        ] {
            let revision = sha.repeat(40);
            let mut headers = axum::http::HeaderMap::new();
            headers.insert("x-gitlab-event", "Push Hook".parse()?);
            headers.insert("x-gitlab-token", hook.key.parse()?);
            if identified {
                headers.insert("x-gitlab-event-uuid", format!("event-{index}").parse()?);
            }
            let body = serde_json::to_vec(&json!({"project":{"git_http_url":current.config.repo},
              "ref":"refs/heads/dev","after":revision}))?;
            let payload = forward_push(&hook.id, &headers, &body);
            let reply = tokio::time::timeout(std::time::Duration::from_secs(4), async {
                let request = node.forwarded_push(&payload);
                tokio::pin!(request);
                loop {
                    tokio::select! {
                        answer = &mut request => break answer,
                        message = packet(&listener) => {
                            let (client, task) = message?;
                            let result = match task {
                                Task::DeploymentIndex => json!({}),
                                Task::SystemUnits => json!([]),
                                Task::Inventory { .. } => json!([{"name":"api","container":"a".repeat(64),"state":"running","image":"fixture"}]),
                                Task::Deploy {check, automatic_from, guard_launch, ..} => {
                                    assert!(!duplicate && guard_launch);
                                    assert_eq!(automatic_from.as_deref(), Some("api:prod"));
                                    assert_eq!(check, Some(crate::versions::git_check(&current, &revision)));
                                    applications += 1;
                                    current.runtime.revision = revision.clone();
                                    current.runtime.release = uuid::Uuid::new_v4().simple().to_string();
                                    json!(current)
                                }
                                _ => bail!("Unexpected action while replaying a delivery"),
                            };
                            respond(client, result).await?;
                        }
                    }
                }
            }).await??;
            assert_eq!(reply["duplicate"] == true, duplicate);
            assert_eq!(reply["updated"], if duplicate { 0 } else { 1 });
            assert_eq!(
                node.deployment("api:prod").await?.runtime.revision,
                revision
            );
        }
        assert_eq!(applications, 3);
        assert!(node.db.list::<Value>("pending-push:").await?.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn failed_update_invalidates_a_mid_switch_snapshot_even_when_the_manifest_is_unchanged()
-> Result<()> {
    for restored in [true, false] {
        let home = tempfile::tempdir()?;
        let db = Store::open(&home.path().join("db"))?;
        let socket = home.path().join("broker.sock");
        let listener = UnixListener::bind(&socket)?;
        let mut original = deployment()?;
        original.config.method = Method::Compose;
        original.config.repo.clear();
        original.config.branch.clear();
        original.config.source = "compose.yaml".into();
        original.config.service = "web".into();
        db.save("instance:api:prod", &original).await?;
        let node = Node::new(db, home.path().to_owned(), Some(socket));
        let mut inventory_reads = 0;
        let mut mutations = 0;
        let run = async {
            let request = json!({"id":"api:prod","release":original.runtime.release,"request_id":uuid::Uuid::new_v4(),
                "expires":now()+600,"plan":"fixture","confirm":true});
            assert!(
                node.project_call("dependency-apply", request)
                    .await
                    .is_err()
            );
            for _ in 0..2 {
                let items = node.call("projects", json!({})).await?;
                assert_eq!(items[0]["runtime"]["release"], original.runtime.release);
                assert_eq!(items[0]["runtime"]["running"], restored);
            }
            Ok::<(), anyhow::Error>(())
        };
        let fake = async {
            loop {
                let (mut client, task) = packet(&listener).await?;
                match task {
                    Task::DeploymentIndex => {
                        respond(client, json!({"api:prod":original.fingerprint()?})).await?
                    }
                    Task::DependencyUpdate { .. } => {
                        mutations += 1;
                        // Background discovery sampled the interval between Stop
                        // and the restoration of the previous release.
                        node.services.all.write().await.clear();
                        node.services.sources.write().await.mark_complete();
                        node.metrics.inventory_version.store(1, Ordering::Release);
                        let msg = serde_json::to_vec(&json!({"error":"Сбой переключения"}))?;
                        client.write_u32(msg.len() as u32).await?;
                        client.write_all(&msg).await?;
                    }
                    Task::SystemUnits => respond(client, json!([])).await?,
                    Task::Inventory { .. } => {
                        inventory_reads += 1;
                        respond(client,json!([{"name":"api","container":"a".repeat(64),"state":if restored{"running"}else{"exited"}}])).await?;
                    }
                    _ => panic!("unexpected request while reconciling services"),
                }
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        };
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            tokio::select! {result=run=>result,result=fake=>result}
        })
        .await??;
        assert_eq!((mutations, inventory_reads), (1, 1));
    }
    Ok(())
}

#[tokio::test]
async fn obsolete_publication_is_refused_by_editor_api_and_locked_executor_even_for_same_release()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let node = Node::new(Store::open(&root.join("db"))?, root.into(), None);
    let mut before = deployment()?;
    before.config.port = 8080;
    before.config.publish = 18080;
    before.config.domains = vec!["old.example.test".into()];
    let stamp = before.config_version();
    assert_eq!(before.exposed()["config_version"], stamp);
    let mut live = before.clone();
    live.config.domains.clear();
    live.config.publish = 0;
    assert_ne!(stamp, live.config_version());
    assert_eq!(before.runtime.release, live.runtime.release);
    node.db.save("instance:api:prod", &live).await?;
    std::fs::create_dir_all(crate::runtime::control_dir(root, &live))?;
    crate::runtime::save(root, &live)?;
    let mut draft = json!({"edit":true,"merge_env":true,"config":before.config});
    draft["config"]["env"] = json!({"VARIABLE":"changed"});
    for op in ["preview", "deploy"] {
        let error = node.project_call(op, draft.clone()).await.unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.deploy.stale"
        );
        assert!(
            error.to_string().contains("Instance settings changed"),
            "{error}"
        );
    }
    draft["expected_config"] = json!(stamp);
    for op in ["preview", "deploy"] {
        let error = node.project_call(op, draft.clone()).await.unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.deploy.stale"
        );
        assert!(
            error.to_string().contains("Instance settings changed"),
            "{error}"
        );
    }
    let stale = crate::runtime::deploy(
        root,
        before.config.clone(),
        None,
        None,
        None,
        crate::runtime::Launch {
            manual_create: false,
            automatic_from: None,
            guard_launch: false,
            reviewed_builds: None,
            reviewed_state: None,
            expected_config: Some(&stamp),
        },
    )
    .await
    .unwrap_err();
    for (tag, part) in [
        ("en", "Instance settings changed"),
        ("ru", "Настройки инстанса изменились"),
        ("de", "Instanzeinstellungen"),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                assert!(stale.to_string().contains(part), "{stale}");
            })
            .await;
    }
    assert!(
        crate::runtime::bind_addresses(
            root,
            "api:prod",
            crate::runtime::BindingReview {
                config: &stamp,
                direct_running: None
            },
            before.config.domains.clone(),
            18080,
            false,
            false
        )
        .await
        .is_err()
    );
    let latest = crate::runtime::active(root, "api:prod")?;
    assert_eq!(latest.fingerprint()?, live.fingerprint()?);
    let mut partial: Config = serde_json::from_value(
        json!({"project":"api","instance":"prod","method":"docker","source":"app:1"}),
    )?;
    before.edit_publication(&mut partial, &json!({"config":{"env":{"NEW":"value"}}}))?;
    assert_eq!(partial.publication(), before.config.publication());
    let mut explicit = live.config.clone();
    before.edit_publication(
        &mut explicit,
        &json!({"expected_config":stamp,"config":{"domains":[],"publish":0}}),
    )?;
    assert!(explicit.domains.is_empty() && explicit.publish == 0);
    Ok(())
}
