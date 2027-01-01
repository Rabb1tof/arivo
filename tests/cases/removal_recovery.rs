//! Only temp directories, captured object identities and a Unix socket.
use super::super::removal_tests::{deployment, local_plan};
use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

#[tokio::test]
async fn detached_cleanup_survives_two_interruptions_and_rechecks_ownership() -> Result<()> {
    for purge in [false, true] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let item = deployment(Method::Systemd, "prod")?;
        let id = item.config.id();
        let mut plan = local_plan(root, &item, purge)?;
        let (work, native, _) = locations(root, &plan.key);
        fs::create_dir_all(work.join(&item.runtime.release))?;
        fs::create_dir_all(&native)?;
        fs::write(native.join("db"), "persistent")?;
        let preserved = work.join(&item.runtime.release).join("user");
        fs::write(&preserved, "persistent")?;
        plan.retained.uid = Some(fs::metadata(&native)?.uid());
        plan.retained.work.insert(item.runtime.release.clone());
        let original = Receipt::capture(&plan, &item, plan.recovery_files(root)?);
        plan.retained.removal = Some(original.clone());
        plan.detach()?;
        let entries = list(root)?;
        assert!(!entries.to_string().contains("never-copy-this"));
        assert!(!fs::read_to_string(plan.dir.join("retained.json"))?.contains("never-copy-this"));
        let row = &entries["items"][0];
        let first = text(row, "expected")?;
        assert_eq!(row["id"], id);
        assert_eq!(row["delete_data"], purge);
        for (tag, stage) in [
            ("en", "Service resources"),
            ("ru", "Ресурсы сервиса"),
            ("de", "Dienstressourcen"),
        ] {
            let translated = crate::language::resolve("cli", tag)
                .scope(async { list(root) })
                .await?;
            let next = &translated["items"][0];
            assert_eq!(next["stage"], stage);
            assert_eq!(next["stage_key"], "server.removal.stage_resources");
            for field in [
                "id",
                "method",
                "template",
                "expected",
                "delete_data",
                "legacy",
                "available",
            ] {
                assert_eq!(next[field], row[field]);
            }
        }
        assert!(finish(root, &id, first, !purge).await.is_err());
        assert!(confirm(root, &id, "stale", purge).is_err());
        let checked = confirm(root, &id, first, purge)?;
        assert!(checked.pending);
        // Verify a fresh daemon inventory. Missing original objects are
        // normal on retry. Substituted objects and new files are not.
        let mut current = original.clone();
        current.containers.insert("a".repeat(64));
        assert!(original.verify(&current).is_err());
        current = original.clone();
        current.networks.insert("network".into(), "other".into());
        assert!(original.verify(&current).is_err());
        let extra = plan.dir.join("foreign");
        fs::write(&extra, "another owner")?;
        let replaced = Receipt::capture(&plan, &item, plan.recovery_files(root)?);
        assert!(original.verify(&replaced).is_err());
        assert_eq!(fs::read_to_string(&extra)?, "another owner");
        fs::remove_file(extra)?;
        plan.checkpoint(Phase::Files, false)?;
        assert!(confirm(root, &id, first, purge).is_err());
        let second = list(root)?;
        let token = text(&second["items"][0], "expected")?;
        assert!(confirm(root, &id, token, purge)?.pending);
        if purge {
            // Simulate interruption after the first approved owned resource.
            purge_tree(&work)?;
            let remaining = Receipt::capture(&plan, &item, plan.recovery_files(root)?);
            original.verify(&remaining)?;
            purge_tree(&native)?;
            plan.retained.work.clear();
        }
        plan.checkpoint(Phase::Metadata, !purge)?;
        assert!(confirm(root, &id, token, purge).is_err());
        // Losing the manifest during metadata cleanup is recoverable using
        // the prior object proof, never a resurrected active.json.
        fs::remove_file(plan.dir.join(&item.runtime.release).join("manifest.json"))?;
        let third = list(root)?;
        let token = text(&third["items"][0], "expected")?;
        let kept = confirm(root, &id, token, purge)?;
        let record = kept.removal.clone().unwrap();
        assert!(
            finish_metadata(root, kept, &record, async |_, _, _| bail!(
                "shared by a foreign container"
            ))
            .await
            .is_err()
        );
        assert!(!plan.dir.join("active.json").exists());
        let kept = confirm(root, &id, token, purge)?;
        finish_metadata(root, kept, &record, async |_, paths, delete| {
            assert_eq!(delete, purge);
            assert!(paths.iter().any(|path| path == &plan.dir));
            Ok(())
        })
        .await?;
        assert_eq!(list(root)?["items"], json!([]));
        assert!(confirm(root, &id, token, purge).is_err());
        assert_eq!(native.exists(), !purge);
        assert_eq!(preserved.exists(), !purge);
        if !purge {
            assert_eq!(fs::read_to_string(native.join("db"))?, "persistent");
            let kept = Retained::read(&plan.dir.join("retained.json"), &plan.key)?;
            assert!(!kept.pending && kept.removal.is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn older_receipts_never_authorize_purge_or_guess_a_release() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let item = deployment(Method::Docker, "old")?;
    let plan = local_plan(root, &item, false)?;
    plan.detach()?;
    let review = list(root)?;
    let row = &review["items"][0];
    assert!(row["legacy"] == true && row["available"] == true && row["delete_data"] == false);
    assert!(
        finish(root, &item.config.id(), text(row, "expected")?, true)
            .await
            .is_err()
    );
    let other = plan.dir.join("a".repeat(32));
    fs::create_dir(&other)?;
    fs::write(other.join("manifest.json"), "{}")?;
    assert_eq!(list(root)?["items"][0]["available"], false);
    assert!(confirm(root, &item.config.id(), text(row, "expected")?, false).is_err());
    assert!(other.join("manifest.json").exists());
    Ok(())
}

#[tokio::test]
async fn only_the_owner_path_can_dispatch_once_after_confirmation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let socket = root.join("broker.sock");
    let listener = UnixListener::bind(&socket)?;
    let node = crate::node::Node::new(
        crate::store::Store::open(&root.join("db"))?,
        root.into(),
        Some(socket),
    );
    let payload = json!({"id":"app:prod","confirmation":"app:prod","delete_data":false,"expected":"test-review",
        "request_id":uuid::Uuid::new_v4()});
    assert!(node.call("finish-removal", payload.clone()).await.is_err());
    assert!(node.call("removal-pending", json!({})).await.is_err());
    let server = async {
        let (mut client, _) = listener.accept().await?;
        let n = client.read_u32().await? as usize;
        let mut data = vec![0; n];
        client.read_exact(&mut data).await?;
        let crate::broker::Task::FinishRemoval {
            id,
            expected,
            delete_data,
        } = serde_json::from_slice(&data)?
        else {
            bail!("unexpected operation")
        };
        assert_eq!(id, "app:prod");
        assert_eq!(expected, "test-review");
        assert!(!delete_data);
        let body = serde_json::to_vec(&json!({"data":{"ok":true,"id":id}}))?;
        client.write_u32(body.len() as u32).await?;
        client.write_all(&body).await?;
        Ok::<_, anyhow::Error>(())
    };
    let operation = async {
        let first = node
            .write_operation("finish-removal", payload.clone(), false)
            .await?;
        assert_eq!(first["ok"], true);
        assert_eq!(
            node.write_operation("finish-removal", payload, false)
                .await?,
            first
        );
        Ok::<_, anyhow::Error>(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::try_join!(server, operation)
    })
    .await??;
    Ok(())
}
