//! Real deployment records, route transactions and Docker parsing. Only
//! the process and proxy boundary use the lifecycle test's private sandbox.
use super::*;
use crate::{
    routes,
    runtime::lifecycle_tests::{SANDBOX, publish},
};

const ENGINE: &str = r#"set -eu
cd "$FIXTURE"
owner=$(cat owner)
web=$(cat web)
api=$(cat api)
phase=exited
if [ ! -e paused ] || [ -e resumed ]; then phase=running; fi
case "$*" in
    "ps --all --quiet "*)
        if [ -e replaced ]; then cat replacement; else echo "$web"; fi
        echo "$api" ;;
    "container inspect "*".State.Status"*)
        case "$5" in
            "$web") service=web ;;
            "$api") service=api ;;
            *) exit 2 ;;
        esac
        echo "$5|/$owner-$service-1|$owner|aaaaaaaaaaaa|$owner|$service|$(cat image)|$phase" ;;
    "container inspect "*".NetworkSettings.Ports"*)
        [ "$5" = "$web" ] && [ "$6" = "$api" ] || exit 1
        printf '%s|bridge|' "$web"
        echo '{"8443/tcp":[{"HostIp":"127.0.0.1","HostPort":"18443"}]}'
        echo "$api|bridge|{}" ;;
    "container inspect "*".IPAddress"*)
        [ -e resumed ]
        # Leases have been swapped on restart. The worker must not leave the API on the public URL.
        echo "/$owner-web-1|$owner|web|true|172.18.0.3"
        if [ -e unstable ] && [ -e first-inspect ]; then ip=7; else ip=2; fi
        echo "/$owner-api-1|$owner|api|true|172.18.0.$ip"
        touch first-inspect ;;
    "inspect --format "*".State.Status"*)
        if [ -e unhealthy ]; then echo "exited 0"; else echo "running 0 healthy"; fi ;;
    "compose "*" up --detach --no-recreate --no-build --pull never --wait --wait-timeout 120")
        test ! -e resumed
        test -f paused
        touch resumed
        [ ! -e lost-response ] ;;
    *) exit 2 ;;
esac
"#;

fn setup(root: &Path) -> Result<(Deployment, BTreeMap<String, String>)> {
    let mut item = Deployment {
        config: serde_json::from_value(
            json!({"project":"files","instance":"prod","service":"web",
            "method":"compose","source":"app.yaml","port":8080,"domains":["files.test"],
            "ports":[{"protocol":"tcp","target":8443,"host":18443}],
            "paths":[{"prefix":"/api","service":"api","port":9000}]}),
        )?,
        runtime: crate::deploy::Runtime {
            release: "a".repeat(32),
            lineage: "b".repeat(32),
            running: true,
            endpoint: Some("172.18.0.2:8080".into()),
            path_targets: BTreeMap::from([("/api".into(), "172.18.0.3:9000".into())]),
            tcp_targets: BTreeMap::from([(8443, "172.18.0.2:8443".into())]),
            ..Default::default()
        },
    };
    let owner = item.config.runtime();
    item.runtime.targets = vec![
        format!("docker:{owner}-web-1"),
        format!("docker:{owner}-api-1"),
    ];
    item.runtime.primary = Some(item.runtime.targets[0].clone());
    let control = runtime::control_dir(root, &item);
    fs::create_dir_all(&control)?;
    runtime::save(root, &item)?;
    let image = format!("sha256:{}", "d".repeat(64));
    let services = json!({"services":{"web":{},"api":{}}});
    fs::write(control.join("compose.json"), services.to_string())?;
    fs::write(
        control.join("compose-images.json"),
        json!({"web":image,"api":image}).to_string(),
    )?;
    let ids = BTreeMap::from([
        ("web".to_owned(), "1".repeat(64)),
        ("api".into(), "2".repeat(64)),
    ]);
    for (name, id) in &ids {
        fs::write(root.join(name), format!("{id}\n"))?;
    }
    fs::write(root.join("replacement"), format!("{}\n", "4".repeat(64)))?;
    fs::write(root.join("image"), image)?;
    fs::write(root.join("owner"), owner)?;
    fs::write(root.join("docker.sh"), ENGINE)?;
    let table = json!({
        "files.test":{"host":"files.test","target":"172.18.0.2:8080","paths":{"/api":"172.18.0.3:9000"},
            "instance":item.config.id(),"enabled":true,"external":false},
        "tcp.test":{"host":"tcp.test","target":"172.18.0.2:8443","binding_port":8443,
            "instance":"@tcp:files:prod","enabled":true,"external":false,"tcp":true},
        "~parked.test":{"host":"parked.test","target":"172.18.0.2:8080","binding_port":8080,
            "instance":"@http:files:prod","enabled":false,"external":false},
        "neighbor.test":{"host":"neighbor.test","target":"172.18.0.9:8080",
            "instance":"neighbor:prod","enabled":true,"external":false}
    });
    fs::write(root.join("routes.json"), table.to_string())?;
    publish(root, &routes::list(root)?)?;
    Ok((item, ids))
}

#[tokio::test]
async fn backup_republishes_only_checked_leases_before_success_or_failure() -> Result<()> {
    for case in [
        "success",
        "copy-failed",
        "lost-response",
        "replaced",
        "unhealthy",
        "unstable",
        "blocked-proxy",
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let (item, ids) = setup(root)?;
        let before = routes::list(root)?;
        SANDBOX
            .scope(root.into(), async {
                let _lock = runtime::lock(root)?;
                let during = async {
                    let active = runtime::active(root, &item.config.id())?;
                    assert!(active.runtime.publication_pending);
                    assert_eq!(active.runtime.lineage(), item.runtime.lineage());
                    let paused = routes::list(root)?;
                    assert_eq!(paused["neighbor.test"], before["neighbor.test"]);
                    assert_eq!(paused["~parked.test"], before["~parked.test"]);
                    assert!(!paused["files.test"].enabled && !paused["tcp.test"].enabled);
                    let live: Value = serde_json::from_slice(&fs::read(root.join("published"))?)?;
                    assert_eq!(live, serde_json::to_value(paused)?);
                    fs::write(root.join("paused"), "")?;
                    fs::write(root.join(case), "")?;
                    ensure!(case != "copy-failed", "simulated dump failure");
                    Ok(())
                };
                let result = with_paused_routes(root, &item, &ids, None, during).await;
                let table = routes::list(root)?;
                let active = runtime::active(root, &item.config.id())?;
                assert_eq!(active.runtime.lineage(), item.runtime.lineage());
                assert_eq!(table["neighbor.test"], before["neighbor.test"]);
                assert_eq!(table["~parked.test"], before["~parked.test"]);
                let live: Value = serde_json::from_slice(&fs::read(root.join("published"))?)?;
                assert_eq!(live, serde_json::to_value(&table)?);
                if matches!(case, "success" | "copy-failed" | "lost-response") {
                    if case == "copy-failed" {
                        assert_eq!(result.unwrap_err().to_string(), "simulated dump failure");
                    } else {
                        result?;
                    }
                    assert!(!active.runtime.publication_pending && active.runtime.running);
                    assert_eq!(active.runtime.endpoint.as_deref(), Some("172.18.0.3:8080"));
                    assert_eq!(active.runtime.path_targets["/api"], "172.18.0.2:9000");
                    assert_eq!(active.runtime.tcp_targets[&8443], "172.18.0.3:8443");
                    assert!(table["files.test"].enabled && table["tcp.test"].enabled);
                    assert_eq!(table["files.test"].target, "172.18.0.3:8080");
                    assert_eq!(table["files.test"].paths["/api"], "172.18.0.2:9000");
                    assert_eq!(table["tcp.test"].target, "172.18.0.3:8443");
                } else {
                    assert!(result.is_err(), "unverified publication in {case}");
                    assert!(active.runtime.publication_pending);
                    assert!(!table["files.test"].enabled && !table["tcp.test"].enabled);
                    assert_eq!(root.join("resumed").exists(), case != "replaced");
                }
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn backup_republishes_the_website_while_its_external_xray_grant_is_missing() -> Result<()> {
    use crate::node_routes::{self, Kind};

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let (item, ids) = setup(root)?;
    let mut before = routes::list(root)?;
    let mut rule = node_routes::tests::example(Kind::Reality, "vpn.test", "", 9443, 0);
    let editor = rule.editor.as_deref_mut().unwrap();
    editor.spec.target = format!("grant:{}", uuid::Uuid::new_v4());
    editor.spec.landing = item.config.id();
    let origin = editor.origin.as_mut().unwrap();
    origin.address = "127.0.0.1:31001".parse()?;
    origin.client = std::net::Ipv4Addr::LOCALHOST;
    origin.backend = item.runtime.endpoint.clone().unwrap();
    rule.target = "127.0.0.1:29999".into();
    let key = rule.instance.clone();
    before.insert(key.clone(), rule);
    node_routes::validate(&before)?;
    fs::write(root.join("routes.json"), serde_json::to_vec(&before)?)?;
    publish(root, &before)?;
    SANDBOX
        .scope(root.into(), async {
            let _lock = runtime::lock(root)?;
            with_paused_routes(root, &item, &ids, None, async {
                let paused = routes::list(root)?;
                assert!(!paused[&key].enabled && !paused["files.test"].enabled);
                fs::write(root.join("paused"), "")?;
                Ok(())
            })
            .await?;
            let current = runtime::active(root, &item.config.id())?;
            assert!(current.runtime.running && !current.runtime.publication_pending);
            let restored = routes::list(root)?;
            assert_eq!(restored["neighbor.test"], before["neighbor.test"]);
            assert!(restored["files.test"].enabled && restored["tcp.test"].enabled);
            assert_eq!(restored["files.test"].target, "172.18.0.3:8080");
            assert_eq!(restored["tcp.test"].target, "172.18.0.3:8443");
            assert!(!restored[&key].enabled);
            assert_eq!(restored[&key].editor, before[&key].editor);
            let live: Value = serde_json::from_slice(&fs::read(root.join("published"))?)?;
            assert_eq!(live, serde_json::to_value(restored)?);
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn closed_window_and_stopped_sources_do_not_restart_or_publish() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let (item, ids) = setup(root)?;
    let before = routes::list(root)?;
    SANDBOX
        .scope(root.into(), async {
            let expired = json!(now() - 1);
            assert!(
                with_paused_routes(root, &item, &ids, Some(&expired), async {
                    panic!("expired copy")
                })
                .await
                .is_err()
            );
            with_paused_routes(root, &item, &BTreeMap::new(), None, async { Ok(()) }).await?;
            let mut outdated = item.clone();
            outdated.runtime.targets.pop();
            assert!(
                with_paused_routes(root, &outdated, &ids, None, async {
                    panic!("stale inventory reached stop")
                })
                .await
                .is_err()
            );
            assert!(runtime::active(root, &item.config.id())?.runtime == item.runtime);
            assert_eq!(routes::list(root)?, before);
            assert!(!root.join("resumed").exists());
            Ok::<_, anyhow::Error>(())
        })
        .await
}
