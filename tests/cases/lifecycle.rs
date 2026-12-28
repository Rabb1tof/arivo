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

#[tokio::test]
async fn git_compose_env_edit_uses_the_installed_image_at_the_same_commit_only() -> Result<()> {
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
            next.runtime.revision = "e".repeat(40);
            assert!(
                crate::versions::retained_compose(root, &old, &next, source, &plan)?.is_empty()
            );
            preview["revision"] = json!(next.runtime.revision);
            deploy_review::attach(&mut preview, root, &next.config, Some(source), None)?;
            assert!(
                preview["deployment_review"]["Образы Compose"]
                    .as_str()
                    .unwrap()
                    .contains("Новый коммит")
            );
            next.runtime.revision.clone_from(&old.runtime.revision);
            let changed = String::from_utf8_lossy(source).replace("stable", "new");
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
            assert!(result.err().is_some_and(|e|e.to_string().contains("Первый запуск прерван")));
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
            record_first_launch(root, &item)?;
            assert!(record_first_launch(root, &item).is_err());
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
            for invalid in [report("inactive",0),report("activating",0),report("active",0)] {
                fs::write(root.join("report"),invalid)?;
                assert!(check_direct_state(root,&item,true).await.is_err());
            }
            fs::write(root.join("report"),report("active",111))?;
            let failure=lifecycle(root,&id,Change::Stop).await.unwrap_err();
            assert!(failure.to_string().contains("Публикация снята"));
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
            fs::write(root.join("report"),valid)?;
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
                save(root,&item)?;
                verify_release(root,&id,&item.runtime.release,&item.config_version()).await?;
            }
            Ok::<_,anyhow::Error>(())
        }).await?;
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
                    BIND_STATE
                );
                assert_eq!(apply(None).await.unwrap_err().to_string(), BIND_MODE);
                fs::write(root.join("gateway"), "caddy")?;
                assert_eq!(
                    apply(Some(running)).await.unwrap_err().to_string(),
                    BIND_MODE
                );
                fs::write(root.join("gateway"), "none")?;

                // The manifest agrees with the request, but the live process
                // has changed outside the panel or cannot be inspected.
                fs::write(root.join("unavailable"), "")?;
                assert_eq!(
                    apply(Some(running)).await.unwrap_err().to_string(),
                    BIND_STATE
                );
                fs::remove_file(root.join("unavailable"))?;
                if running {
                    fs::write(root.join("stale-image"), "")?;
                    assert_eq!(apply(Some(true)).await.unwrap_err().to_string(), BIND_STATE);
                    fs::remove_file(root.join("stale-image"))?;
                    fs::remove_file(root.join("alive"))?;
                    assert_eq!(apply(Some(true)).await.unwrap_err().to_string(), BIND_STATE);
                    fs::write(root.join("alive"), "")?;
                } else {
                    fs::write(root.join("alive"), "")?;
                    assert_eq!(
                        apply(Some(false)).await.unwrap_err().to_string(),
                        BIND_STATE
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
            let http = json!([{"HostIp":"0.0.0.0","HostPort":"18080"}]);
            let udp = json!([{"HostIp":"0.0.0.0","HostPort":"18520"}]);
            for invalid in [
                json!({"8080/tcp":http}),
                json!({"8080/tcp":http,"51820/tcp":udp}),
                json!({"8080/tcp":[{"HostIp":"127.0.0.1","HostPort":"18080"}],"51820/udp":udp}),
            ] {
                fs::write(root.join("bindings"), serde_json::to_vec(&invalid)?)?;
                assert!(
                    verify_release(root, &id, &item.runtime.release, &item.config_version())
                        .await
                        .unwrap_err()
                        .to_string()
                        .contains("внешний порт")
                );
            }
            let live = json!({"8080/tcp":http,"51820/udp":udp});
            fs::write(root.join("bindings"), serde_json::to_vec(&live)?)?;
            verify_release(root, &id, &item.runtime.release, &item.config_version()).await?;
            item.config.direct_public = false;
            item.config.publish = 0;
            item.config.port = 0;
            item.runtime.endpoint = None;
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
    assert_eq!(retained, BTreeMap::from([("db".to_owned(), installed)]));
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
