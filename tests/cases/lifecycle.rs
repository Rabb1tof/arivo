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
  "ps --all --quiet "*)
    [ ! -e unavailable ] || exit 1
    if [ -e alive ]; then echo "$id"; fi ;;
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
  "container inspect "*"{{json .Id}}"*)
    [ -e alive ] || exit 1
    [ ! -e stale-reader ] || id=stale
    if [ -e compose ]; then name=$owner-web-1; else name=$owner; fi
    printf '["%s","/%s","%s"]\n' "$id" "$name" "$owner" ;;
  "container inspect "*".State.Status"*)
    [ -e alive ] && [ ! -e lost-inspect ] || exit 1
    label=$owner
    tag=$(cat tag)
    image=$(cat image)
    if [ -e foreign ]; then label=foreign; fi
    if [ -e stale-release ]; then tag=stale; fi
    if [ -e stale-image ]; then image=stale; fi
    if [ -e compose ]; then
      echo "$id|/$owner-web-1|$label|$tag|$owner|web|$image|running"
    else
      echo "$id|/$owner|$label|$tag|||$image|running"
    fi ;;
  "container inspect "*".NetworkSettings.Ports"*)
    [ "$5" = "$id" ] || exit 1
    printf '%s|bridge|' "$id"
    cat bindings ;;
  "container inspect "*)
    [ -e alive ] || exit 1
    echo "/$owner|$owner||true|172.18.0.4" ;;
  "compose "*" up "*)
    [ -s "instances/$owner/active.json" ] || exit 2
    touch compose alive
    exit 1 ;;
  "run "*)
    [ ! -e alive ] || exit 1
    if [ -e lost-run ]; then
      [ -s "instances/$owner/active.json" ] || exit 2
      touch alive
      exit 1
    fi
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
    fs::write(root.join("bindings"), r#"{"9010/tcp":null}"#)?;
    fs::write(root.join("owner"), &owner)?;
    fs::write(root.join("id"), "c".repeat(64))?;
    fs::write(root.join("tag"), &item.runtime.release)?;
    fs::write(root.join("image"), format!("sha256:{}", "a".repeat(64)))?;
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
async fn app_logs_require_an_active_manifest_and_the_same_container_image_and_release() -> Result<()>
{
    for compose in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX
            .scope(root.into(), async {
                let mut item = prepare(root, true)?;
                let id = "c".repeat(64);
                let target = format!("docker:{id}");
                if compose {
                    let owner = item.config.runtime();
                    item.config.method = Method::Compose;
                    item.config.service = "web".into();
                    item.runtime.targets = vec![format!("docker:{owner}-web-1")];
                    let dir = control_dir(root, &item);
                    fs::write(root.join("compose"), "")?;
                    fs::write(root.join("tag"), &item.runtime.release[..12])?;
                    fs::write(
                        dir.join("compose-images.json"),
                        serde_json::to_vec(&json!({"web":format!("sha256:{}","a".repeat(64))}))?,
                    )?;
                    fs::write(dir.join("compose.json"), r#"{"services":{"web":{}}}"#)?;
                    save(root, &item)?;
                }
                app_log(root, &target).await?;
                app_log(root, &format!("{target}~{}", crate::now())).await?;
                app_log(root, "build:foo:prod").await?;
                for invalid in [
                    "server:journal",
                    "panel:arivo",
                    "build:missing:app",
                    "systemd:ssh.service",
                    "docker:external",
                    &item.runtime.targets[0],
                ] {
                    assert!(app_log(root, invalid).await.is_err(), "{invalid}");
                }
                for flag in [
                    "stale-reader",
                    "foreign",
                    "stale-image",
                    "stale-release",
                    "unavailable",
                ] {
                    let path = root.join(flag);
                    fs::write(&path, "")?;
                    assert!(app_log(root, &target).await.is_err(), "{flag}");
                    fs::remove_file(path)?;
                }
                item.runtime.targets.clear();
                save(root, &item)?;
                assert!(app_log(root, &target).await.is_err());
                Ok::<(), anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn rotation_waits_for_deployment_and_requires_a_matching_controlled_image() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    SANDBOX
        .scope(root.into(), async {
            let old = prepare(root, false)?;
            let mut item = old.clone();
            let rotation = crate::containers::logs::Rotation {
                size_mib: 7,
                files: 4,
            };
            item.config.log_rotation = Some(rotation);
            let id = item.config.id();
            let target = item.runtime.targets[0].clone();
            assert!(deploy_review::require_unchanged(&old, &item.config, false).is_err());
            let fields = deploy_review::describe(root, &item.config, None, None)?.summary;
            assert!(
                fields["Ротация логов Docker"]
                    .as_str()
                    .unwrap()
                    .contains("7 МиБ × 4")
            );
            assert!(!root.join("calls").exists());
            save(root, &item)?;
            let probe = r#"  "container inspect "*"LogConfig.Type"*) cat rotation ;;"#;
            fs::write(
                root.join("docker.sh"),
                DOCKER.replace("case \"$*\" in", &format!("case \"$*\" in\n{probe}")),
            )?;
            lifecycle(root, &id, Change::Start).await?;
            let calls = fs::read_to_string(root.join("calls"))?;
            assert!(
                calls.contains("--log-driver json-file --log-opt max-size=7m --log-opt max-file=4")
            );
            let response = json!([
                "c".repeat(64),
                format!("/{}", item.config.runtime()),
                "json-file",
                "7m",
                "4",
                "",
                false
            ]);
            fs::write(root.join("rotation"), response.to_string())?;
            let view = crate::containers::logs::inspect(root, &target, Some(&id)).await?;
            assert_eq!(view["source"], "arivo");
            assert_eq!(view["instance"], id);
            assert_eq!(view["size_bytes"], 7 * 1024 * 1024);
            fs::write(root.join("stale-image"), "")?;
            assert!(
                crate::containers::logs::inspect(root, &target, Some(&id))
                    .await
                    .is_err()
            );
            let calls = fs::read_to_string(root.join("calls"))?;
            assert_eq!(calls.lines().filter(|l| l.starts_with("run ")).count(), 1);
            assert!(!calls.contains("stop --time"));
            assert!(root.join("alive").is_file());
            Ok::<_, anyhow::Error>(())
        })
        .await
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
            let failure = lifecycle(root, &id, Change::Start).await.err().unwrap();
            assert_eq!(
                crate::problem::presentation(&failure).unwrap().key,
                "server.deployment.interrupted"
            );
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

#[test]
fn first_git_review_allows_only_a_matching_manual_reinstall() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut cfg: Config = serde_json::from_value(json!({
        "method":"compose","project":"site","instance":"prod","service":"web",
        "repo":"https://code.example.test/team/shop.git","branch":"main","source":"compose.yaml"
    }))?;
    let folder = state_dir(root, &cfg.id());
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("retained.json"),
        serde_json::to_vec(&json!({
            "id":cfg.id(),"method":"compose","template":"","uid":null,"work":[],"volumes":{},"pending":false
        }))?,
    )?;
    let mut launch = Launch {
        manual_create: true,
        automatic_from: None,
        guard_launch: false,
        reviewed_builds: None,
        reviewed_state: None,
        expected_config: None,
    };
    let revision = "a".repeat(40);
    let pin = Some(revision.as_str());
    crate::uninstall::check_reuse(root, &cfg, launch.fresh_name(&cfg, pin, None)?)?;
    assert!(launch.fresh_name(&cfg, None, None).is_err());
    assert!(launch.fresh_name(&cfg, Some("main"), None).is_err());
    assert!(launch.fresh_name(&cfg, pin, Some("check")).is_err());
    launch.guard_launch = true;
    assert!(launch.fresh_name(&cfg, pin, None).is_err());
    launch.guard_launch = false;
    launch.automatic_from = Some("site:prod");
    assert!(launch.fresh_name(&cfg, pin, None).is_err());
    launch.automatic_from = None;
    cfg.automatic = true;
    assert!(launch.fresh_name(&cfg, pin, None).is_err());
    cfg.automatic = false;
    launch.manual_create = false;
    assert!(
        crate::uninstall::check_reuse(root, &cfg, launch.fresh_name(&cfg, pin, None)?).is_err()
    );
    assert!(launch.fresh_name(&cfg, Some(""), None)?);
    crate::uninstall::check_reuse(root, &cfg, launch.fresh_name(&cfg, None, None)?)?;
    Ok(())
}

#[tokio::test]
async fn compose_path_conflicts_with_custom_routes_are_rejected_before_stopping() -> Result<()> {
    use crate::node_routes::{self, Kind};

    let dir = tempfile::tempdir()?;
    let root = dir.path();
    SANDBOX
        .scope(root.into(), async {
            let mut current = prepare(root, true)?;
            current.config.method = Method::Compose;
            current.config.source = "compose.yaml".into();
            current.config.service = "web".into();
            save(root, &current)?;
            fs::write(root.join("gateway"), "traefik")?;
            let host = &current.config.domains[0];
            let mut table = routes::list(root)?;
            table.get_mut(host).unwrap().external = false;
            let mut custom = node_routes::tests::example(Kind::Http, host, "/api/sub", 8080, 0);
            custom.editor.as_deref_mut().unwrap().spec.priority = 2;
            table.insert(custom.instance.clone(), custom);
            node_routes::validate(&table)?;
            fs::write(root.join("routes.json"), serde_json::to_vec(&table)?)?;
            publish(root, &table)?;
            let mut next = current.clone();
            next.runtime.release = "b".repeat(32);
            let control = control_dir(root, &next);
            fs::create_dir_all(&control)?;
            fs::write(
                control.join("compose.json"),
                br#"{"services":{"web":{},"api":{}}}"#,
            )?;
            for (prefix, reason) in [
                ("/api/sub", "server.node_routes.duplicate"),
                ("/api", "server.node_routes.priority"),
            ] {
                next.config.paths =
                    serde_json::from_value(json!([{"prefix":prefix,"service":"api","port":5010}]))?;
                let preview = preview_on(root, &next.config, false).await.unwrap_err();
                assert_eq!(crate::problem::presentation(&preview).unwrap().key, reason);
                let error = transition(root, next.clone(), Some(current.clone()), true)
                    .await
                    .err()
                    .unwrap();
                assert_eq!(crate::problem::presentation(&error).unwrap().key, reason);
                assert!(!root.join("calls").exists() && root.join("alive").is_file());
                assert_eq!(
                    active(root, &current.config.id())?.fingerprint()?,
                    current.fingerprint()?
                );
                assert_eq!(routes::list(root)?, table);
                assert_eq!(
                    fs::read(root.join("published"))?,
                    serde_json::to_vec(&table)?
                );
            }
            next.config.paths[0].prefix = "/api2".into();
            check_launch(root, &next)?;
            next.config.domains.insert(0, "primary.test".into());
            next.config.redirect_aliases = true;
            let alias = preview_on(root, &next.config, false).await.unwrap_err();
            assert_eq!(
                crate::problem::presentation(&alias).unwrap().key,
                "server.node_routes.sni"
            );
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn rollback_uses_current_paths_and_refuses_a_missing_target_before_stopping() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    SANDBOX
        .scope(root.into(), async {
            let mut current = prepare(root, true)?;
            let id = current.config.id();
            current.config.method = Method::Compose;
            current.config.source = "compose.yaml".into();
            current.config.service = "web".into();
            current.config.paths =
                serde_json::from_value(json!([{"prefix":"/api","service":"api","port":5010}]))?;
            let mut old = current.clone();
            old.runtime.release = "b".repeat(32);
            old.config.domains = vec!["old.example.test".into()];
            old.config.paths =
                serde_json::from_value(json!([{"prefix":"/admin","service":"web","port":9001}]))?;
            old.runtime
                .path_targets
                .insert("/admin".into(), "172.18.0.4:9001".into());
            current.runtime.previous = Some(old.runtime.release.clone());
            let target = control_dir(root, &old);
            fs::create_dir_all(&target)?;
            fs::write(target.join("manifest.json"), serde_json::to_vec(&old)?)?;
            fs::write(
                target.join("compose.json"),
                br#"{"services":{"web":{"image":"web:test"}}}"#,
            )?;
            save(root, &current)?;
            let initial = fs::read(root.join("routes.json"))?;
            let attempt = lifecycle(root, &id, Change::Rollback).await.unwrap_err();
            assert!(attempt.to_string().contains("/api"), "{attempt:#}");
            assert!(!root.join("calls").exists());
            assert_eq!(fs::read(root.join("routes.json"))?, initial);
            assert!(root.join("alive").is_file() && root.join("published").is_file());
            assert_eq!(active(root, &id)?.runtime.release, current.runtime.release);

            let mut candidate = old.clone();
            rollback_access(root, &mut candidate.config, &current.config)?;
            assert_eq!(json!(candidate.config.paths), json!(current.config.paths));
            assert_eq!(candidate.config.domains, current.config.domains);
            fs::write(
                target.join("compose.json"),
                br#"{"services":{"web":{"image":"web:test"},"api":{"image":"api:test"}}}"#,
            )?;
            check_launch(root, &candidate)?;
            let mut other = routes::list(root)?;
            other.get_mut("app.example.test").unwrap().instance = "another:prod".into();
            fs::write(root.join("routes.json"), serde_json::to_vec(&other)?)?;
            assert!(lifecycle(root, &id, Change::Rollback).await.is_err());
            assert!(routes::list(root)? == other);
            assert!(!root.join("calls").exists());
            fs::write(root.join("routes.json"), initial)?;
            current.config.paths.clear();
            rollback_access(root, &mut candidate.config, &current.config)?;
            assert!(candidate.config.paths.is_empty());
            let mut table = routes::list(root)?;
            let mut foreign = table["app.example.test"].clone();
            foreign.instance = "other:prod".into();
            foreign.host = "foreign.example.test".into();
            foreign
                .paths
                .insert("/admin".into(), "172.20.1.1:3100".into());
            table.insert(foreign.host.clone(), foreign.clone());
            fs::write(root.join("routes.json"), serde_json::to_vec(&table)?)?;
            let source = control_dir(root, &current);
            fs::copy(target.join("compose.json"), source.join("compose.json"))?;
            fs::write(
                root.join("docker.sh"),
                r#"set -eu
cd "$FIXTURE"
key=$(cat owner)
case "$*" in
  "compose "*" ps --all --quiet") if [ -e alive ]; then cat id; fi ;;
  "compose "*" down "*) rm alive ;;
  "compose "*" up "*) touch alive ;;
  "compose "*" ps --all --format "*) echo "$key-web-1"; echo "$key-api-1" ;;
  "inspect --format "*".State.Status"*) echo 'running 0 healthy' ;;
  "inspect --format "*) echo "$key" ;;
  "container inspect "*)
    echo "/$key-web-1|$key|web|true|172.18.0.4"
    echo "/$key-api-1|$key|api|true|172.18.0.5" ;;
  *) exit 2 ;;
esac
"#,
            )?;
            lifecycle(root, &id, Change::Rollback).await?;
            let sites = routes::list(root)?;
            assert_eq!(
                sites["app.example.test"].paths,
                BTreeMap::from([("/api".into(), "172.18.0.5:5010".into())])
            );
            assert!(!sites.contains_key("old.example.test"));
            assert!(sites["foreign.example.test"] == foreign);
            let mut restored = active(root, &id)?;
            restored.config.paths.clear();
            restored.runtime.path_targets.clear();
            save(root, &restored)?;
            lifecycle(root, &id, Change::Rollback).await?;
            let sites = routes::list(root)?;
            assert!(sites["app.example.test"].paths.is_empty());
            assert!(sites["foreign.example.test"] == foreign);
            Ok::<_, anyhow::Error>(())
        })
        .await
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
                .contains("one-off job")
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
                            .contains("one-off job")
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

#[tokio::test]
async fn rotation_keeps_docker_and_compose_restarts_and_the_review_shows_actual_overrides()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    SANDBOX.scope(root.into(), async {
        let original = prepare(root, false)?;
        assert!(original.config.restart.is_empty());
        let rotation = crate::containers::logs::Rotation { size_mib: 12, files: 4 };
        let mut next = original.clone();
        next.config.log_rotation = Some(rotation);
        for (setting, policy) in [("", "unless-stopped"), ("on-failure", "on-failure"), ("always", "always")] {
            next.config.restart = setting.into();
            let review = deploy_review::describe(root, &next.config, None, None)?.summary;
            assert!(review["Ротация логов Docker"].as_str().is_some_and(|s| s.contains("12")));
            if setting.is_empty() {
                assert!(review.get("Перезапуск").is_none());
            } else {
                assert_eq!(review["Перезапуск"], format!("unless-stopped → {policy}"));
            }
            fs::write(root.join("calls"), "")?;
            crate::containers::start(root, &mut next).await?;
            let calls = fs::read_to_string(root.join("calls"))?;
            assert!(calls.contains(&format!("--restart {policy} ")));
            assert!(calls.contains("--log-opt max-size=12m --log-opt max-file=4"));
            crate::containers::stop(root, &next).await?;
        }
        let yaml = b"services:\n  web: {image: site:stable, restart: always}\n  helper: {image: redis:alpine, restart: 'on-failure:5'}\n";
        let mut stack = original;
        stack.config.method = Method::Compose;
        stack.config.source = "compose.yaml".into();
        stack.config.service = "web".into();
        stack.config.compose_yaml = std::str::from_utf8(yaml)?.into();
        save(root, &stack)?;
        let before = crate::compose::plan(yaml, &stack.config, "preview")?;
        stack.config.log_rotation = Some(rotation);
        let preserved = crate::compose::plan(yaml, &stack.config, "preview")?;
        let mut expected = before.model;
        for name in ["web", "helper"] {
            expected["services"][name]["logging"] = preserved.model["services"][name]["logging"].clone();
        }
        assert_eq!(preserved.model, expected);
        let review = deploy_review::describe(root, &stack.config, Some(yaml), None)?.summary;
        assert!(review.get("Перезапуск · web").is_none());
        stack.config.restart = "no".into();
        let changed = deploy_review::describe(root, &stack.config, Some(yaml), None)?.summary;
        assert_eq!(changed["Перезапуск · web"], "always → no");
        assert!(changed.get("Перезапуск · helper").is_none());
        let edited = std::str::from_utf8(yaml)?.replace("on-failure:5", "private-restart-expression");
        let review = deploy_review::describe(root, &stack.config, Some(edited.as_bytes()), None)?.summary;
        assert!(review["Перезапуск · helper"].as_str().is_some_and(|v| v.starts_with("on-failure:5 → ")));
        assert!(!review.to_string().contains("private-restart-expression"));
        let variable = std::str::from_utf8(yaml)?.replace("on-failure:5", "${RESTART_POLICY}");
        stack.config.compose_yaml.clone_from(&variable);
        stack.config.env.insert("RESTART_POLICY".into(), "always".into());
        save(root, &stack)?;
        let plan = crate::compose::plan(variable.as_bytes(), &stack.config, "preview")?;
        assert_eq!(plan.model["services"]["helper"]["restart"], "${RESTART_POLICY}");
        stack.config.env.insert("UNRELATED".into(), "fixture-secret".into());
        let unchanged = deploy_review::describe(root, &stack.config, Some(variable.as_bytes()), None)?.summary;
        assert!(unchanged.get("Перезапуск · helper").is_none());
        stack.config.env.insert("RESTART_POLICY".into(), "no".into());
        let changed = deploy_review::describe(root, &stack.config, Some(variable.as_bytes()), None)?.summary;
        let description = changed["Перезапуск · helper"].as_str().unwrap();
        assert!(description.contains("переменных Compose") && description.contains("изменились"));
        for secret in ["RESTART_POLICY", "always", "no", "fixture-secret"] {
            assert!(!changed.to_string().contains(secret));
        }
        Ok(())
    }).await
}

#[tokio::test]
async fn checked_compose_update_preserves_unmodified_registry_service_across_checks() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    SANDBOX.scope(root.into(), async {
        let yaml = "services:\n  web: {image: site:stable}\n  db: {image: data:local, pull_policy: never}\n";
        let image = |c: &str| format!("sha256:{}", c.repeat(64));
        let (stale, active, prior_db, new_db, manifest) =
            (image("a"), image("b"), image("c"), image("d"), image("f"));
        let old = Deployment {
            config: serde_json::from_value(json!({"project":"dual","instance":"prod","method":"compose",
                "source":"compose.yaml","compose_yaml":yaml,"service":"web"}))?,
            runtime: Runtime { release:"1".repeat(32), running:true,
                registry_manifests:BTreeMap::from([("web".to_string(),manifest.clone())]), ..Default::default() },
        };
        old.config.validate()?;
        let initial = control_dir(root, &old);
        fs::create_dir_all(&initial)?;
        fs::write(initial.join("compose-images.json"), serde_json::to_vec(&json!({"web":active, "db":prior_db}))?)?;
        fs::write(initial.join("compose.json"), serde_json::to_vec(&json!({"services":{"web":{"image":active},"db":{"image":prior_db}}}))?)?;
        fs::write(initial.join("compose-source.yaml"), yaml)?;
        save(root,&old)?;
        fs::write(root.join("docker.sh"), r#"set -eu
cd "$FIXTURE"
case "$1" in
  tag) printf '%s' "$2" > "$3" ;;
  compose) [ "$8 $9" = "config -q" ] || exit 3 ;;
  manifest) cat manifest ;;
  image)
    [ "$2" = "inspect" ] && [ "$3" = "--" ] || exit 4
    case "$4" in
      sha256:*) value="$4" ;;
      *) value=$(cat "$4") ;;
    esac
    printf '[{"Id":"%s","RepoDigests":[],"Architecture":"amd64"}]\n' "$value" ;;
  *) exit 2 ;;
esac
"#)?;
        fs::write(root.join("manifest"), serde_json::to_vec(&json!({
            "Descriptor":{"digest":manifest}, "OCIManifest":{"config":{"digest":active}}
        }))?)?;
        fs::write(root.join("site:stable"), &stale)?;
        fs::write(root.join("data:local"), &new_db)?;
        let id = old.config.id();
        let initial = crate::versions::project(root, &id).await?;
        let checked = crate::versions::prepare_project(root, &old, initial["check"].as_str().unwrap()).await?;
        assert_eq!(checked.images["web"], active);
        assert_eq!(checked.images["db"], new_db);
        let mut next = Deployment {
            config: old.config.clone(),
            runtime: Runtime {release:"2".repeat(32), previous: Some(old.runtime.release.clone()), ..Default::default()},
        };
        fs::create_dir_all(control_dir(root, &next))?;
        crate::containers::prepare(root, &mut next, Some(&checked.hash), Some(&checked), Some(&old)).await?;
        assert_eq!(next.runtime.registry_manifests["web"], manifest);
        save(root,&next)?;
        for _ in 0..2 {
            let summary = crate::versions::project(root,&id).await?;
            assert_eq!(summary["available"], false);
            let web = summary["items"].as_array().unwrap().iter().find(|r| r["name"]=="web").unwrap();
            assert_eq!(web["current"], active);
            assert_eq!(web["source"], "registry");
        }
        let source = yaml.as_bytes();
        let plan = crate::compose::plan(source, &next.config, "preview")?;
        let mut moved = checked;
        moved.images.insert("web".into(), image("e"));
        assert!(crate::versions::matching_pins(root, &old, &next, source, &plan, Some(&moved))?.is_empty());
        let changed = yaml.replace("site:stable", "site:new");
        moved.images.insert("web".into(), active);
        let changed_plan = crate::compose::plan(changed.as_bytes(), &next.config, "preview")?;
        assert!(crate::versions::matching_pins(root, &old, &next, changed.as_bytes(), &changed_plan, Some(&moved))?.is_empty());
        Ok(())
    }).await
}

#[tokio::test]
async fn git_compose_keeps_installed_image_after_env_edit_and_readme_only_push() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut old = Deployment {
        config: serde_json::from_value(
            json!({"project":"svc","instance":"prod","repo":"https://code.example.test/team/site.git",
            "method":"compose","service":"web","source":"compose.yaml","branch":"main"}),
        )?,
        runtime: Runtime {
            release: "1".repeat(32),
            revision: "c".repeat(40),
            ..Default::default()
        },
    };
    let source = b"services:\n  web:\n    image: site:stable\n    pull_policy: missing\n";
    let stale = format!("sha256:{}", "a".repeat(64));
    let live = format!("sha256:{}", "b".repeat(64));
    let manifest = format!("sha256:{}", "d".repeat(64));
    old.runtime
        .registry_manifests
        .insert("web".into(), manifest.clone());
    let control = control_dir(root, &old);
    fs::create_dir_all(&control)?;
    fs::write(control.join("compose-source.yaml"), source)?;
    fs::write(
        control.join("compose-images.json"),
        serde_json::to_vec(&json!({"web":live}))?,
    )?;
    let mut next = old.clone();
    next.runtime.release = "2".repeat(32);
    next.runtime.registry_manifests.clear();
    next.config.env.insert("FLAG".into(), "new".into());
    let target = control_dir(root, &next);
    fs::create_dir_all(&target)?;
    fs::write(root.join("cached-tag"), &stale)?;
    fs::write(
        root.join("docker.sh"),
        r#"set -eu
cd "$FIXTURE"
echo "$*" >> calls
case "$*" in
  "image inspect "*) cat cached-tag ;;
  "tag "*) echo "$2" > selected ;;
  "compose "*"config -q") exit 0 ;;
  *) exit 1 ;;
esac
"#,
    )?;
    SANDBOX
        .scope(root.into(), async {
            let checkout = release_dir(&next).join("repo");
            fs::create_dir_all(&checkout)?;
            fs::write(checkout.join("compose.yaml"), source)?;
            crate::containers::prepare(root, &mut next, Some(&digest(source)), None, Some(&old))
                .await?;
            assert_eq!(fs::read_to_string(root.join("selected"))?.trim(), live);
            assert_eq!(fs::read_to_string(root.join("cached-tag"))?, stale);
            assert_eq!(next.runtime.registry_manifests["web"], manifest);
            let receipt: Value =
                serde_json::from_slice(&fs::read(target.join("compose-images.json"))?)?;
            assert_eq!(receipt["web"], live);
            let plan = crate::compose::plan(source, &next.config, "test")?;
            save(root, &old)?;
            let mut preview = json!({"revision":next.runtime.revision});
            deploy_review::attach(&mut preview, root, &next.config, Some(source), None)?;
            assert!(preview["deployment_review"]["Образы Compose"].is_null());
            // A push changes the checkout's SHA, not the explicitly selected
            // registry image. The mutable local tag still resolves to A.
            next.config = old.config.clone();
            next.runtime.revision = "e".repeat(40);
            fs::write(checkout.join("README.md"), "docs only")?;
            deploy_review::require_unchanged(&old, &next.config, false)?;
            let files = deploy_review::git_files(&next.config, &checkout)?;
            let reviewed = deploy_review::verify_files(root, Some(&old), &files)?;
            crate::containers::prepare(root, &mut next, reviewed.as_deref(), None, Some(&old))
                .await?;
            assert_eq!(fs::read_to_string(root.join("selected"))?.trim(), live);
            assert_eq!(next.runtime.registry_manifests["web"], manifest);
            assert_eq!(
                crate::versions::retained_compose(root, &old, &next, source, &plan)?["web"],
                live
            );
            preview["revision"] = json!(next.runtime.revision);
            deploy_review::attach(&mut preview, root, &next.config, Some(source), None)?;
            assert!(preview["deployment_review"]["Образы Compose"].is_null());
            let mut child = next.clone();
            child.config.instance = "feature".into();
            child.config.branch = "feature".into();
            child.config.automatic = true;
            child.config.env.clear();
            deploy_review::require_unchanged(&old, &child.config, true)?;
            let child_plan = crate::compose::plan(source, &child.config, "preview")?;
            assert_eq!(
                crate::versions::retained_compose(root, &old, &child, source, &child_plan)?["web"],
                live
            );
            fs::create_dir_all(control_dir(root, &child))?;
            let work = release_dir(&child).join("repo");
            fs::create_dir_all(&work)?;
            fs::write(work.join("compose.yaml"), source)?;
            crate::containers::prepare(root, &mut child, reviewed.as_deref(), None, Some(&old))
                .await?;
            assert_eq!(child.runtime.registry_manifests["web"], manifest);
            assert_eq!(fs::read_to_string(root.join("selected"))?.trim(), live);
            child.config.automatic = false;
            assert!(
                crate::versions::retained_compose(root, &old, &child, source, &child_plan)?
                    .is_empty()
            );
            fs::remove_file(control.join("compose-images.json"))?;
            assert!(deploy_review::verify_files(root, Some(&old), &files).is_err());
            fs::write(
                control.join("compose-images.json"),
                serde_json::to_vec(&json!({"web":live}))?,
            )?;
            next.runtime.revision.clone_from(&old.runtime.revision);
            let changed = String::from_utf8_lossy(source).replace("stable", "new");
            fs::write(checkout.join("compose.yaml"), changed.as_bytes())?;
            let changed_files = deploy_review::git_files(&next.config, &checkout)?;
            assert!(deploy_review::verify_files(root, Some(&old), &changed_files).is_err());
            let other = crate::compose::plan(changed.as_bytes(), &next.config, "test")?;
            assert!(
                crate::versions::retained_compose(root, &old, &next, changed.as_bytes(), &other)?
                    .is_empty()
            );
            let force = String::from_utf8_lossy(source).replace("missing", "always");
            fs::write(control.join("compose-source.yaml"), &force)?;
            let explicit = crate::compose::plan(force.as_bytes(), &next.config, "test")?;
            assert!(
                crate::versions::retained_compose(root, &old, &next, force.as_bytes(), &explicit)?
                    .is_empty()
            );
            preview["revision"] = json!(next.runtime.revision);
            deploy_review::attach(
                &mut preview,
                root,
                &next.config,
                Some(force.as_bytes()),
                None,
            )?;
            assert!(
                preview["deployment_review"]["Образы Compose"]
                    .as_str()
                    .unwrap()
                    .contains("обновлять всегда")
            );
            Ok::<(), anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn reconciliation_recognizes_only_the_observed_container_and_exact_private_ports()
-> Result<()> {
    for replacing in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX.scope(root.into(), async {
            let old = prepare(root, false)?;
            let id = old.config.id();
            fs::write(root.join("gateway"), "none")?;
            fs::write(root.join("routes.json"), "{}")?;
            let tcp = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            let udp = std::net::UdpSocket::bind(("127.0.0.1", 0))?;
            let tcp_port = tcp.local_addr()?.port();
            let udp_port = udp.local_addr()?.port();
            let mut item = old.clone();
            item.config.domains.clear();
            item.config.direct = true;
            item.config.bind = tcp_port;
            item.config.ports = serde_json::from_value(json!([{"host":udp_port,"protocol":"udp","target":51820}]))?;
            if replacing {
                item.runtime.release = "b".repeat(32);
                item.runtime.previous = Some(old.runtime.release.clone());
                let dir = control_dir(root, &item);
                fs::create_dir_all(&dir)?;
                fs::copy(root.join("image"), dir.join("image"))?;
                fs::write(dir.join("env"), "")?;
            } else {
                fs::remove_file(state_dir(root, &id).join("active.json"))?;
                fs::remove_file(control_dir(root, &item).join("manifest.json"))?;
            }
            item.config.validate()?;
            record_launch(root, &item, replacing.then_some(&old))?;
            fs::write(root.join("tag"), &item.runtime.release)?;
            fs::write(root.join("alive"), "")?;
            let bindings = root.join("bindings");
            let http = json!({"HostIp":"127.0.0.1","HostPort":tcp_port.to_string()});
            let datagram = json!({"HostIp":"127.0.0.1","HostPort":udp_port.to_string()});
            for wrong in [
                json!({}),
                json!({"8080/tcp":[http]}),
                json!({"8080/tcp":[http],"51820/tcp":[datagram]}),
                json!({"8080/tcp":[{"HostIp":"0.0.0.0","HostPort":tcp_port.to_string()}],"51820/udp":[datagram]}),
                json!({"8080/tcp":[http,http],"51820/udp":[datagram]}),
            ] {
                fs::write(&bindings, wrong.to_string())?;
                assert!(lifecycle(root, &id, Change::Reconcile).await.is_err());
                assert!(active(root,&id)?.runtime.publication_pending);
                assert!(!reservations(root)?[0].running);
            }
            fs::write(&bindings, json!({"8080/tcp":[http],"51820/udp":[datagram],"9000/tcp":null}).to_string())?;
            fs::write(root.join("docker.sh"), DOCKER.replace("cat bindings ;;", "cat bindings; cp new-id id ;;"))?;
            fs::write(root.join("new-id"), "e".repeat(64))?;
            assert!(lifecycle(root, &id, Change::Reconcile).await.unwrap_err().to_string().contains("The containers changed"));
            assert!(active(root,&id)?.runtime.publication_pending);
            fs::write(root.join("docker.sh"), DOCKER)?;
            let restored = lifecycle(root, &id, Change::Reconcile).await?;
            assert_eq!(restored["runtime"]["running"], true);
            assert!(!active(root, &id)?.runtime.publication_pending);
            assert_eq!(tcp.local_addr()?.port(), tcp_port);
            assert_eq!(udp.local_addr()?.port(), udp_port);
            Ok::<_,anyhow::Error>(())
        }).await?;
    }
    Ok(())
}

#[tokio::test]
async fn stopped_replacement_commits_only_its_current_disabled_reservations() -> Result<()> {
    for stop in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX
            .scope(root.into(), async {
                let old = prepare(root, false)?;
                let id = old.config.id();
                let former = &old.config.domains[0];
                let reserved = "new.example.test";
                let edited = "edited.example.test";
                let mut next = old.clone();
                next.config.domains = vec![reserved.into()];
                next.runtime.release = "b".repeat(32);
                next.runtime.previous = Some(old.runtime.release.clone());
                let dir = control_dir(root, &next);
                fs::create_dir_all(&dir)?;
                fs::copy(root.join("image"), dir.join("image"))?;
                fs::write(dir.join("env"), "")?;
                record_launch(root, &next, Some(&old))?;
                fs::write(root.join("tag"), &next.runtime.release)?;
                if stop {
                    fs::write(root.join("alive"), "")?;
                }
                let finish = || {
                    lifecycle(
                        root,
                        &id,
                        if stop {
                            Change::Stop
                        } else {
                            Change::Reconcile
                        },
                    )
                };
                let mut before = routes::list(root)?;
                let mut neighbor = before[former].clone();
                neighbor.host = "panel.example.test".into();
                neighbor.instance = "@panel".into();
                neighbor.enabled = true;
                before.insert(neighbor.host.clone(), neighbor.clone());
                let mut conflict = before.clone();
                let mut other = neighbor.clone();
                other.host = reserved.into();
                conflict.insert(reserved.into(), other);
                fs::write(root.join("routes.json"), serde_json::to_vec(&conflict)?)?;
                assert!(finish().await.is_err());
                assert!(active(root, &id)?.runtime.publication_pending);
                assert_eq!(routes::list(root)?, conflict);
                fs::write(root.join("routes.json"), serde_json::to_vec(&before)?)?;
                fs::write(root.join("blocked-proxy"), "")?;
                assert!(finish().await.is_err());
                assert!(active(root, &id)?.runtime.publication_pending);
                assert_eq!(routes::list(root)?, before);
                fs::remove_file(root.join("blocked-proxy"))?;
                finish().await?;
                routes::refresh(root).await?;
                let saved = active(root, &id)?;
                assert_eq!(saved.runtime.release, next.runtime.release);
                assert!(!saved.runtime.running && !saved.runtime.publication_pending);
                let table = routes::list(root)?;
                assert!(!table.contains_key(former));
                assert!(!table[reserved].enabled && table[reserved].target.is_empty());
                assert_eq!(table[&neighbor.host], neighbor);
                let mut reuse = old.config.clone();
                reuse.project = "other".into();
                routes::check_addresses(root, &reuse)?;
                reuse.domains = vec![reserved.into()];
                assert!(routes::check_addresses(root, &reuse).is_err());
                bind_addresses(
                    root,
                    &id,
                    BindingReview {
                        config: &saved.config_version(),
                        direct_running: None,
                    },
                    vec![edited.into()],
                    0,
                    false,
                    false,
                )
                .await?;
                assert!(!routes::list(root)?[edited].enabled);
                lifecycle(root, &id, Change::Start).await?;
                let active = routes::list(root)?;
                assert!(active[edited].enabled && !active[edited].target.is_empty());
                assert!(!active.contains_key(reserved) && !active.contains_key(former));
                assert_eq!(active[&neighbor.host], neighbor);
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn lost_reply_when_replacing_a_release_never_reports_the_previous_image_as_active()
-> Result<()> {
    for refusal in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX.scope(root.into(), async {
            let old = prepare(root, true)?;
            let id = old.config.id();
            let next = Deployment {
                config: old.config.clone(),
                runtime: Runtime {release: "b".repeat(32), previous: Some(old.runtime.release.clone()), ..Default::default()},
            };
            let dir = control_dir(root, &next);
            fs::create_dir_all(&dir)?;
            let image = format!("sha256:{}", "e".repeat(64));
            fs::write(dir.join("image"), &image)?;
            fs::write(dir.join("env"), "")?;
            // Capture exactly what a newly started executor would see at the
            // instant Docker accepted B, before Arivo received any response.
            fs::write(root.join("next"), &next.runtime.release)?;
            fs::write(root.join("docker.sh"), DOCKER.replace(
                "if [ -e lost-run ]; then",
                r#"if [ -e lost-run ]; then
      rm lost-run
      cp "instances/$owner/active.json" at-launch
      cp next tag
      cp "instances/$owner/$(cat tag)/image" image
      if [ -e refusal ]; then touch blocked-stop; fi
    "#).replace("    touch alive ;;","    cp previous tag\n    cp \"instances/$owner/$(cat tag)/image\" image\n    touch alive ;;"))?;
            fs::write(root.join("previous"), &old.runtime.release)?;
            fs::write(root.join("lost-run"), "")?;
            if refusal { fs::write(root.join("refusal"), "")?; }
            let failure=switch(root, next.clone(), Some(old.clone())).await.err().unwrap();
            if refusal{
                assert_eq!(crate::problem::presentation(&failure).unwrap().key,"server.deployment.replacement");
            }
            assert!(root.join("alive").exists());
            let saved = active(root,&id)?;
            if refusal {
                assert_eq!(saved.runtime.release, next.runtime.release);
                assert!(saved.runtime.publication_pending);
                assert_eq!(saved.runtime.previous.as_ref(), Some(&old.runtime.release));
                assert_eq!(saved.runtime.recovery, "replace");
                assert_eq!(saved.exposed()["runtime"]["unknown"], true);
                assert_eq!(saved.exposed()["runtime"]["running"], false);
                assert!(!root.join("published").exists());
                assert!(lifecycle(root,&id,Change::Start).await.is_err());
                fs::remove_file(root.join("blocked-stop"))?;
                for marker in ["stale-image", "stale-release", "foreign", "unavailable"] {
                    fs::write(root.join(marker),"")?;
                    assert!(lifecycle(root,&id,Change::Reconcile).await.is_err());
                    assert!(lifecycle(root,&id,Change::Stop).await.is_err());
                    assert!(root.join("alive").exists() && !root.join("published").exists());
                    fs::remove_file(root.join(marker))?;
                }
                let recovered = lifecycle(root,&id,Change::Reconcile).await?;
                assert_eq!(recovered["runtime"]["release"], next.runtime.release);
                assert!(!active(root, &id)?.runtime.publication_pending);
                assert!(root.join("published").exists());
            } else {
                assert!(saved.runtime.running && !saved.runtime.publication_pending);
                assert_eq!(saved.runtime.release, old.runtime.release);
                assert!(root.join("published").exists());
            }
            verify_release(root, &id, &saved.runtime.release, &saved.config_version()).await?;
            let receipt: Deployment = serde_json::from_slice(&fs::read(root.join("at-launch"))?)?;
            assert_eq!(receipt.runtime.release, next.runtime.release);
            assert!(receipt.runtime.publication_pending && receipt.runtime.targets.is_empty());
            assert_eq!(receipt.runtime.previous.as_ref(), Some(&old.runtime.release));
            let previous: Deployment = serde_json::from_slice(&fs::read(control_dir(root, &old).join("manifest.json"))?)?;
            assert_eq!(previous.runtime.release, old.runtime.release);
            lifecycle(root, &id, Change::Stop).await?;
            assert!(!root.join("alive").exists());
            Ok::<_,anyhow::Error>(())
        }).await?;
    }
    Ok(())
}

#[tokio::test]
async fn first_launch_survives_lost_docker_reply_and_partial_compose_without_claiming_other_resources()
-> Result<()> {
    for compose in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX.scope(root.into(), async {
            let mut item=prepare(root,false)?;
            let id=item.config.id();
            item.runtime.targets.clear();
            item.runtime.endpoint=None;
            let dir=control_dir(root,&item);
            fs::remove_file(state_dir(root,&id).join("active.json"))?;
            fs::remove_file(dir.join("manifest.json"))?;
            if compose{
                item.config.method=Method::Compose;
                item.config.source="compose.yaml".into();
                item.config.service="web".into();
                fs::write(root.join("tag"),&item.runtime.release[..12])?;
                let model=json!({"services":{"web":{"image":"web:test"},"db":{"image":"db:test"}}});
                fs::write(dir.join("compose.json"),serde_json::to_vec(&model)?)?;
                let images=json!({"web":format!("sha256:{}","a".repeat(64)),"db":format!("sha256:{}","b".repeat(64))});
                fs::write(dir.join("compose-images.json"),serde_json::to_vec(&images)?)?;
            }
            fs::write(root.join("lost-run"),"")?;
            fs::write(root.join("blocked-stop"),"")?;
            let result=switch(root,item.clone(),None).await;
            let failure=result.err().unwrap();
            let caption=crate::problem::presentation(&failure).unwrap();
            assert_eq!(caption.key,"server.deployment.first");
            for (tag,expected) in [("en","Initial launch interrupted"),("de","Erster Start unterbrochen"),("ru","Первый запуск прерван")]{
                assert!(caption.render(crate::language::resolve("panel",tag)).contains(expected));
            }
            assert!(root.join("alive").is_file() && !root.join("published").exists());
            let saved=active(root,&id)?;
            assert_eq!(deployment_index(root)?[&id],Some(saved.fingerprint()?));
            assert_eq!(saved.runtime.targets.len(),1);
            assert!(saved.runtime.publication_pending && saved.runtime.recovery=="start");
            assert_eq!(saved.runtime.running,!compose);
            assert!(reservations(root)?.iter().any(|r|r.owner==id));
            assert!(lifecycle(root,&id,Change::Start).await.is_err());
            assert!(lifecycle(root,&id,Change::Restart).await.is_err());
            assert!(verify_release(root,&id,&saved.runtime.release,&saved.config_version()).await.is_err());
            fs::remove_file(root.join("blocked-stop"))?;
            for marker in ["foreign","stale-release","stale-image","unavailable","lost-inspect"] {
                fs::write(root.join(marker),"")?;
                fs::write(root.join("calls"),"")?;
                assert!(lifecycle(root,&id,Change::Reconcile).await.is_err());
                assert!(lifecycle(root,&id,Change::Stop).await.is_err());
                assert!(root.join("alive").exists() && !root.join("published").exists());
                assert!(!fs::read_to_string(root.join("calls"))?.contains("stop --time"));
                fs::remove_file(root.join(marker))?;
            }
            if compose {
                assert!(lifecycle(root,&id,Change::Reconcile).await.is_err());
                assert!(active(root,&id)?.runtime.publication_pending);
                assert!(!root.join("published").exists());
            }else{
                let reconciled=lifecycle(root,&id,Change::Reconcile).await?;
                assert_eq!(reconciled["runtime"]["running"],true);
                assert!(!active(root,&id)?.runtime.publication_pending);
                assert!(root.join("published").exists());
                let evidence=verify_release(root,&id,&saved.runtime.release,&saved.config_version()).await?;
                assert_eq!(evidence["external"],json!(["app.example.test"]));
                assert_eq!(evidence["publication"].as_str().unwrap().len(),64);
                assert!(!evidence.to_string().contains("172.18.0.4"));
                let _hold=lock(root)?;
                assert!(verify_release(root,&id,&saved.runtime.release,&saved.config_version()).await.is_err());
                assert!(lifecycle(root,&id,Change::Stop).await.is_err());
            }
            lifecycle(root,&id,Change::Stop).await?;
            assert!(!root.join("alive").exists() && !root.join("published").exists());
            let settled=active(root,&id)?;
            assert!(!settled.runtime.running && !settled.runtime.publication_pending && settled.runtime.recovery.is_empty());
            let commands=fs::read_to_string(root.join("calls"))?;
            assert!(commands.contains(&format!("stop --time 12 {}", "c".repeat(64))));
            assert!(!commands.contains(" down ") && !commands.contains("volume rm") && !commands.contains("run -d"));
            Ok::<_,anyhow::Error>(())
        }).await?;
    }
    Ok(())
}

#[tokio::test]
async fn first_launch_receipt_handles_crash_before_run_and_successful_compensation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    SANDBOX
        .scope(root.into(), async {
            let mut item = prepare(root, false)?;
            let id = item.config.id();
            let file = state_dir(root, &id).join("active.json");
            fs::remove_file(&file)?;
            item.runtime.targets.clear();
            fs::write(root.join("lost-run"), "")?;
            assert!(switch(root, item.clone(), None).await.is_err());
            assert!(!root.join("alive").exists() && !file.exists());
            assert!(!deployment_index(root)?.contains_key(&id));
            record_launch(root, &item, None)?;
            assert!(record_launch(root, &item, None).is_err());
            assert!(deployment_index(root)?.contains_key(&id));
            assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
            assert!(active(root, &id)?.runtime.publication_pending);
            assert_eq!(
                lifecycle(root, &id, Change::Reconcile).await?["runtime"]["running"],
                false
            );
            assert!(!active(root, &id)?.runtime.publication_pending);
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn systemd_failed_stop_suspends_routes_until_live_release_and_command_match() -> Result<()> {
    for inactive in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX.scope(root.into(),async {
            let mut item=prepare(root,true)?;
            let id=item.config.id();
            let key=item.config.runtime();
            item.config.method=Method::Systemd;
            item.config.source="run".into();
            item.runtime.endpoint=Some("127.0.0.1:8080".into());
            item.runtime.targets=vec![format!("systemd:{key}.service")];
            let launch=format!("/bin/sh {APPS}/{key}/{}.sh",item.runtime.release);
            let unit=unit_file(&item);
            fs::write(&unit,format!("{HEADER}ExecStart={launch}\n"))?;
            let command=release_dir(&item).with_extension("sh");
            fs::create_dir_all(command.parent().unwrap())?;
            fs::write(&command,"exec app")?;
            fs::write(control_dir(root,&item).join("command"),"exec app")?;
            fs::write(root.join("systemctl.sh"),r#"set -eu
cd "$FIXTURE"
echo "$*" >>ctl-calls
case "$1" in
  disable|stop) exit 1 ;;
  show) cat report ;;
  is-active) [ -e alive ] ;;
  *) exit 2 ;;
esac
"#)?;
            let report=|state:&str,pid:u32|format!("FragmentPath={}\nLoadState=loaded\nNeedDaemonReload=no\nActiveState={state}\nMainPID={pid}\nUnitFileState=enabled\nDropInPaths=\nExecStart={{ path=/bin/sh ; argv[]={launch} ; }}\n",unit.display());
            fs::write(root.join("report"),report("active",111))?;
            save(root,&item)?;
            check_direct_state(root,&item,true).await?;
            app_log(root,&item.runtime.targets[0]).await?;
            assert!(app_log(root,"systemd:ssh.service").await.is_err());
            fs::write(root.join("report"),report("active",111).replace(&launch,"another-release"))?;
            assert!(app_log(root,&item.runtime.targets[0]).await.is_err());
            for invalid in [report("inactive",0),report("activating",0),report("active",0)] {
                fs::write(root.join("report"),invalid)?;
                assert!(check_direct_state(root,&item,true).await.is_err());
            }
            fs::write(root.join("report"),report("active",111))?;
            let failure=lifecycle(root,&id,Change::Stop).await.unwrap_err();
            assert_eq!(crate::problem::presentation(&failure).unwrap().key,"server.deploy.unpublished");
            assert!(failure.to_string().contains("Publication removed"));
            let pending=active(root,&id)?;
            assert!(pending.runtime.publication_pending && pending.runtime.recovery=="stop");
            routes::refresh(root).await?;
            assert!(!routes::list(root)?["app.example.test"].enabled);
            assert!(verify_release(root,&id,&item.runtime.release,&item.config_version()).await.is_err());
            fs::write(&command,"changed")?;
            assert!(lifecycle(root,&id,Change::Reconcile).await.is_err());
            fs::write(&command,"exec app")?;
            for broken in [report("activating",0),report("active",111).replace(&launch,"another-release"),report("active",0)]{
                fs::write(root.join("report"),broken)?;
                assert!(lifecycle(root,&id,Change::Reconcile).await.is_err());
                assert!(!root.join("published").exists());
                assert!(active(root,&id)?.runtime.publication_pending);
            }
            let valid=if inactive {report("inactive",0)}else{report("active",111)};
            fs::write(root.join("report"),&valid)?;
            lifecycle(root,&id,Change::Reconcile).await?;
            assert_eq!(routes::list(root)?["app.example.test"].enabled,!inactive);
            let current=active(root,&id)?;
            assert_eq!(current.runtime.running,!inactive);
            assert!(!current.runtime.publication_pending && current.runtime.recovery.is_empty());
            assert!(lifecycle(root,&id,Change::Reconcile).await.is_err());
            assert!(!fs::read_to_string(root.join("ctl-calls"))?.contains("restart"));
            if !inactive{
                verify_release(root,&id,&item.runtime.release,&item.config_version()).await?;
                routes::suspend_for_removal(root,&id,routes::apply).await?;
                assert!(verify_release(root,&id,&item.runtime.release,&item.config_version()).await.is_err());
                item.config.domains.clear();
                item.config.port=0;
                item.runtime.endpoint=None;
                save(root,&item)?;
                let version=item.config_version();
                let verify=||verify_release(root,&id,&item.runtime.release,&version);
                for wrong in [valid.replace(&launch,"another-release"),valid.replace("DropInPaths=","DropInPaths=override.conf")] {
                    fs::write(root.join("report"),wrong)?;
                    assert!(verify().await.is_err());
                }
                fs::remove_file(root.join("report"))?;
                assert!(verify().await.is_err());
                fs::write(root.join("report"),valid)?;
                assert_eq!(verify().await?["systemd_verified"],true);
            }
            Ok::<_,anyhow::Error>(())
        }).await?;
    }
    Ok(())
}

#[tokio::test]
async fn same_release_rebind_retains_the_exact_intent_until_docker_confirms_it() -> Result<()> {
    for mode in ["success", "offline", "blocked", "restore"] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX
            .scope(root.into(), async {
                let mut item = prepare(root, true)?;
                let id = item.config.id();
                let port = 18080;
                item.config.domains.clear();
                item.config.direct = true;
                item.config.bind = port;
                item.runtime.endpoint = Some(format!("127.0.0.1:{port}"));
                item.runtime.previous = Some("b".repeat(32));
                save(root, &item)?;
                fs::write(root.join("gateway"), "none")?;
                fs::write(root.join("routes.json"), "{}")?;
                fs::remove_file(root.join("published"))?;
                let mapping = |ip: &str| {
                    json!({"8080/tcp":[{"HostIp":ip,"HostPort":port.to_string()}]}).to_string()
                };
                fs::write(root.join("bindings"), mapping("127.0.0.1"))?;
                fs::write(root.join("public"), mapping("0.0.0.0"))?;
                fs::write(root.join("next-id"), "d".repeat(64))?;
                fs::write(root.join("mode"), mode)?;
                // Docker accepts a launch before replying. Observe the on-disk
                // receipt at that instant, including a failed compensating launch.
                fs::write(
                    root.join("docker.sh"),
                    DOCKER.replace(
                        "if [ -e lost-run ]; then",
                        r#"
    cp "instances/$owner/active.json" at-launch
    case "$*" in
      *"--publish 0.0.0.0:18080:8080"*)
        if [ "$(cat mode)" = restore ]; then exit 1; fi
        cp public bindings ;;
      *) [ "$(cat mode)" = restore ] || exit 2 ;;
    esac
    cp next-id id
    touch alive
    case "$(cat mode)" in
      success) exit 0 ;;
      blocked) touch blocked-stop ;;
      *) touch unavailable ;;
    esac
    exit 1
    if [ -e lost-run ]; then"#,
                    ),
                )?;
                let result = bind_addresses(
                    root,
                    &id,
                    BindingReview {
                        config: &item.config_version(),
                        direct_running: Some(true),
                    },
                    vec![],
                    port,
                    false,
                    true,
                )
                .await;
                assert_eq!(result.is_ok(), mode == "success");
                let receipt: Deployment =
                    serde_json::from_slice(&fs::read(root.join("at-launch"))?)?;
                let expected = if mode == "restore" { 0 } else { port };
                assert_eq!(receipt.config.publish, expected);
                assert_eq!(receipt.runtime.previous, item.runtime.previous);
                assert!(receipt.runtime.launch_unverified() && receipt.runtime.targets.is_empty());
                assert!(root.join("alive").is_file());
                let saved = active(root, &id)?;
                assert_eq!(saved.runtime.publication_pending, mode != "success");
                assert_eq!(saved.config.publish, expected);
                if mode != "success" {
                    let marker = if mode == "blocked" {
                        "blocked-stop"
                    } else {
                        "unavailable"
                    };
                    assert!(lifecycle(root, &id, Change::Start).await.is_err());
                    fs::remove_file(root.join(marker))?;
                    for name in ["foreign", "stale-image", "stale-release"] {
                        fs::write(root.join(name), "")?;
                        assert!(lifecycle(root, &id, Change::Reconcile).await.is_err());
                        assert!(lifecycle(root, &id, Change::Stop).await.is_err());
                        fs::remove_file(root.join(name))?;
                    }
                    let before = fs::read(root.join("bindings"))?;
                    fs::write(root.join("bindings"), mapping("127.0.0.2"))?;
                    assert!(lifecycle(root, &id, Change::Reconcile).await.is_err());
                    assert!(active(root, &id)?.runtime.publication_pending);
                    fs::write(root.join("bindings"), before)?;
                    lifecycle(root, &id, Change::Reconcile).await?;
                }
                let after = active(root, &id)?;
                check_direct_state(root, &after, true).await?;
                assert_eq!(after.runtime.previous, item.runtime.previous);
                assert_eq!(after.config.publish, expected);
                assert!(!after.runtime.publication_pending);
                lifecycle(root, &id, Change::Stop).await?;
                assert!(!root.join("alive").exists());
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn direct_publication_never_uses_an_old_stop_decision_or_a_partial_docker_inventory()
-> Result<()> {
    for running in [false, true] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        SANDBOX
            .scope(root.into(), async {
                let mut item = prepare(root, running)?;
                let id = item.config.id();
                let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
                    .local_addr()?
                    .port();
                item.config.domains.clear();
                item.config.direct = true;
                item.config.bind = port;
                item.runtime.endpoint = Some(format!("127.0.0.1:{port}"));
                fs::write(
                    root.join("bindings"),
                    json!({"8080/tcp":[{"HostIp":"127.0.0.1","HostPort":port.to_string()}]})
                        .to_string(),
                )?;
                save(root, &item)?;
                fs::write(root.join("routes.json"), "{}")?;
                fs::write(root.join("gateway"), "none")?;
                let version = item.config_version();
                let apply = async |direct_running| {
                    bind_addresses(
                        root,
                        &id,
                        BindingReview {
                            config: &version,
                            direct_running,
                        },
                        vec![],
                        port,
                        false,
                        true,
                    )
                    .await
                };
                // Same release and addresses, but Start or Stop already won.
                assert_eq!(
                    apply(Some(!running)).await.unwrap_err().to_string(),
                    BIND_STATE.to_string()
                );
                assert_eq!(
                    apply(None).await.unwrap_err().to_string(),
                    BIND_MODE.to_string()
                );
                fs::write(root.join("gateway"), "caddy")?;
                assert_eq!(
                    apply(Some(running)).await.unwrap_err().to_string(),
                    BIND_MODE.to_string()
                );
                fs::write(root.join("gateway"), "none")?;

                // The manifest agrees with the request, but the live process
                // has changed outside the panel or cannot be inspected.
                fs::write(root.join("unavailable"), "")?;
                assert_eq!(
                    apply(Some(running)).await.unwrap_err().to_string(),
                    BIND_STATE.to_string()
                );
                fs::remove_file(root.join("unavailable"))?;
                if running {
                    fs::write(root.join("stale-image"), "")?;
                    assert_eq!(
                        apply(Some(true)).await.unwrap_err().to_string(),
                        BIND_STATE.to_string()
                    );
                    fs::remove_file(root.join("stale-image"))?;
                    fs::remove_file(root.join("alive"))?;
                    assert_eq!(
                        apply(Some(true)).await.unwrap_err().to_string(),
                        BIND_STATE.to_string()
                    );
                    fs::write(root.join("alive"), "")?;
                } else {
                    fs::write(root.join("alive"), "")?;
                    assert_eq!(
                        apply(Some(false)).await.unwrap_err().to_string(),
                        BIND_STATE.to_string()
                    );
                    fs::remove_file(root.join("alive"))?;
                }
                assert_eq!(active(root, &id)?.fingerprint()?, item.fingerprint()?);
                let before = fs::read_to_string(root.join("calls"))?;
                assert!(!before.lines().any(|line| line.starts_with("stop ")
                    || line.starts_with("rm ")
                    || line.starts_with("run ")));
                let confirmed = apply(Some(running)).await?;
                assert_eq!(confirmed["runtime"]["running"], running);
                assert_eq!(confirmed["config"]["publish"], port);
                let log = fs::read_to_string(root.join("calls"))?;
                assert_eq!(
                    log.lines().filter(|line| line.starts_with("stop ")).count(),
                    usize::from(running)
                );
                assert_eq!(
                    log.lines().filter(|line| line.starts_with("run ")).count(),
                    usize::from(running)
                );
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn external_container_grants_follow_the_full_name_and_exact_docker_id() -> Result<()> {
    use crate::external::{Operation, execute, granted};
    for size in [64, 65, 89, 128] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let name = "n".repeat(size);
        let target = format!("docker:{name}");
        let id = "a".repeat(64);
        fs::write(
            root.join("docker.sh"),
            r#"set -eu
cd "$FIXTURE"
case "$1" in
  container) [ "$2" = inspect ] && [ "$3" = -- ] && [ "$4" = "$(cat name)" ]
    printf '[{"Name":"/%s","Id":"%s","State":{"Status":"running"}}]\n' "$4" "$(cat id)" ;;
  stop) echo "$*" >> calls ;;
  *) exit 2 ;;
esac"#,
        )?;
        fs::write(root.join("name"), &name)?;
        fs::write(root.join("id"), &id)?;
        SANDBOX
            .scope(root.into(), async {
                let expected = crate::docker_inventory::Expected {
                    container: id.clone(),
                    phase: "running".into(),
                };
                let run = |op| execute(root, &target, op, false, None, Some(&expected));
                assert!(run(Operation::Stop).await.is_err());
                run(Operation::Grant).await?;
                assert!(granted(root, &target, &id));
                run(Operation::Stop).await?;
                fs::write(root.join("id"), "b".repeat(64))?;
                assert!(run(Operation::Stop).await.is_err());
                assert!(run(Operation::Revoke).await.is_err());
                let replacement = crate::docker_inventory::Expected {
                    container: "b".repeat(64),
                    phase: "running".into(),
                };
                execute(
                    root,
                    &target,
                    Operation::Revoke,
                    false,
                    None,
                    Some(&replacement),
                )
                .await?;
                assert!(!granted(root, &target, &id));
                assert_eq!(
                    fs::read_to_string(root.join("calls"))?,
                    format!("stop {id}\n")
                );
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn long_compose_names_survive_launch_verification_recovery_and_stop() -> Result<()> {
    for size in [39, 40, 64] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        SANDBOX.scope(root.into(), async {
            let main = "a".repeat(size);
            let worker = "b".repeat(size);
            let yaml = format!("services:\n  {main}:\n    image: site:stable\n    pull_policy: never\n  {worker}:\n    image: jobs:stable\n    pull_policy: never\n");
            let mut item = Deployment {
                config: serde_json::from_value(json!({"project":"foo","instance":"prod","method":"compose","service":main,"source":"compose.yaml","compose_yaml":yaml}))?,
                runtime: Runtime { release:"d".repeat(32), ..Default::default() },
            };
            item.config.validate()?;
            let id = item.config.id();
            let key = item.config.runtime();
            fs::create_dir_all(control_dir(root, &item))?;
            for (file, value) in [("key", &key),("main", &main),("worker", &worker)] {
                fs::write(root.join(file), value)?;
            }
            fs::write(root.join("ids"), format!("{}\n{}\n", "a".repeat(64), "b".repeat(64)))?;
            fs::write(root.join("image"), format!("sha256:{}", "e".repeat(64)))?;
            fs::write(root.join("docker.sh"), r#"set -eu
cd "$FIXTURE"
key=$(cat key)
image=$(cat image)
case "$*" in
  "image inspect "*) echo "$image" ;;
  "tag "*|"compose "*"config -q") : ;;
  "compose "*" up "*) touch alive ;;
  "compose "*" ps --all --format "*)
    for service in $(cat main) $(cat worker); do echo "$key-$service-1"; done ;;
  "container inspect "*".State.Status"*)
    case "$5" in a*) service=$(cat main) ;; b*) service=$(cat worker) ;; *) exit 2 ;; esac
    [ ! -e stale-image ] || image=other
    echo "$5|/$key-$service-1|$key|dddddddddddd|$key|$service|$image|running" ;;
  "container inspect "*".NetworkSettings.Ports"*)
    echo "$5|default|{}"
    if [ -e extra ]; then
      echo "$6|default|$(cat extra)"
    else
      echo "$6|default|{}"
    fi ;;
  "container inspect "*)
    for service in $(cat main) $(cat worker); do echo "/$key-$service-1|$key|$service|true|172.18.0.4"; done ;;
  "inspect --format "*".State.Status"*) echo 'running 0 healthy' ;;
  "inspect --format "*) echo "$key" ;;
  "ps --all --quiet "*|"compose "*" ps --all --quiet")
    if [ -e alive ]; then cat ids; fi ;;
  "compose "*" down "*) rm alive ;;
  *) exit 2 ;;
esac
"#)?;
            crate::containers::prepare(root, &mut item, Some(&digest(&yaml)), None, None).await?;
            let mut live = switch(root, item, None).await?;
            assert_eq!(live.runtime.targets.len(), 2);
            for name in [&main,&worker] {
                let target = format!("docker:{key}-{name}-1");
                assert!(live.runtime.targets.contains(&target));
                assert_eq!(crate::broker::unit(&target)?.1.len(), size + 25);
                assert!(crate::broker::restart_target(&target).is_err());
            }
            verify_release(root, &id, &live.runtime.release, &live.config_version()).await?;
            if size == 64 {
                fs::write(root.join("extra"),r#"{"443/tcp":[{"HostIp":"0.0.0.0","HostPort":"9443"}]}"#)?;
                assert!(verify_release(root, &id, &live.runtime.release, &live.config_version()).await.is_err());
                fs::remove_file(root.join("extra"))?;
                fs::write(root.join("stale-image"), "")?;
                assert!(verify_release(root, &id, &live.runtime.release, &live.config_version()).await.is_err());
                fs::remove_file(root.join("stale-image"))?;
            }
            live.runtime.publication_pending = true;
            live.runtime.recovery = "start".into();
            live.runtime.targets.clear();
            save(root, &live)?;
            let recovered = lifecycle(root, &id, Change::Reconcile).await?;
            assert_eq!(recovered["runtime"]["running"],true);
            assert_eq!(recovered["runtime"]["targets"].as_array().unwrap().len(),2);
            lifecycle(root, &id, Change::Stop).await?;
            assert!(!root.join("alive").exists() && !active(root, &id)?.runtime.running);
            Ok::<_,anyhow::Error>(())
        }).await?;
    }
    Ok(())
}

#[tokio::test]
async fn worker_source_requires_confirmed_stopped_processes_or_a_current_running_release()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    SANDBOX
        .scope(root.into(), async {
            let mut item = prepare(root, false)?;
            item.config.domains.clear();
            item.config.port = 0;
            item.runtime.endpoint = None;
            save(root, &item)?;
            let id = item.config.id();
            let stopped = crate::placement::identity(&item)?;
            assert_eq!(check_worker_source(root, &id, &stopped).await?, true);
            for marker in ["unavailable", "alive"] {
                fs::write(root.join(marker), "")?;
                assert!(
                    check_worker_source(root, &id, &stopped).await.is_err(),
                    "{marker}"
                );
                fs::remove_file(root.join(marker))?;
            }
            let mut pending = item.clone();
            mark_launch(&mut pending, false);
            save(root, &pending)?;
            assert!(
                check_worker_source(root, &id, &crate::placement::identity(&pending)?)
                    .await
                    .is_err()
            );
            item.runtime.running = true;
            save(root, &item)?;
            let live = crate::placement::identity(&item)?;
            assert!(check_worker_source(root, &id, &live).await.is_err());
            fs::write(root.join("alive"), "")?;
            assert!(check_worker_source(root, &id, &stopped).await.is_err());
            assert_eq!(check_worker_source(root, &id, &live).await?, true);
            fs::write(root.join("stale-image"), "")?;
            assert!(check_worker_source(root, &id, &live).await.is_err());
            assert!(!fs::read_to_string(root.join("calls"))?.contains("stop --time"));
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn worker_and_published_destination_both_require_the_installed_image() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    SANDBOX
        .scope(root.into(), async {
            let mut item = prepare(root, true)?;
            for worker in [true, false] {
                item.config.domains = if worker {
                    vec![]
                } else {
                    vec!["app.example.test".into()]
                };
                item.config.port = if worker { 0 } else { 8080 };
                item.runtime.endpoint = (!worker).then(|| "172.18.0.4:8080".into());
                if !worker {
                    let mut routes = routes::list(root)?;
                    routes.get_mut("app.example.test").unwrap().target = "172.18.0.4:8080".into();
                    fs::write(root.join("routes.json"), serde_json::to_vec(&routes)?)?;
                }
                save(root, &item)?;
                let id = item.config.id();
                let expected = item.config_version();
                verify_release(root, &id, &item.runtime.release, &expected).await?;
                fs::write(
                    root.join("bindings"),
                    r#"{"5010/udp":[{"HostIp":"0.0.0.0","HostPort":"15010"}]}"#,
                )?;
                assert!(
                    verify_release(root, &id, &item.runtime.release, &expected)
                        .await
                        .is_err()
                );
                fs::write(root.join("bindings"), r#"{"5010/udp":null}"#)?;
                for flag in ["stale-image", "foreign", "stale-release", "unavailable"] {
                    fs::write(root.join(flag), "")?;
                    assert!(
                        verify_release(root, &id, &item.runtime.release, &expected)
                            .await
                            .is_err(),
                        "{flag}, worker={worker}"
                    );
                    fs::remove_file(root.join(flag))?;
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn destination_requires_live_docker_bindings_for_public_http_and_udp() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    SANDBOX
        .scope(root.into(), async {
            let mut item = prepare(root, true)?;
            item.config.domains.clear();
            item.config.direct = true;
            item.config.publish = 18080;
            item.config.direct_public = true;
            item.config.ports = serde_json::from_value(
                json!([{"host":18520,"target":51820,"protocol":"udp","public":true}]),
            )?;
            item.runtime.endpoint = Some("127.0.0.1:8080".into());
            fs::write(root.join("routes.json"), "{}")?;
            save(root, &item)?;
            let id = item.config.id();
            let http = json!([{"HostIp":"0.0.0.0","HostPort":"18080"},
                              {"HostIp":"127.0.0.1","HostPort":"8080"}]);
            let udp = json!([{"HostIp":"0.0.0.0","HostPort":"18520"}]);
            for invalid in [
                json!({"8080/tcp":http}),
                json!({"8080/tcp":http,"51820/tcp":udp}),
                json!({"8080/tcp":[{"HostIp":"127.0.0.1","HostPort":"18080"}],"51820/udp":udp}),
            ] {
                fs::write(root.join("bindings"), serde_json::to_vec(&invalid)?)?;
                let error =
                    verify_release(root, &id, &item.runtime.release, &item.config_version())
                        .await
                        .unwrap_err();
                let message = crate::problem::presentation(&error).unwrap();
                assert_eq!(message.key, "server.service_action.binding");
                let ru = message.render(crate::language::resolve("panel", "ru"));
                assert!(ru.contains("внешний порт"));
            }
            let live = json!({"8080/tcp":http,"51820/udp":udp});
            fs::write(root.join("bindings"), serde_json::to_vec(&live)?)?;
            verify_release(root, &id, &item.runtime.release, &item.config_version()).await?;
            // Sharing the public and local TCP port produces a single
            // wildcard mapping. A stale second local binding is not current.
            item.config.bind = item.config.publish;
            item.runtime.endpoint = Some("127.0.0.1:18080".into());
            save(root, &item)?;
            assert!(
                verify_release(root, &id, &item.runtime.release, &item.config_version())
                    .await
                    .is_err()
            );
            fs::write(
                root.join("bindings"),
                json!({"8080/tcp":[http[0]],"51820/udp":udp}).to_string(),
            )?;
            verify_release(root, &id, &item.runtime.release, &item.config_version()).await?;
            item.config.direct_public = false;
            item.config.publish = 0;
            item.config.bind = 0;
            item.config.port = 0;
            item.runtime.endpoint = None;
            fs::write(root.join("bindings"), json!({"51820/udp":udp}).to_string())?;
            save(root, &item)?;
            verify_release(root, &id, &item.runtime.release, &item.config_version()).await?;
            Ok::<_, anyhow::Error>(())
        })
        .await
}

#[test]
fn mixed_compose_keeps_only_the_unchanged_registry_image_during_a_git_env_edit() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let old = Deployment {
        config: serde_json::from_value(
            json!({"project":"svc","instance":"prod","repo":"https://code.example.test/team/site.git",
            "method":"compose","service":"web","source":"compose.yaml","branch":"main","env":{"IMAGE_TAG":"v1"}}),
        )?,
        runtime: Runtime {
            release: "1".repeat(32),
            revision: "c".repeat(40),
            ..Default::default()
        },
    };
    let source=b"services:\n  web:\n    build: .\n  db:\n    image: data:stable\n    pull_policy: missing\n  agent:\n    image: agent:${IMAGE_TAG}\n  refresh:\n    image: extra:latest\n    pull_policy: always\n";
    let installed = format!("sha256:{}", "b".repeat(64));
    let pins = json!({"web":format!("sha256:{}","1".repeat(64)),"db":installed,
        "agent":format!("sha256:{}","2".repeat(64)),"refresh":format!("sha256:{}","3".repeat(64))});
    let dir = control_dir(root, &old);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("compose-source.yaml"), source)?;
    fs::write(dir.join("compose-images.json"), serde_json::to_vec(&pins)?)?;
    save(root, &old)?;
    let mut next = old.clone();
    next.runtime.release = "2".repeat(32);
    next.config.env.insert("IMAGE_TAG".into(), "v2".into());
    let plan = crate::compose::plan(source, &next.config, "review")?;
    assert_eq!(plan.builds.len(), 1);
    let retained = crate::versions::retained_compose(root, &old, &next, source, &plan)?;
    assert_eq!(
        retained,
        BTreeMap::from([("db".to_owned(), installed.clone())])
    );
    // Editing a different service must not re-resolve db. An explicit
    // change of db's pull policy must invalidate just its own pin.
    let revised = String::from_utf8_lossy(source).replace("agent:", "changed:");
    next.runtime.revision = "d".repeat(40);
    let revised_plan = crate::compose::plan(revised.as_bytes(), &next.config, "review")?;
    let kept =
        crate::versions::retained_compose(root, &old, &next, revised.as_bytes(), &revised_plan)?;
    assert_eq!(kept, BTreeMap::from([("db".to_owned(), installed)]));
    let revised = revised.replace("missing", "never");
    let revised_plan = crate::compose::plan(revised.as_bytes(), &next.config, "review")?;
    assert!(
        crate::versions::retained_compose(root, &old, &next, revised.as_bytes(), &revised_plan)?
            .is_empty()
    );
    let mut preview = json!({"revision":next.runtime.revision});
    deploy_review::attach(&mut preview, root, &next.config, Some(source), None)?;
    let notice = preview["deployment_review"]["Образы Compose"]
        .as_str()
        .unwrap();
    assert!(
        notice.contains("agent")
            && notice.contains("refresh")
            && !notice.contains("db")
            && !notice.contains("web")
    );
    Ok(())
}
