use super::*;
use crate::{broker::Task, deploy::Runtime, store::Store};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

#[test]
fn old_releases_exclude_current_previous_and_three_latest_even_after_rollback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let applications = root.join("apps");
    let mut releases = vec![];
    for n in 0..6 {
        let config = serde_json::from_value(json!({
            "project":"site", "instance":"prod","method":"systemd","source":"app",
            "version":format!("v{n}")
        }))?;
        let item = Deployment {
            config,
            runtime: Runtime {
                changed: now() - (60 - n) * 86400,
                release: uuid::Uuid::new_v4().simple().to_string(),
                ..Default::default()
            },
        };
        let meta = root
            .join("instances")
            .join(item.config.runtime())
            .join(&item.runtime.release);
        let work = applications
            .join(item.config.runtime())
            .join(&item.runtime.release);
        fs::create_dir_all(&meta)?;
        fs::create_dir_all(&work)?;
        crate::util::write_atomic(&work.join("app"), "cached build", 0o500)?;
        fs::write(meta.join("manifest.json"), serde_json::to_vec(&item)?)?;
        releases.push(item);
    }
    let mut current = releases[0].clone();
    current.runtime.previous = Some(releases[1].runtime.release.clone());
    let store = root.join("instances").join(current.config.runtime());
    fs::write(store.join("active.json"), serde_json::to_vec(&current)?)?;
    fs::create_dir(root.join("system"))?;
    let key = current.config.runtime();
    fs::write(
        root.join("system").join(format!("{key}.service")),
        format!(
            "# Managed by Arivo\nExecStart=/bin/sh {APPS}/{key}/{}.sh\n",
            current.runtime.release
        ),
    )?;
    let abandoned = store.join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir(&abandoned)?;
    fs::File::open(&abandoned)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400))?;
    let data = root.join("database.sqlite");
    fs::write(&data, "must stay")?;
    let rules = Policy {
        selected: [true; 4],
        ..Default::default()
    };
    let items = file_candidates(root, &applications, &rules)?;
    assert_eq!(items.len(), 2);
    let release = items.iter().find(|r| r.kind == 3).unwrap();
    assert_eq!(release.name, "site:prod · v2");
    assert_eq!(release.paths.len(), 2);
    assert!(release.bytes > 0);
    assert!(
        items
            .iter()
            .any(|r| r.kind == 2 && r.paths == [abandoned.clone()])
    );
    let old_work = applications.join(&key).join(&releases[2].runtime.release);
    let interrupted = applications.join(&key).join(abandoned.file_name().unwrap());
    fs::create_dir(&interrupted)?;
    for folder in [&old_work, &interrupted] {
        fs::write(folder.join("state.sqlite"), "keep")?;
        assert!(remove_native(folder).is_err());
    }
    let mut protected = 0;
    let keep = discover_files(
        root,
        &applications,
        &rules,
        &mut vec![],
        &mut protected,
        &mut Positions::default(),
    )?;
    assert!(keep.is_empty());
    assert_eq!(protected, 2);
    for folder in [&old_work, &interrupted] {
        assert_eq!(fs::read(folder.join("state.sqlite"))?, b"keep");
    }
    assert!(old_work.join("app").exists());
    fs::remove_file(old_work.join("state.sqlite"))?;
    remove_native(&old_work)?;
    assert!(!old_work.exists());
    assert!(total(&store, 0, &mut 1, &mut Sha256::new()).is_err());
    assert_eq!(fs::read_to_string(data)?, "must stay");
    Ok(())
}

#[tokio::test]
async fn deep_build_is_visited_only_when_its_category_is_selected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let owner = "deep:prod";
    let project = root
        .join("instances")
        .join(crate::runtime::workload_id(owner));
    let rel = project.join(uuid::Uuid::new_v4().simple().to_string());
    let mut deepest = rel.clone();
    for _ in 0..40 {
        deepest.push("d");
    }
    fs::create_dir_all(deepest)?;
    fs::write(project.join("owner"), "deep:prod\ndocker")?;
    fs::create_dir(root.join("archives"))?;
    let log = root.join("archives/a.log.old");
    fs::write(&log, b"saved")?;
    for path in [&rel, &log] {
        fs::File::open(path)?.set_modified(
            std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400),
        )?;
    }
    let mut rules = Policy {
        selected: [true, false, false, false],
        ..Default::default()
    };
    assert_eq!(execute(root, rules.clone(), None).await?["count"], 1);
    rules.selected[2] = true;
    let error = execute(root, rules, None).await.unwrap_err();
    let body = crate::problem::executor_reply(&error);
    assert_eq!(body["presentation"]["key"], "server.ops.release_dir");
    let received = crate::problem::from_executor(&body).unwrap();
    let release = rel.file_name().unwrap().to_str().unwrap();
    for (tag, text) in [
        ("en", "too large"),
        ("ru", "Слишком большой"),
        ("de", "zu groß"),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let message = received.to_string();
                assert!(
                    message.contains(owner) && message.contains(release) && message.contains(text),
                    "{message}"
                );
            })
            .await;
    }
    assert!(rel.is_dir() && log.is_file());
    Ok(())
}

#[tokio::test]
async fn scheduled_report_and_auto_cleanup_run_once_per_slot_even_after_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let socket = root.join("cleanup.sock");
    let server = UnixListener::bind(&socket)?;
    let store = Store::open(&root.join("db"))?;
    let node = || Node::new(store.clone(), root.into(), Some(socket.clone()));
    let file = root.join("cache/expired.part");
    fs::create_dir(root.join("cache"))?;
    fs::write(&file, b"temporary")?;
    fs::File::open(&file)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400))?;
    let backup = root.join("cache/snapshot.backup");
    fs::write(&backup, b"backup")?;
    // Exercise the real API, scheduler, broker wire format and cleanup engine.
    // Substitute only the privileged socket listener and its root directory.
    let broker_root = root.to_path_buf();
    let worker = tokio::spawn(async move {
        let mut actions = vec![];
        for _ in 0..4 {
            let (mut client, _) = server.accept().await?;
            let n = client.read_u32().await?;
            let mut input = vec![0; n as usize];
            client.read_exact(&mut input).await?;
            let (rules, confirm) = match serde_json::from_slice(&input)? {
                Task::Permissions => {
                    let response = serde_json::to_vec(
                        &json!({"data":{"enabled":["cleanup","auto-cleanup"]}}),
                    )?;
                    client.write_u32(response.len() as u32).await?;
                    client.write_all(&response).await?;
                    continue;
                }
                Task::Cleanup {
                    rules,
                    confirm: None,
                } => (rules, None),
                Task::AutoCleanup { rules, confirm, .. } if rules.automatic() => {
                    (rules, Some(confirm))
                }
                _ => bail!("unexpected operation"),
            };
            actions.push((rules.mode.clone(), confirm.is_some()));
            let output = execute(&broker_root, rules, confirm).await?;
            let response = serde_json::to_vec(&json!({"data":output}))?;
            client.write_u32(response.len() as u32).await?;
            client.write_all(&response).await?;
        }
        Ok::<_, anyhow::Error>(actions)
    });
    let ts = 86400 + 3600;
    let mut rules = Policy {
        weekday: 0,
        hour: 4,
        minute: 0,
        ..Default::default()
    };
    node().cleanup_at(ts).await?;
    rules.mode = "report".into();
    node()
        .maintenance("save-cleanup", json!({"policy":rules}))
        .await?;
    // Keep the activation time on the same simulated clock as the ticks.
    store.save("cleanup-since", &(ts - 90)).await?;
    node().cleanup_at(ts - 60).await?;
    node().cleanup_at(ts).await?;
    node().cleanup_at(ts + 10).await?;
    assert!(file.is_file());
    let report = store.events(Some("cleanup".into()), 1).await?;
    assert_eq!(report[0]["presentation"]["key"], "server.clean_run.report");
    let caption = crate::language::Text::from_server(&report[0]["presentation"]).unwrap();
    assert!(
        caption
            .render(crate::language::resolve("panel", "ru"))
            .starts_with("Отчёт")
    );
    assert_eq!(report[0]["message"], caption.english());
    rules.mode = "auto".into();
    node()
        .maintenance("save-cleanup", json!({"policy":rules}))
        .await?;
    store.save("cleanup-since", &(ts + 120)).await?;
    node().cleanup_at(ts + 86400).await?;
    node().cleanup_at(ts + 86401).await?;
    assert!(!file.exists());
    assert_eq!(fs::read(backup)?, b"backup");
    assert_eq!(
        worker.await??,
        vec![
            ("report".into(), false),
            ("auto".into(), false),
            ("auto".into(), true)
        ]
    );
    let events = store.events(Some("cleanup".into()), 10).await?;
    assert_eq!(
        events
            .iter()
            .filter(|v| v["presentation"]["key"] == "server.clean_run.auto")
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_saved_revision_retires_both_manual_approvals_and_a_late_auto_job_never_deletes()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cache = root.join("cache");
    fs::create_dir(&cache)?;
    for name in ["file.tmp", "second.tmp"] {
        fs::File::create(cache.join(name))?.set_modified(
            std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 86400),
        )?;
    }
    let mut policy = Policy {
        approval: Some(uuid::Uuid::new_v4()),
        ..Default::default()
    };
    let original = execute(root, policy.clone(), None).await?;
    let list = Some(vec![field(&original["items"][0], "id").to_owned()]);
    let subset = selected(root, policy.clone(), None, list.clone()).await?;
    assert_eq!(subset["snapshot"], original["confirmed"]);
    policy.approval = Some(uuid::Uuid::new_v4());
    assert!(
        execute(
            root,
            policy.clone(),
            Some(field(&original, "confirmed").into())
        )
        .await
        .is_err()
    );
    assert!(
        selected(
            root,
            policy.clone(),
            Some(field(&subset, "confirmed").into()),
            list
        )
        .await
        .is_err()
    );
    assert!(Policy::submitted(&json!(policy)).is_err());
    policy.mode = "auto".to_owned();
    policy.approval = None;
    let plan = execute(root, policy.clone(), None).await?;
    let stopped = before_deadline(
        root,
        policy,
        Some(field(&plan, "confirmed").into()),
        None,
        Some(now()),
    )
    .await?;
    assert_eq!(stopped["expired"], true);
    assert_eq!(fs::read_dir(cache)?.count(), 2);
    Ok(())
}

#[tokio::test]
async fn docker_cleanup_seeks_past_protected_images_and_confirms_one_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let release = root.join("instances").join("arivo-fixture").join("release");
    fs::create_dir_all(&release)?;
    let id = |n: u32| format!("sha256:{n:064x}");
    let listing =
        |range: std::ops::RangeInclusive<u32>| range.map(id).collect::<Vec<_>>().join("\n");
    fs::write(root.join("images"), listing(1..=501))?;
    let pins = (1..=500)
        .map(|i| (format!("svc{i}"), id(i)))
        .collect::<BTreeMap<_, _>>();
    let manifest = release.join("compose-images.json");
    fs::write(&manifest, serde_json::to_vec(&pins)?)?;
    fs::write(
        root.join("docker.sh"),
        r#"
set -eu
case "$1 $2" in
  'image ls') cat "$FIXTURE/images";;
  'ps --all') echo "$5" >> "$FIXTURE/lookups"; test ! -f "$FIXTURE/used" || echo container;;
  'image inspect') echo '2020-01-01T00:00:00Z 8192';;
  'image rm') test "$3" = --no-prune; echo "$4" >> "$FIXTURE/deleted";;
  *) exit 17;;
esac
"#,
    )?;
    crate::runtime::lifecycle_tests::SANDBOX
        .scope(root.into(), async {
            let policy = Policy {
                selected: [false, true, false, false],
                ..Default::default()
            };
            let one = execute(root, policy.clone(), None).await?;
            assert_eq!(one["count"], 1);
            assert_eq!(one["items"][0]["id"], id(501));
            assert_eq!(one["incomplete"], false);
            assert_eq!(fs::read_to_string(root.join("lookups"))?.lines().count(), 1);
            let confirm = Some(field(&one, "confirmed").to_owned());
            fs::write(release.join("image"), id(999))?;
            assert!(execute(root, policy.clone(), confirm).await.is_err());
            assert!(!root.join("deleted").exists());
            fs::write(release.join("image"), "broken")?;
            assert!(execute(root, policy.clone(), None).await.is_err());
            fs::remove_file(release.join("image"))?;
            fs::write(&manifest, br#"{"web":"sha256:truncated"}"#)?;
            assert!(execute(root, policy.clone(), None).await.is_err());
            fs::write(&manifest, serde_json::to_vec(&pins)?)?;

            // A whole scan window may be in use. Continue even with no visible rows.
            fs::write(root.join("images"), listing(1..=565))?;
            fs::write(root.join("used"), "")?;
            let first = execute(root, policy.clone(), None).await?;
            assert_eq!(first["count"], 0);
            assert_eq!(first["incomplete"], true);
            // An images-only continuation must not scan the archive directory
            // or propose the system journal action a second time.
            for name in [
                "host/usr/bin/journalctl",
                "host/run/systemd/journal/socket",
                "archives/old.log.gz",
            ] {
                let path = root.join(name);
                fs::create_dir_all(path.parent().unwrap())?;
                fs::File::create(path)?.set_modified(
                    std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400),
                )?;
            }
            let mut mixed: Policy = serde_json::from_value(json!({"mode":"report",
              "selected":[true,true,false,false],"server":{"journal":7}}))?;
            let mixed_page = execute(root, mixed.clone(), None).await?;
            assert_eq!(mixed_page["journal"], true);
            assert_eq!(mixed_page["count"], 2);
            mixed.cursor = serde_json::from_value(mixed_page["next_cursor"].clone())?;
            let mut more = policy.clone();
            more.cursor = serde_json::from_value(first["next_cursor"].clone())?;
            assert!(more.cursor.is_some());
            fs::remove_file(root.join("used"))?;
            let last = execute(root, mixed, None).await?;
            assert_eq!(last["journal"], false);
            assert_eq!(last["count"], 1);
            assert_eq!(last["items"][0]["id"], id(565));
            let second = execute(root, more.clone(), None).await?;
            assert_eq!(second["count"], 1);
            assert_eq!(second["items"][0]["id"], id(565));
            assert!(second["next_cursor"].is_null());
            let hash = Some(field(&second, "confirmed").to_owned());
            assert!(execute(root, policy.clone(), hash.clone()).await.is_err());
            let mut changed = more.clone();
            changed.days[1] += 1;
            assert!(execute(root, changed, None).await.is_err());
            fs::write(root.join("images"), listing(1..=566))?;
            assert!(execute(root, more.clone(), hash.clone()).await.is_err());
            fs::write(root.join("images"), listing(1..=565))?;
            fs::write(release.join("image"), id(565))?;
            assert!(execute(root, more.clone(), hash.clone()).await.is_err());
            assert!(!root.join("deleted").exists());
            fs::remove_file(release.join("image"))?;
            let done = execute(root, more, hash).await?;
            assert_eq!(done["count"], 1);
            assert_eq!(fs::read_to_string(root.join("deleted"))?.trim(), id(565));
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn cleanup_continues_after_ten_thousand_recent_files_and_binds_the_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let archives = root.join("archives");
    fs::create_dir(&archives)?;
    for i in 0..10_003 {
        fs::File::create(archives.join(format!("{i}.log.gz")))?;
    }
    // Use this filesystem's iteration order, independent of inode or name sort.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400);
    for file in fs::read_dir(&archives)?.skip(10_000) {
        fs::File::open(file?.path())?.set_modified(old)?;
    }
    let rules = Policy::default();
    let first = execute(root, rules.clone(), None).await?;
    assert_eq!(first["count"], 0);
    assert_eq!(first["incomplete"], true);
    let mut more = rules.clone();
    more.cursor = Some(serde_json::from_value(first["next_cursor"].clone())?);
    assert!(Policy::submitted(&json!(more)).is_err());
    let second = execute(root, more.clone(), None).await?;
    assert_eq!(second["count"], 3);
    assert_eq!(second["incomplete"], false);
    assert!(second["next_cursor"].is_null());
    let confirm = Some(field(&second, "confirmed").to_owned());
    assert!(execute(root, rules.clone(), confirm.clone()).await.is_err());
    let mut changed = more.clone();
    changed.days[0] += 1;
    assert!(execute(root, changed, None).await.is_err());
    let id = field(&second["items"][0], "id").to_owned();
    let picked = selected(root, more.clone(), None, Some(vec![id.clone()])).await?;
    assert_eq!(picked["snapshot"], second["confirmed"]);
    let done = selected(
        root,
        more.clone(),
        Some(field(&picked, "confirmed").into()),
        Some(vec![id]),
    )
    .await?;
    assert_eq!(done["count"], 1);
    assert!(execute(root, more, confirm).await.is_err());
    assert_eq!(fs::read_dir(archives)?.count(), 10_002);
    Ok(())
}

#[tokio::test]
async fn report_continuation_exhausts_displayed_candidates_before_seeking_further() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cache = root.join("cache");
    fs::create_dir(&cache)?;
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400);
    let mut created = 0;
    for total in [1001, 11_001] {
        for i in created..total {
            fs::File::create(cache.join(format!("{i}.tmp")))?.set_modified(old)?;
        }
        created = total;
        let mut policy = Policy {
            mode: "report".into(),
            ..Default::default()
        };
        let mut seen = BTreeSet::new();
        for page in 0..=total / 1000 {
            let preview = execute(root, policy.clone(), None).await?;
            let entries = preview["items"].as_array().unwrap();
            assert_eq!(entries.len(), if page == total / 1000 { 1 } else { 1000 });
            for entry in entries {
                assert!(seen.insert(field(entry, "id").to_owned()));
            }
            if total - page * 1000 == 1001 {
                // A file-only preview issued by 0.18.1-rc.1 may have
                // both a directory position and a skip within its batch.
                let mut basis = policy.clone();
                basis.cursor = None;
                let mut candidates = file_candidates(root, Path::new(APPS), &policy)?;
                candidates.sort_by_key(|item| item.id.clone());
                assert_eq!(candidates.len(), 1001);
                let batch = digest(serde_json::to_vec(&(
                    &basis,
                    policy.positions(),
                    &candidates,
                    Positions::default(),
                ))?);
                let legacy = json!({"directories":policy.positions(),"skip":1000,"batch":batch});
                assert_eq!(preview["next_cursor"], legacy);
                policy.cursor = Some(serde_json::from_value(legacy)?);
                let mut changed = policy.clone();
                changed.approval = Some(uuid::Uuid::new_v4());
                assert!(execute(root, changed, None).await.is_err());
            } else {
                policy.cursor = serde_json::from_value(preview["next_cursor"].clone())?;
            }
            assert_eq!(preview["incomplete"], policy.cursor.is_some());
        }
        assert!(policy.cursor.is_none());
        assert_eq!(seen.len(), total);
    }
    Ok(())
}

#[tokio::test]
async fn selected_preview_binds_all_candidates_policy_and_exact_subset() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let cache = root.join("cache");
    fs::create_dir(&cache)?;
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 86400);
    let expired = |name: &str, data: &[u8]| -> Result<()> {
        let file = cache.join(name);
        fs::write(&file, data)?;
        fs::File::open(file)?.set_modified(old)?;
        Ok(())
    };
    expired("one.tmp", b"1234")?;
    expired("keep.tmp", b"56789")?;
    let rules = Policy {
        selected: [false, false, true, false],
        ..Default::default()
    };
    let all = execute(root, rules.clone(), None).await?;
    assert_eq!(all["count"], 2);
    let id = field(
        all["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "one.tmp")
            .unwrap(),
        "id",
    )
    .to_owned();
    for invalid in [vec![], vec![id.clone(), id.clone()], vec!["wrong".into()]] {
        assert!(
            selected(root, rules.clone(), None, Some(invalid))
                .await
                .is_err()
        );
    }
    let only = Some(vec![id]);
    let first = selected(root, rules.clone(), None, only.clone()).await?;
    assert_eq!(first["count"], 1);
    assert_eq!(first["bytes"], 4);
    assert_eq!(first["snapshot"], all["confirmed"]);
    assert_ne!(first["confirmed"], all["confirmed"]);
    let confirm = |p: &Value| Some(field(p, "confirmed").to_owned());
    assert!(execute(root, rules.clone(), confirm(&first)).await.is_err());
    assert!(
        selected(root, rules.clone(), confirm(&all), only.clone())
            .await
            .is_err()
    );
    let mut changed = rules.clone();
    changed.hour = (changed.hour + 1) % 24;
    assert!(
        selected(root, changed, confirm(&first), only.clone())
            .await
            .is_err()
    );
    // Replace a different candidate, preserving name, length and mtime.
    // The full snapshot changes despite an identical selected file.
    fs::rename(cache.join("keep.tmp"), cache.join("replaced"))?;
    expired("keep.tmp", b"abcd5")?;
    assert!(
        selected(root, rules.clone(), confirm(&first), only.clone())
            .await
            .is_err()
    );
    assert_eq!(fs::read(cache.join("one.tmp"))?, b"1234");
    let next = selected(root, rules.clone(), None, only.clone()).await?;
    let done = selected(root, rules, confirm(&next), only).await?;
    assert_eq!(done["count"], 1);
    assert!(!cache.join("one.tmp").exists());
    assert_eq!(fs::read(cache.join("keep.tmp"))?, b"abcd5");
    Ok(())
}

async fn save_during_preview(
    node: &Node,
    listener: &UnixListener,
    policy: &Policy,
    enabled: bool,
) -> Result<Value> {
    let save = node.maintenance("save-cleanup", json!({"policy":policy}));
    if !policy.automatic() {
        return save.await;
    }
    let permission = async {
        let (mut client, _) = listener.accept().await?;
        let n = client.read_u32().await?;
        let mut bytes = vec![0; n as usize];
        client.read_exact(&mut bytes).await?;
        assert!(matches!(
            serde_json::from_slice::<Task>(&bytes)?,
            Task::Permissions
        ));
        let grants = if enabled {
            vec!["cleanup", "auto-cleanup"]
        } else {
            vec!["cleanup"]
        };
        let reply = serde_json::to_vec(&json!({"data":{"enabled":grants}}))?;
        client.write_u32(reply.len() as u32).await?;
        client.write_all(&reply).await?;
        Ok::<_, anyhow::Error>(())
    };
    Ok(tokio::try_join!(save, permission)?.0)
}

#[tokio::test]
async fn rejected_cleanup_audit_leaves_no_schedule_for_the_next_tick() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("audit.sock");
    let server = UnixListener::bind(&socket)?;
    let store = Store::open(&dir.path().join("state.db"))?;
    let node = Node::new(store.clone(), dir.path().into(), Some(socket));
    let policy = Policy {
        mode: "auto".into(),
        weekday: 0,
        ..Default::default()
    };
    store
        .run(|db| {
            db.execute_batch(
                "CREATE TEMP TRIGGER reject_cleanup BEFORE INSERT ON events
            WHEN NEW.kind='cleanup' BEGIN SELECT RAISE(FAIL,'audit unavailable'); END;",
            )?;
            Ok(())
        })
        .await?;
    let error = save_during_preview(&node, &server, &policy, true)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("audit unavailable"));
    store
        .run(|db| {
            db.execute_batch("DROP TRIGGER reject_cleanup")?;
            Ok(())
        })
        .await?;
    let next = policy.slot(now()).unwrap() + 86400;
    tokio::time::timeout(std::time::Duration::from_secs(2), node.cleanup_at(next)).await??;
    assert_eq!(node.cleanup_settings().await?, (Policy::default(), None));
    assert!(store.load::<i64>("last_cleanup").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn saving_report_off_or_the_same_settings_retires_an_inflight_preview() -> Result<()> {
    for mode in ["report", "off", "auto"] {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("preview.sock");
        let listener = UnixListener::bind(&socket)?;
        let db = Store::open(&dir.path().join("db"))?;
        let node = Node::new(db.clone(), dir.path().into(), Some(socket));
        let policy = Policy {
            mode: "auto".into(),
            weekday: 0,
            ..Policy::default()
        };
        assert!(
            save_during_preview(&node, &listener, &policy, false)
                .await
                .is_err()
        );
        assert_eq!(
            node.maintenance("cleanup-policy", json!({})).await?["policy"]["mode"],
            "off"
        );
        save_during_preview(&node, &listener, &policy, true).await?;
        db.save("cleanup-since", &89900).await?;
        let worker = node.clone();
        let task = tokio::spawn(async move { worker.cleanup_at(90000).await });
        let (mut preview, _) = listener.accept().await?;
        let len = preview.read_u32().await?;
        let mut bytes = vec![0; len as usize];
        preview.read_exact(&mut bytes).await?;
        assert!(matches!(
            serde_json::from_slice::<Task>(&bytes)?,
            Task::Cleanup { confirm: None, .. }
        ));
        let next = Policy {
            mode: mode.into(),
            ..policy
        };
        save_during_preview(&node, &listener, &next, true).await?;
        assert_eq!(
            node.maintenance("cleanup-policy", json!({})).await?["policy"]["mode"],
            mode
        );
        let reply = serde_json::to_vec(&json!({"data":{"confirmed":"stale","count":1}}))?;
        preview.write_u32(reply.len() as u32).await?;
        preview.write_all(&reply).await?;
        tokio::select! {
            result=task=>result??,
            _=listener.accept()=>panic!("old approval survived a policy change"),
        }
        let saved = node.maintenance("cleanup-policy", json!({})).await?;
        assert_eq!(saved["schedule"]["last"]["state"], "cancelled");
        let guard = node.cleanup_gate.lock().await;
        let denied = node
            .maintenance("save-cleanup", json!({"policy":next}))
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&denied).unwrap().key,
            "server.ops.cleanup_busy"
        );
        assert!(denied.to_string().contains("New rules have not been saved"));
        crate::language::resolve("panel", "ru")
            .scope(async {
                assert!(denied.to_string().contains("уже начато"));
            })
            .await;
        drop(guard);
    }
    Ok(())
}

#[test]
fn an_interrupted_native_activation_protects_the_old_and_selected_service_scripts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let apps = root.join("apps");
    let old = Deployment {
        config: serde_json::from_value(
            json!({"project":"svc","instance":"prod","method":"systemd","source":"app"}),
        )?,
        runtime: Runtime {
            release: "a".repeat(32),
            ..Default::default()
        },
    };
    let key = old.config.runtime();
    let control = root.join("instances").join(&key);
    let next = "b".repeat(32);
    let release = control.join(&next);
    let unit = root.join("system").join(format!("{key}.service"));
    fs::create_dir_all(unit.parent().unwrap())?;
    fs::create_dir_all(&release)?;
    fs::create_dir_all(apps.join(&key).join(&next))?;
    fs::write(apps.join(&key).join(format!("{next}.sh")), "exec ./app")?;
    fs::write(control.join("active.json"), serde_json::to_vec(&old)?)?;
    fs::File::open(&release)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400))?;
    let sweep = || file_candidates(root, &apps, &Policy::default());
    assert!(sweep()?.is_empty());
    fs::write(
        &unit,
        format!(
            "# Managed by Arivo\nExecStart=/bin/sh {APPS}/{key}/{}.sh\n",
            old.runtime.release
        ),
    )?;
    assert_eq!(sweep()?.len(), 1);
    let pending = control.join(crate::runtime::native_activation::PENDING);
    fs::write(&pending, "interrupted")?;
    assert!(sweep()?.is_empty());
    fs::write(
        &unit,
        format!("# Managed by Arivo\nExecStart=/bin/sh {APPS}/{key}/{next}.sh\n"),
    )?;
    fs::remove_file(pending)?;
    assert!(sweep()?.is_empty());
    fs::write(&unit, "[Service]\nExecStart=/usr/bin/unknown\n")?;
    assert!(sweep()?.is_empty());
    assert!(release.exists());
    Ok(())
}

#[tokio::test]
async fn unfinished_migration_removes_the_entire_release_from_manual_and_automatic_cleanup()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let apps = root.join("apps");
    let key = crate::runtime::workload_id("api:prod");
    let dir = root.join("instances").join(&key);
    let rel = "b".repeat(32);
    let control = dir.join(&rel);
    let work = apps.join(&key).join(&rel);
    fs::create_dir_all(&control)?;
    fs::create_dir_all(&work)?;
    fs::write(dir.join("owner"), "api:prod\ncompose")?;
    fs::write(
        control.join("compose-images.json"),
        serde_json::to_vec(&json!({"web":format!("sha256:{}","e".repeat(64))}))?,
    )?;
    fs::write(control.join("env"), "private-fixture")?;
    fs::File::open(&control)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400))?;
    let mut policy = Policy {
        selected: [false, false, true, false],
        ..Default::default()
    };
    let before = file_candidates(root, &apps, &policy)?;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].paths.len(), 2);
    assert_eq!(before[0].tags.len(), 1);
    let receipt = dir.join(crate::backups::migration::PENDING);
    let fingerprint = digest(serde_json::to_vec(&(&policy, &before))?);
    fs::write(&receipt, r#"{"id":"api:prod"}"#)?;
    assert!(referenced_images(root)?.contains(&format!("sha256:{}", "e".repeat(64))));
    assert!(
        execute(root, policy.clone(), Some(fingerprint))
            .await
            .is_err()
    );
    for mode in ["auto", "report", "off"] {
        policy.mode = mode.into();
        let reply = execute(root, policy.clone(), None).await?;
        assert_eq!(reply["count"], 0);
        assert!(
            reply["protected"][0]
                .as_str()
                .unwrap()
                .ends_with("migration-pending.json")
        );
        assert!(!reply.to_string().contains("private-fixture"));
        assert!(file_candidates(root, &apps, &policy)?.is_empty());
    }
    assert!(work.is_dir() && control.join("env").is_file());
    fs::remove_file(receipt)?;
    assert_eq!(file_candidates(root, &apps, &policy)?.len(), 1);
    Ok(())
}
