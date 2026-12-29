use super::*;
use std::os::unix::fs::symlink;

fn expired(base: &Path, name: &str) -> Result<PathBuf> {
    let file = base.join(name);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(&file, b"fixture")?;
    fs::File::open(&file)?
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400))?;
    Ok(file)
}

#[tokio::test]
async fn only_reviewed_inactive_files_are_removed_across_sources() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let host = root.join("host");
    let logs = expired(&host, "var/log/nginx/access.log.1")?;
    let gz = expired(&host, "var/log/syslog.3.gz")?;
    let apt = expired(&host, "var/cache/apt/archives/test_1%3a1.2-3_amd64.deb")?;
    let plain = expired(&host, "srv/app/logs/job.log")?;
    let cached = expired(&host, "opt/worker/cache/job.cache")?;
    let temp_file = expired(&host, "opt/worker/tmp/file.part")?;
    let live = expired(&host, "srv/app/logs/running.log")?;
    let _hold = fs::File::open(&live)?;
    let link = host.join("var/log/test.log.old");
    symlink(&logs, &link)?;
    let protected = [
        "var/log/nginx/access.log",
        "var/log/auth.log.1",
        "var/log/audit/app.log.3",
        "var/log/other.key",
        "opt/worker/tmp/state.db",
        "opt/worker/cache/photo.png",
        "srv/app/logs/private.key",
        "srv/app/logs/sub/nested.log",
        "srv/app/logs/data.sqlite",
    ];
    for name in protected {
        expired(&host, name)?;
    }
    fs::write(host.join("var/log/today.log.1"), b"new")?;
    let rules: Policy = serde_json::from_value(
        json!({"selected":[false,false,false,false],"server":{"rotated":14,"apt":2,"folders":[{"path":"/srv/app/logs","kind":"logs","days":20},{"path":"/opt/worker/cache","kind":"cache","days":7},{"path":"/opt/worker/tmp","kind":"temporary","days":1}]}}),
    )?;
    assert_eq!(execute(root, Policy::default(), None).await?["count"], 0);
    let preview = execute(root, rules.clone(), None).await?;
    assert_eq!(preview["count"], 6, "{preview}");
    assert_eq!(preview["server"]["active"], 1);
    assert_eq!(preview["server"]["recent"], 1);
    assert!(logs.exists() && plain.exists() && cached.exists());
    let hash = field(&preview, "confirmed").to_owned();
    {
        let _busy = apt_lock(&host)?;
        let error = execute(root, rules.clone(), Some(hash.clone()))
            .await
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<super::super::Failure>(),
            Some(super::super::Failure::AptBusy)
        ));
        assert!(gz.exists() && logs.exists() && apt.exists());
    }
    {
        let _writer = fs::File::open(&plain)?;
        assert!(
            execute(root, rules.clone(), Some(hash.clone()))
                .await
                .is_err()
        );
        assert!(gz.exists() && logs.exists());
    }
    let id = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "/var/log/syslog.3.gz")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let only = Some(vec![id.to_owned()]);
    let plan = selected(root, rules.clone(), None, only.clone()).await?;
    selected(
        root,
        rules.clone(),
        Some(field(&plan, "confirmed").into()),
        only,
    )
    .await?;
    assert!(!gz.exists() && logs.exists() && plain.exists());
    assert!(execute(root, rules.clone(), Some(hash)).await.is_err());
    let plan = execute(root, rules.clone(), None).await?;
    assert_eq!(
        execute(root, rules, Some(field(&plan, "confirmed").into())).await?["count"],
        5
    );
    for file in [logs, apt, plain, cached, temp_file] {
        assert!(!file.exists());
    }
    for path in protected {
        assert!(host.join(path).exists());
    }
    assert!(link.is_symlink() && live.is_file());
    Ok(())
}

#[tokio::test]
async fn journal_is_a_separate_operation_not_an_estimate_or_part_of_an_old_schedule() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let host = root.join("host");
    let rules: Policy = serde_json::from_value(
        json!({"mode":"report","selected":[false,false,false,false],"server":{"journal":7}}),
    )?;
    assert!(execute(root, rules.clone(), None).await.is_err());
    for name in [
        "usr/bin/journalctl",
        "run/systemd/journal/socket",
        "etc/machine-id",
        "var/log/journal/1234567890abcdef1234567890abcdef/system.journal",
    ] {
        expired(&host, name)?;
    }
    fs::write(
        host.join("etc/machine-id"),
        "1234567890abcdef1234567890abcdef\n",
    )?;
    let report = execute(root, rules.clone(), None).await?;
    assert_eq!(report["count"], 1);
    assert_eq!(report["bytes"], 0);
    assert_eq!(report["journal"], true);
    assert!(report["server"]["journal_usage"].as_u64().unwrap() > 0);
    assert!(
        execute(root, rules, Some(field(&report, "confirmed").into()))
            .await
            .is_err()
    );
    assert!(rotate(&host, 7).await.is_err());
    // The test root permits a closed fixture file, but cannot rotate a
    // system journal. A post-removal failure is not a preflight refusal.
    let file = expired(&host, "var/log/partial.log.1")?;
    let partial: Policy =
        serde_json::from_value(json!({"mode":"auto","selected":[false,false,false,false],
        "server":{"journal":7,"rotated":7}}))?;
    let plan = execute(root, partial.clone(), None).await?;
    assert_eq!(plan["count"], 2);
    let stale = execute(root, partial.clone(), Some("stale".into()))
        .await
        .unwrap_err();
    assert!(matches!(
        stale.downcast_ref::<super::super::Failure>(),
        Some(super::super::Failure::Changed)
    ));
    assert!(file.is_file());
    let err = execute(root, partial, Some(field(&plan, "confirmed").into()))
        .await
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<super::super::Failure>(),
        Some(super::super::Failure::Partial)
    ));
    assert!(!file.exists());
    Ok(())
}

#[test]
fn selected_application_does_not_authorize_another_mount() {
    let root = Path::new("/");
    let table = "1 0 0:1 / / rw - ext4 /dev/a rw\n2 1 0:2 / /srv rw - ext4 /dev/b rw\n3 2 0:2 /other /srv/shop rw - ext4 /dev/b rw\n4 1 0:4 / /var/log/archive rw - nfs remote:/history rw\n";
    assert!(local(table, root, "srv/worker/logs"));
    assert!(!local(table, root, "srv/shop/logs"));
    assert!(!local(table, root, "srv/shop"));
    assert!(local(table, root, "var/log"));
    assert!(!local(table, root, "var/log/archive"));
    assert!(!local("", root, "opt/app/tmp"));
}

#[test]
fn no_unrestricted_paths_implicit_links_or_recursive_wildcards() -> Result<()> {
    for name in [
        "/var/log",
        "/srv/tmp",
        "/root/my/tmp",
        "/srv/arivo/tmp",
        "/etc/test/logs",
        "/opt/app/../tmp",
        "/srv/demo//tmp",
        "/srv/admin/.ssh/tmp",
        "/opt/docker/tmp",
        "/opt/site/logs",
        "/srv/secrets/tmp",
        "srv/one/tmp",
    ] {
        let s: Sources =
            serde_json::from_value(json!({"folders":[{"path":name,"days":1,"kind":"temporary"}]}))?;
        assert!(s.validate().is_err(), "{name}");
    }
    for bad in [json!({"journal":0}), json!({"apt":3651}), json!({})] {
        assert!(serde_json::from_value::<Sources>(bad)?.validate().is_err());
    }
    let dir = tempfile::tempdir()?;
    let host = dir.path();
    expired(host, "other/tmp/file.tmp")?;
    fs::create_dir_all(host.join("srv"))?;
    symlink(host.join("other"), host.join("srv/app"))?;
    let rule: Sources = serde_json::from_value(
        json!({"folders":[{"path":"/srv/app/tmp","days":2,"kind":"temporary"}]}),
    )?;
    rule.validate()?;
    assert!(scan(host, &rule, &mut Vec::new()).is_err());
    Ok(())
}
