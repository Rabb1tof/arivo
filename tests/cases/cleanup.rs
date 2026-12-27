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
        fs::create_dir_all(work.join("bin"))?;
        fs::write(work.join("bin/app"), "cached build")?;
        fs::write(meta.join("manifest.json"), serde_json::to_vec(&item)?)?;
        releases.push(item);
    }
    let mut current = releases[0].clone();
    current.runtime.previous = Some(releases[1].runtime.release.clone());
    let store = root.join("instances").join(current.config.runtime());
    fs::write(store.join("active.json"), serde_json::to_vec(&current)?)?;
    let abandoned = store.join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir(&abandoned)?;
    fs::File::open(&abandoned)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400))?;
    let data = root.join("database.sqlite");
    fs::write(&data, "must stay")?;
    let rules = Policy::default();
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
    assert!(total(&store, 0, &mut 1, &mut Sha256::new()).is_err());
    assert_eq!(fs::read_to_string(data)?, "must stay");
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
        for _ in 0..3 {
            let (mut client, _) = server.accept().await?;
            let n = client.read_u32().await?;
            let mut input = vec![0; n as usize];
            client.read_exact(&mut input).await?;
            let Task::Cleanup { rules, confirm } = serde_json::from_slice(&input)? else {
                bail!("unexpected operation")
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
    node().cleanup_at(ts - 60).await?;
    node().cleanup_at(ts).await?;
    node().cleanup_at(ts + 10).await?;
    assert!(file.is_file());
    assert!(
        field(
            &store.events(Some("cleanup".into()), 1).await?[0],
            "message"
        )
        .starts_with("Отчёт")
    );
    rules.mode = "auto".into();
    node()
        .maintenance("save-cleanup", json!({"policy":rules}))
        .await?;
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
            .filter(|v| field(v, "message").starts_with("Автоочистка"))
            .count(),
        1
    );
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
