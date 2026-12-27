//! Exercise the real executor state files. Only Docker and the proxy are
//! replaced, scoped to this task so parallel tests never share fake services.
use super::*;
use crate::routes::{self, Route};
use std::collections::BTreeMap;

tokio::task_local! {pub(crate) static SANDBOX: PathBuf;}

const DOCKER: &str = r#"set -eu
cd "$FIXTURE"
owner=$(cat owner)
id=$(cat id)
echo "$*" >> calls
case "$*" in
  "ps --all "*)
    [ ! -e unavailable ] || exit 1
    if [ -e alive ]; then echo "$id|$owner"; fi ;;
  "ps --no-trunc "*)
    if [ -e alive ]; then echo "$owner running"; fi ;;
  "inspect --format "*".State.Status"*)
    [ -e alive ] || exit 1
    if [ -e unhealthy ]; then echo 'exited 1'; else echo 'running 0 healthy'; fi ;;
  "inspect --format "*)
    [ -e alive ] && [ ! -e lost-inspect ] || exit 1
    if [ -e foreign ]; then echo 'foreign'; else echo "$owner"; fi ;;
  "container inspect "*)
    [ -e alive ] || exit 1
    echo "/$owner|$owner||true|172.18.0.4" ;;
  "run "*)
    [ ! -e alive ] || exit 1
    touch alive ;;
  "stop "*)
    [ ! -e blocked-stop ] || exit 1
    if [ -e published ]; then touch stopped-with-live-proxy; fi ;;
  "rm "*) rm alive ;;
  *) exit 2 ;;
esac
"#;

pub(crate) fn publish(root: &Path, routes: &BTreeMap<String, Route>) -> Result<()> {
    let path = root.join("published");
    if routes.values().any(|r| r.enabled) {
        ensure!(!root.join("blocked-proxy").exists(), "proxy failed");
        fs::write(path, serde_json::to_vec(routes)?)?;
    } else if path.try_exists()? {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn prepare(root: &Path, running: bool) -> Result<Deployment> {
    let mut item = Deployment {
        config: serde_json::from_value(
            json!({"project":"foo","instance":"prod","method":"docker",
            "source":"example:latest","port":8080,"domains":["app.example.test"]}),
        )?,
        runtime: Runtime {
            release: "a".repeat(32),
            running,
            endpoint: Some("172.18.0.2:8080".into()),
            ..Default::default()
        },
    };
    let owner = item.config.runtime();
    item.runtime.targets.push(format!("docker:{owner}"));
    let meta = control_dir(root, &item);
    fs::create_dir_all(&meta)?;
    fs::write(meta.join("image"), format!("sha256:{}", "a".repeat(64)))?;
    fs::write(meta.join("env"), "")?;
    save(root, &item)?;
    fs::write(root.join("docker.sh"), DOCKER)?;
    fs::write(root.join("owner"), &owner)?;
    fs::write(root.join("id"), "c".repeat(64))?;
    let table = json!({"app.example.test":{"host":"app.example.test","instance":"foo:prod",
        "target":"172.18.0.2:8080","enabled":running,"external":true}});
    fs::write(root.join("routes.json"), serde_json::to_vec(&table)?)?;
    if running {
        fs::write(root.join("alive"), "")?;
        publish(root, &routes::list(root)?)?;
    }
    Ok(item)
}

#[tokio::test]
async fn docker_stop_requires_proof_even_after_a_stale_stopped_manifest() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    SANDBOX
        .scope(root.into(), async {
            let item = prepare(root, true)?;
            let id = item.config.id();
            for marker in ["lost-inspect", "unavailable", "foreign"] {
                fs::write(root.join(marker), "")?;
                assert!(
                    lifecycle(root, &id, Change::Stop).await.is_err(),
                    "{marker}"
                );
                assert!(root.join("alive").exists() && active(root, &id)?.runtime.running);
                fs::remove_file(root.join(marker))?;
            }
            assert!(!fs::read_to_string(root.join("calls"))?.contains("stop --time"));
            lifecycle(root, &id, Change::Stop).await?;
            assert!(!root.join("alive").exists() && !active(root, &id)?.runtime.running);
            let calls = fs::read_to_string(root.join("calls"))?;
            assert!(calls.contains(&format!("stop --time 12 {}", "c".repeat(64))));
            fs::write(root.join("alive"), "")?;
            lifecycle(root, &id, Change::Stop).await?;
            assert!(!root.join("alive").exists());
            lifecycle(root, &id, Change::Stop).await?;
            assert_eq!(
                fs::read_to_string(root.join("calls"))?
                    .matches("stop --time")
                    .count(),
                2
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn publication_failure_compensates_start_or_records_confirmed_live_process() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    SANDBOX
        .scope(root.into(), async {
            let id = prepare(root, false)?.config.id();
            fs::write(root.join("blocked-proxy"), "")?;
            assert!(lifecycle(root, &id, Change::Start).await.is_err());
            assert!(!root.join("alive").exists() && !active(root, &id)?.runtime.running);
            assert!(!root.join("published").exists());
            fs::write(root.join("blocked-stop"), "")?;
            assert!(lifecycle(root, &id, Change::Start).await.is_err());
            assert!(root.join("alive").exists() && active(root, &id)?.runtime.running);
            fs::remove_file(root.join("blocked-stop"))?;
            fs::remove_file(root.join("blocked-proxy"))?;
            lifecycle(root, &id, Change::Stop).await?;
            assert!(!root.join("alive").exists() && !active(root, &id)?.runtime.running);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn failed_restart_disables_routes_before_stop_and_repairs_stale_entries() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    SANDBOX
        .scope(root.into(), async {
            let id = prepare(root, true)?.config.id();
            fs::write(root.join("unhealthy"), "")?;
            assert!(lifecycle(root, &id, Change::Restart).await.is_err());
            assert!(!root.join("stopped-with-live-proxy").exists());
            assert!(!root.join("alive").exists() && !root.join("published").exists());
            assert!(!active(root, &id)?.runtime.running);
            let mut table = routes::list(root)?;
            let host = "app.example.test";
            assert!(!table[host].enabled);
            table.get_mut(host).unwrap().enabled = true;
            fs::write(root.join("routes.json"), serde_json::to_vec(&table)?)?;
            publish(root, &table)?;
            assert_eq!(routes::refresh(root).await?[&id]["running"], false);
            assert!(!routes::list(root)?[host].enabled && !root.join("published").exists());
            fs::remove_file(root.join("unhealthy"))?;
            lifecycle(root, &id, Change::Start).await?;
            let published: Value = serde_json::from_slice(&fs::read(root.join("published"))?)?;
            assert_eq!(published[host]["target"], "172.18.0.4:8080");
            assert!(active(root, &id)?.runtime.running && routes::list(root)?[host].enabled);
            Ok(())
        })
        .await
}

#[test]
fn vaultwarden_rollback_keeps_registration_closed_in_effective_env() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut old = Deployment {
        config: serde_json::from_value(
            json!({"project":"vault","instance":"prod","method":"compose",
            "template":"vaultwarden","source":"templates/vaultwarden/compose.yaml","service":"app",
            "port":80,"domains":["vault.example.test"],"env":{"SIGNUPS_ALLOWED":"true"}}),
        )?,
        runtime: Runtime {
            release: "b".repeat(32),
            ..Default::default()
        },
    };
    let mut current = old.config.clone();
    current.env.insert("SIGNUPS_ALLOWED".into(), "false".into());
    let dir = control_dir(root, &old);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("env"), old.config.env_text())?;
    let model =
        crate::compose::plan(&crate::recipes::bytes(&old.config)?, &old.config, "test")?.model;
    assert_eq!(
        model["services"]["app"]["environment"]["SIGNUPS_ALLOWED"],
        "${SIGNUPS_ALLOWED:?}"
    );
    fs::write(dir.join("compose.json"), serde_json::to_vec(&model)?)?;
    rollback_access(root, &mut old.config, &current)?;
    crate::containers::sync_ports(root, &old)?;
    assert_eq!(old.config.env, current.env);
    assert_eq!(fs::read_to_string(dir.join("env"))?, current.env_text());
    Ok(())
}

#[tokio::test]
async fn one_shot_compose_is_refused_before_preview_start_or_rollback_can_run_init() -> Result<()> {
    for exit in [0, 1] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut item = prepare(root, false)?;
        let model = json!({"services":{
            "web":{"image":"web:test","depends_on":{"init":{"condition":"service_completed_successfully"}}},
            "init":{"image":"db:test","command":format!("touch /data/marker; exit {exit}")}
        }});
        let bytes = serde_json::to_vec(&model)?;
        let cfg = &mut item.config;
        cfg.method = Method::Compose;
        cfg.source = "compose.yaml".into();
        cfg.service = "web".into();
        assert!(
            crate::compose::preview(&bytes, cfg)
                .unwrap_err()
                .to_string()
                .contains("одноразовой")
        );
        assert!(crate::compose::plan(&bytes, cfg, "test").is_err());
        let mut previous = item.clone();
        previous.runtime.release = "b".repeat(32);
        let older = control_dir(root, &previous);
        fs::create_dir_all(&older)?;
        fs::write(older.join("compose.json"), &bytes)?;
        fs::write(older.join("manifest.json"), serde_json::to_vec(&previous)?)?;
        item.runtime.previous = Some(previous.runtime.release);
        fs::write(control_dir(root, &item).join("compose.json"), &bytes)?;
        save(root, &item)?;
        SANDBOX
            .scope(root.into(), async {
                for action in [Change::Start, Change::Restart, Change::Rollback] {
                    assert!(
                        lifecycle(root, &item.config.id(), action)
                            .await
                            .unwrap_err()
                            .to_string()
                            .contains("одноразовой")
                    );
                }
                assert!(!root.join("calls").exists());
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[test]
fn template_domains_distinguish_fixed_primary_local_panel_and_allowed_aliases() -> Result<()> {
    for name in [
        "headscale",
        "adminer",
        "adguard-home",
        "vaultwarden",
        "wg-easy",
        "",
    ] {
        let mut cfg: Config = serde_json::from_value(
            json!({"project":"app","instance":"prod","method":"compose",
            "source":"compose.yaml","template":name,"service":"app","domains":["main.example.test"]}),
        )?;
        let aliases = vec!["main.example.test".to_owned(), "www.example.test".into()];
        let change = vec!["other.example.test".to_owned()];
        assert_eq!(
            cfg.check_domain_change(&aliases).is_ok(),
            matches!(name, "" | "vaultwarden" | "wg-easy")
        );
        assert_eq!(cfg.check_domain_change(&change).is_ok(), name.is_empty());
        if matches!(name, "adminer" | "adguard-home") {
            cfg.domains.clear();
        }
        cfg.check_domain_change(&cfg.domains)?;
    }
    Ok(())
}
