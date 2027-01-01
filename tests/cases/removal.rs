//! Use only disposable local files and captured inspection results. No
//! service manager, package installer or Docker socket is needed here.
use super::*;
use crate::{
    deploy::{Change, Runtime},
    runtime,
};
use serde_json::json;
use std::os::unix::fs::symlink;

const RELEASE: &str = "0123456789abcdef0123456789abcdef";
pub(super) fn deployment(method: Method, instance: &str) -> Result<Deployment> {
    Ok(Deployment {
        config: serde_json::from_value(json!({
            "project":"site","instance":instance,"method":method,"source":"app",
            "env":{"PASSWORD":"never-copy-this"},"start":"never-copy-this",
        }))?,
        runtime: Runtime {
            release: RELEASE.into(),
            ..Runtime::default()
        },
    })
}

pub(super) fn local_plan(root: &Path, item: &Deployment, purge: bool) -> Result<Removal> {
    let id = item.config.id();
    let key = item.config.runtime();
    let dir = runtime::state_dir(root, &id);
    fs::create_dir_all(dir.join(RELEASE))?;
    runtime::save(root, item)?;
    let method = serde_json::to_value(item.config.method)?;
    write_atomic(
        &dir.join("owner"),
        format!("{id}\n{}", method.as_str().unwrap()),
        0o600,
    )?;
    write_atomic(&dir.join(RELEASE).join("env"), "never-copy-this", 0o600)?;
    write_atomic(
        &root.join(format!("{key}.build.log")),
        "never-copy-this",
        0o600,
    )?;
    let mut app = App {
        label: id.clone(),
        ..Default::default()
    };
    app.releases.insert(RELEASE.into());
    app.register(&key, &item.config, RELEASE)?;
    let retained = Retained {
        id,
        method: item.config.method,
        template: item.config.template.clone(),
        template_data: None,
        uid: None,
        work: BTreeSet::new(),
        volumes: BTreeMap::new(),
        pending: true,
        removal: None,
    };
    Ok(Removal {
        key,
        dir,
        app,
        objects: Objects::default(),
        unit: None,
        retained,
        purge,
    })
}

#[tokio::test]
async fn stale_generation_and_legacy_prod_or_last_are_refused_before_any_host_call() -> Result<()> {
    for name in ["prod", "only"] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let item = deployment(Method::Docker, name)?;
        let plan = local_plan(root, &item, false)?;
        let mut stale = item.clone();
        stale.config.env.insert("PASSWORD".into(), "new".into());
        let err = runtime::remove_instance(root, &item.config.id(), &stale.fingerprint()?, true)
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&err).unwrap().key,
            "server.deploy.remove_changed"
        );
        assert!(
            runtime::lifecycle(root, &item.config.id(), Change::Remove)
                .await
                .is_err()
        );
        assert_eq!(
            runtime::active(root, &item.config.id())?.fingerprint()?,
            item.fingerprint()?
        );
        assert!(!plan.dir.join("removed").exists());
    }
    Ok(())
}

#[tokio::test]
async fn native_keep_and_purge_preserve_source_sibling_and_reconciliation_record() -> Result<()> {
    for purge in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let item = deployment(Method::Systemd, "prod")?;
        let mut plan = local_plan(root, &item, purge)?;
        let other = deployment(Method::Systemd, "other")?;
        let sibling = local_plan(root, &other, false)?;
        let work = root.join("work");
        let state = root.join("state");
        let source = root.join("source");
        fs::create_dir_all(work.join(RELEASE))?;
        fs::create_dir_all(&state)?;
        fs::write(&source, "user file")?;
        fs::write(work.join(RELEASE).join("userdata"), "work")?;
        fs::write(state.join("db"), "persistent")?;
        symlink(&source, state.join("link"))?;
        plan.retained.uid = Some(fs::metadata(&state)?.uid());
        plan.detach()?;
        assert!(check_reuse(root, &item.config, false).is_err());
        plan.cleanup_files(root, &work, &state).await?;
        assert_eq!(state.exists(), !purge);
        assert_eq!(work.exists(), !purge);
        assert_eq!(fs::read_to_string(source)?, "user file");
        assert!(sibling.dir.join("active.json").exists());
        assert!(!plan.dir.join(RELEASE).exists());
        assert!(!root.join(format!("{}.build.log", plan.key)).exists());
        let index = runtime::deployment_index(root)?;
        assert_eq!(index.get(&item.config.id()), Some(&None));
        assert_eq!(index[&other.config.id()], Some(other.fingerprint()?));
        if purge {
            assert_eq!(fs::read_dir(&plan.dir)?.count(), 1);
            check_reuse(root, &item.config, true)?;
        } else {
            assert_eq!(fs::read_to_string(state.join("db"))?, "persistent");
            assert_eq!(
                fs::read_to_string(work.join(RELEASE).join("userdata"))?,
                "work"
            );
            let kept = fs::read_to_string(plan.dir.join("retained.json"))?;
            assert!(!kept.contains("never-copy-this"));
            assert!(kept.contains(RELEASE));
        }
    }
    Ok(())
}

#[tokio::test]
async fn generated_native_binary_and_empty_state_do_not_block_a_fresh_deployment() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let item = deployment(Method::Systemd, "prod")?;
    let mut plan = local_plan(root, &item, false)?;
    let work = root.join("work");
    let state = root.join("state");
    fs::create_dir_all(work.join(RELEASE))?;
    fs::create_dir(&state)?;
    write_atomic(&work.join(RELEASE).join("app"), "service copy", 0o500)?;
    plan.retained.uid = Some(fs::metadata(&state)?.uid());
    plan.detach()?;
    plan.cleanup_files(root, &work, &state).await?;
    assert!(!work.exists() && !state.exists());
    assert_eq!(fs::read_dir(&plan.dir)?.count(), 1);
    let next = deployment(Method::Compose, "prod")?;
    runtime::check_destination(root, &next.config)?;
    check_retained_volumes(root, &next.config).await?;
    Ok(())
}

fn save_template_images(root: &Path, item: &Deployment) -> Result<BTreeMap<String, String>> {
    let control = runtime::control_dir(root, item);
    let source = crate::templates::source(&item.config.template)?;
    let model: Value = serde_saphyr::from_slice(source)?;
    let images = model["services"]
        .as_object()
        .unwrap()
        .keys()
        .map(|name| {
            (
                name.clone(),
                format!("sha256:{}", crate::util::digest(name)),
            )
        })
        .collect::<BTreeMap<_, _>>();
    fs::write(control.join("template.yaml"), source)?;
    fs::write(
        control.join("compose-images.json"),
        serde_json::to_vec(&images)?,
    )?;
    Ok(images)
}

#[tokio::test]
async fn retained_volumes_keep_the_database_and_upgrade_constraints_after_removal() -> Result<()> {
    for (name, installed, newer, unsafe_tag) in [
        ("mariadb", "11.8.10", "11.8.11", "11.8.9"),
        ("postgres", "17.12-alpine", "17.13-alpine", "17.10-alpine"),
        ("redis", "8.8.6-alpine", "8.8.7-alpine", "8.8.5-alpine"),
        (
            "nextcloud",
            "35.0.4-apache",
            "35.0.5-apache",
            "37.0.0-apache",
        ),
        ("immich", "v4.0.1", "v4.0.2", "v4.0.0"),
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let source = crate::templates::source(name)?;
        let meta = crate::templates::metadata(source)?;
        let mut item = deployment(Method::Compose, "prod")?;
        let cfg = &mut item.config;
        cfg.template = name.into();
        cfg.start.clear();
        cfg.service = "app".into();
        cfg.source = format!("templates/{name}/compose.yaml");
        cfg.port = meta.port;
        cfg.ports = meta.ports;
        if meta.domain {
            cfg.domains.push("app.example.org".into());
        }
        cfg.env = meta.fields;
        for key in meta.secrets {
            cfg.env.insert(key, "a".repeat(32));
        }
        cfg.image_tag = Some(installed.into());
        let id = cfg.id();
        assert!(crate::template_tags::protects_data(name));
        let mut plan = local_plan(root, &item, false)?;
        let images = save_template_images(root, &item)?;
        plan.retained.template_data = Some(TemplateData::capture(root, &item)?);
        plan.retained
            .volumes
            .insert(format!("{}_data", plan.key), "b".repeat(64));
        plan.detach()?;
        plan.cleanup_files(root, &root.join("work"), &root.join("state"))
            .await?;
        let path = plan.dir.join("retained.json");
        let raw = fs::read_to_string(&path)?;
        assert!(!raw.contains(&"a".repeat(32)));
        assert!(!retained_compatible_with_legacy(root, &id)?);
        let saved = check_reuse(root, &item.config, false)?.unwrap();
        saved.check_images(&images)?;
        let mut pins = images
            .iter()
            .map(|(service, id)| crate::template_update::Pin {
                service: service.clone(),
                reference: String::new(),
                manifest: String::new(),
                config: id.clone(),
            })
            .collect::<Vec<_>>();
        saved.check_pins(&pins)?;
        for pin in &mut pins {
            std::mem::swap(&mut pin.config, &mut pin.manifest);
            pin.config = format!("sha256:{}", crate::util::digest("another ID"));
        }
        saved.check_pins(&pins)?;
        let changed = pins.last_mut().unwrap();
        let mut moved = images.clone();
        moved.insert(changed.service.clone(), changed.config.clone());
        changed.manifest.clear();
        assert!(saved.check_pins(&pins).is_err());
        assert!(saved.check_images(&moved).is_err());
        // Starting another version could migrate the data before a failed
        // health check. Upgrade only through a separate reviewed plan.
        item.config.image_tag = Some(newer.into());
        assert!(check_reuse(root, &item.config, false).is_err());
        item.config.image_tag = Some(unsafe_tag.into());
        assert!(check_reuse(root, &item.config, false).is_err());
        let denied = runtime::preview_on(root, &item.config, false)
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&denied).unwrap().key,
            "server.installer.reinstall_tag"
        );
        assert_eq!(fs::read_to_string(&path)?, raw);

        // Older ownership receipts cannot prove a database upgrade path.
        let mut legacy: Value = serde_json::from_str(&raw)?;
        let proof = legacy["template_data"].as_object_mut().unwrap();
        assert!(proof.remove("images").is_some());
        fs::write(&path, serde_json::to_vec(&legacy)?)?;
        item.config.image_tag = Some(installed.into());
        assert!(!retained_compatible_with_legacy(root, &id)?);
        assert!(check_reuse(root, &item.config, false).is_err());
        legacy.as_object_mut().unwrap().remove("template_data");
        fs::write(&path, serde_json::to_vec(&legacy)?)?;
        assert!(retained_compatible_with_legacy(root, &id)?);
        assert!(check_reuse(root, &item.config, false).is_err());
    }
    Ok(())
}

#[test]
fn retained_template_data_checks_unrelated_services_and_mount_paths() -> Result<()> {
    let mut cfg = deployment(Method::Compose, "prod")?.config;
    cfg.template = "n8n".into();
    let source = std::str::from_utf8(crate::templates::source("n8n")?)?;
    for changed in [
        source.replace(
            "POSTGRES_DB: app",
            "POSTGRES_DB: app\n      PGDATA: /var/lib/postgresql/data/other",
        ),
        source.replace("17.12-alpine", "18.0-alpine"),
        source.replace(
            "database:/var/lib/postgresql/data",
            "database:/var/lib/postgresql",
        ),
    ] {
        let (tag, storage) = TemplateData::identity(&cfg, changed.as_bytes())?;
        let prior = TemplateData {
            tag,
            storage,
            images: BTreeMap::from([("app".into(), format!("sha256:{}", "a".repeat(64)))]),
        };
        assert!(prior.check(&cfg).is_err());
    }
    Ok(())
}

#[test]
fn legacy_ownership_without_image_ids_cannot_authorize_selectable_volumes() -> Result<()> {
    for (name, volume) in [
        ("gitea", "data"),
        ("3x-ui", "state"),
        ("open-webui", "data"),
        ("filebrowser", "state"),
        ("vaultwarden", "vault"),
        ("outline", "state"),
    ] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut cfg = deployment(Method::Compose, "prod")?.config;
        cfg.template = name.into();
        let dir = runtime::state_dir(root, &cfg.id());
        fs::create_dir_all(&dir)?;
        let path = dir.join("retained.json");
        let volume = format!("{}_{volume}", cfg.runtime());
        let kept = json!({"id":cfg.id(),"method":"compose","template":name,"uid":null,
            "pending":false,"work":[],"volumes":{(volume):"a".repeat(64)}});
        let raw = serde_json::to_vec(&kept)?;
        fs::write(&path, &raw)?;
        let explicit = if name == "outline" {
            "v1.13.0"
        } else {
            "latest"
        };
        for tag in [None, Some(explicit.into())] {
            cfg.image_tag = tag;
            let denied = check_reuse(root, &cfg, false).err().unwrap();
            assert_eq!(
                crate::problem::presentation(&denied).unwrap().key,
                "server.installer.template_data"
            );
            assert_eq!(fs::read(&path)?, raw);
        }
    }
    Ok(())
}

#[test]
fn legacy_stateless_removal_does_not_require_a_volume_receipt() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut item = deployment(Method::Compose, "prod")?;
    item.config.template = "adminer".into();
    let old = runtime::control_dir(root, &item);
    fs::create_dir_all(&old)?;
    fs::write(old.parent().unwrap().join("removed"), item.config.id())?;
    fs::write(old.join("manifest.json"), serde_json::to_vec(&item)?)?;
    let path = old.join("compose.json");
    // A v0.3.2 release has neither a frozen template nor a template hash.
    let mut model = json!({"services":{"app":{"image":format!("{}-app:{}", item.config.runtime(),&RELEASE[..12])}}});
    fs::write(&path, serde_json::to_vec(&model)?)?;
    assert!(check_reuse(root, &item.config, false)?.is_none());
    assert!(check_reuse(root, &item.config, true).is_err());
    model["services"]["app"]["volumes"] = json!(["state:/var/lib/app"]);
    fs::write(&path, serde_json::to_vec(&model)?)?;
    assert!(check_reuse(root, &item.config, false).is_err());
    for bad in [
        json!({}),
        json!({"services":{}}),
        json!({"services":{"app":null}}),
        json!({"services":{"app":{"image":"adminer:local"}},"volumes":{"state":{}}}),
    ] {
        assert!(!TemplateData::no_volumes(&bad));
    }
    let gitea: Value = serde_saphyr::from_slice(crate::templates::source("gitea")?)?;
    assert!(!TemplateData::no_volumes(&gitea));
    Ok(())
}

#[test]
fn legacy_removed_manifest_is_not_a_fresh_database() -> Result<()> {
    for (name, tag) in [("postgres", "17.10-alpine"), ("gitea", "latest")] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut item = deployment(Method::Compose, "prod")?;
        item.config.template = name.into();
        item.config.template_hash = crate::util::digest(crate::templates::source(name)?);
        let dir = runtime::state_dir(root, &item.config.id());
        let old = runtime::control_dir(root, &item);
        fs::create_dir_all(&old)?;
        fs::write(dir.join("removed"), item.config.id())?;
        fs::write(old.join("manifest.json"), serde_json::to_vec(&item)?)?;
        let denied = check_reuse(root, &item.config, false).err().unwrap();
        assert_eq!(
            crate::problem::presentation(&denied).unwrap().key,
            "server.installer.template_data"
        );
        let images = save_template_images(root, &item)?;
        check_reuse(root, &item.config, false)?
            .unwrap()
            .check_images(&images)?;
        item.config.image_tag = Some(tag.into());
        assert!(check_reuse(root, &item.config, false).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn outline_keeps_only_identity_with_named_state_and_requires_an_explicit_matching_reinstall()
-> Result<()> {
    for keep_state in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut item = deployment(Method::Compose, "prod")?;
        item.config.template = "outline".into();
        let source = crate::templates::source("outline")?;
        item.config.template_hash = crate::util::digest(source);
        item.config.source = "templates/outline/compose.yaml".into();
        item.config.start.clear();
        item.config.service = "app".into();
        item.config.ports = crate::templates::metadata(source)?.ports;
        item.config.env = BTreeMap::from([
            ("PUBLIC_HOST".into(), "example.org".into()),
            ("SB_API_PREFIX".into(), "never-copy-this-prefix".into()),
        ]);
        crate::templates::check_inputs(&item.config, source)?;
        let mut plan = local_plan(root, &item, !keep_state)?;
        let images = save_template_images(root, &item)?;
        crate::templates::outline_identity(root, &mut item)?;
        let fingerprint = item.runtime.outline_fingerprint.clone();
        if keep_state {
            plan.retained.template_data = Some(TemplateData::capture(root, &item)?);
            plan.retained
                .volumes
                .insert(format!("{}_state", plan.key), "a".repeat(64));
        }
        plan.detach()?;
        plan.cleanup_files(root, &root.join("work"), &root.join("state"))
            .await?;
        let key = plan.dir.join("outline-identity.json");
        assert_eq!(key.exists(), keep_state);
        assert!(!plan.dir.join(RELEASE).exists());
        if keep_state {
            check_reuse(root, &item.config, false)?
                .unwrap()
                .check_images(&images)?;
            assert!(check_reuse(root, &item.config, true).is_err());
            let mut other = item.config.clone();
            other.automatic = true;
            assert!(check_reuse(root, &other, false).is_err());
            other.automatic = false;
            other.template = "redis".into();
            assert!(check_reuse(root, &other, false).is_err());
            other.template = "outline".into();
            other.method = Method::Docker;
            assert!(check_reuse(root, &other, false).is_err());
            let raw = fs::read_to_string(plan.dir.join("retained.json"))?;
            assert!(!raw.contains("PRIVATE KEY") && !raw.contains("never-copy-this"));
            item.runtime.release = uuid::Uuid::new_v4().simple().to_string();
            fs::create_dir(runtime::control_dir(root, &item))?;
            crate::templates::outline_identity(root, &mut item)?;
            assert_eq!(item.runtime.outline_fingerprint, fingerprint);
            runtime::save(root, &item)?;
            assert!(!plan.dir.join("removed").exists());
        } else {
            assert_eq!(fs::read_dir(&plan.dir)?.count(), 1);
        }
    }
    Ok(())
}

#[test]
fn rejects_unrelated_paths_and_malformed_retention_before_cleanup() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let item = deployment(Method::Compose, "prod")?;
    let mut plan = local_plan(root, &item, false)?;
    let work = root.join("work");
    let other = root.join("user");
    fs::create_dir_all(&work)?;
    fs::create_dir_all(&other)?;
    fs::write(other.join("data"), "untouched")?;
    let uid = Some(fs::metadata(&other)?.uid());
    symlink(&other, work.join(RELEASE))?;
    assert!(work_data(&work, &plan.app, uid).is_err());
    fs::remove_file(work.join(RELEASE))?;
    fs::create_dir(work.join("foreign"))?;
    assert!(work_data(&work, &plan.app, uid).is_err());
    assert_eq!(fs::read_to_string(other.join("data"))?, "untouched");
    plan.retained
        .volumes
        .insert("another_project_db".into(), "a".repeat(64));
    let path = plan.dir.join("retained.json");
    write_atomic(&path, serde_json::to_vec(&plan.retained)?, 0o600)?;
    assert!(Retained::read(&path, &plan.key).is_err());
    plan.retained.volumes.clear();
    plan.retained.work.insert("../other".into());
    write_atomic(&path, serde_json::to_vec(&plan.retained)?, 0o600)?;
    assert!(Retained::read(&path, &plan.key).is_err());
    assert!(plan.dir.join("active.json").is_file());
    Ok(())
}

#[test]
fn docker_and_compose_require_matching_owner_target_release_and_immutable_image() -> Result<()> {
    let digest = format!("sha256:{}", "a".repeat(64));
    for method in [Method::Docker, Method::Compose] {
        let mut item = deployment(method, "prod")?;
        let key = item.config.runtime();
        let name = if method == Method::Docker {
            key.clone()
        } else {
            format!("{key}-web-1")
        };
        let suffix = &RELEASE[..12];
        let tag = if method == Method::Docker {
            format!("{key}:{suffix}")
        } else {
            format!("{key}-web:{suffix}")
        };
        item.runtime.targets = vec![format!("docker:{name}")];
        let app = App {
            tags: BTreeSet::from([tag.clone()]),
            images: BTreeMap::from([(tag, digest.clone())]),
            ..Default::default()
        };
        let raw = format!("{digest}|web|{suffix}|true");
        assert!(check_container(&item, &app, &name, &key, &key, &raw)?);
        assert!(!check_container(
            &item,
            &app,
            &name,
            &key,
            &key,
            &raw.replace("true", "false")
        )?);
        assert!(check_container(&item, &app, "replaced", &key, &key, &raw).is_err());
        assert!(check_container(&item, &app, &name, "owner", &key, &raw).is_err());
        assert!(
            check_container(
                &item,
                &app,
                &name,
                &key,
                &key,
                &raw.replace(&digest, "another")
            )
            .is_err()
        );
        if method == Method::Compose {
            assert!(check_container(&item, &app, &name, &key, "another", &raw).is_err());
            assert!(
                check_container(
                    &item,
                    &app,
                    &name,
                    &key,
                    &key,
                    &raw.replace(suffix, "000000000000")
                )
                .is_err()
            );
        }
        let volume = format!("{key}_data");
        let mut details = json!({"Name":volume,"Labels":{"com.docker.compose.project":key,"com.docker.compose.volume":"data"}});
        compose_label(&details, &key, &volume, "volume")?;
        details["Labels"]["com.docker.compose.project"] = json!("foreign");
        assert!(compose_label(&details, &key, &volume, "volume").is_err());
    }
    Ok(())
}

#[test]
fn rejects_binds_hidden_from_host_mountinfo_and_replaced_or_external_volumes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let key = workload_id("site:prod");
    let name = format!("{key}_db");
    let volume = dir.path().join(&name).join("_data");
    fs::create_dir_all(&volume)?;
    let fields = json!({"Name":name,"Driver":"local","Scope":"local","CreatedAt":"time1",
        "Mountpoint":volume,"Options":null,
        "Labels":{"com.docker.compose.project":key,"com.docker.compose.volume":"db"}});
    let (one, path) = volume_identity(&fields, &key, &name)?;
    assert_eq!(path, volume);
    let mut replaced = fields.clone();
    replaced["CreatedAt"] = json!("time2");
    assert_ne!(one, volume_identity(&replaced, &key, &name)?.0);
    for (field, invalid) in [
        ("Name", json!("unrelated")),
        ("Driver", json!("custom")),
        ("Scope", json!("global")),
        (
            "Options",
            json!({"type":"none","device":"/unrelated","o":"bind"}),
        ),
        ("Mountpoint", json!("/owner/data")),
    ] {
        let mut bad = fields.clone();
        bad[field] = invalid;
        assert!(volume_identity(&bad, &key, &name).is_err(), "{field}");
    }
    let alias = dir.path().join("elsewhere");
    symlink(&volume, &alias)?;
    let paths = vec![volume.clone()];
    for source in [
        volume.clone(),
        volume.join("subdir"),
        dir.path().to_owned(),
        alias,
    ] {
        assert!(check_sources(&paths, &json!([{"Type":"bind","Source":source}])).is_err());
    }
    check_sources(
        &paths,
        &json!([{"Source":dir.path().join("db-other")},{"Type":"tmpfs"}]),
    )?;
    Ok(())
}

#[test]
fn dns_file_is_owned_only_by_the_release_with_the_exact_gate_mount() -> Result<()> {
    let key = "arivo-0123456789abcdef";
    let service = |id: &str| {
        json!({"image":format!("{key}-{id}:{}",&RELEASE[..12]),
        "labels":{"io.arivo.instance":key,"io.arivo.release":&RELEASE[..12]}})
    };
    let mut model = json!({"services":{"dns":service("dns"),"app":service("app")},
        "configs":{"acl-1234":{"file":"./Corefile"}}});
    model["services"]["app"]["network_mode"] = json!("service:dns");
    model["services"]["dns"]["configs"] =
        json!([{"target":"/etc/coredns/Corefile","source":"acl-1234"}]);
    let mut app = App::default();
    app.compose_assets(key, RELEASE, &model)?;
    assert_eq!(app.network_configs.get(RELEASE), Some(&"Corefile"));
    assert!(!app.network_configs.contains_key(&"a".repeat(32)));
    for (field, invalid) in [
        ("/services/app/network_mode", "host"),
        ("/services/dns/configs/0/target", "/other"),
        ("/services/dns/configs/0/source", "missing"),
        ("/configs/acl-1234/file", "../Corefile"),
    ] {
        let mut bad = model.clone();
        *bad.pointer_mut(field).unwrap() = json!(invalid);
        let mut app = App::default();
        app.compose_assets(key, RELEASE, &bad)?;
        assert!(app.network_configs.is_empty());
    }
    let mut app = App::default();
    let mut head = json!({"services":{"app":service("app")},"configs":{"control":{"file":"./headscale.yaml"}}});
    head["services"]["app"]["configs"] =
        json!([{"target":"/etc/headscale/config.yaml","source":"control"}]);
    app.compose_assets(key, RELEASE, &head)?;
    assert_eq!(app.network_configs.get(RELEASE), Some(&"headscale.yaml"));
    head["configs"]["control"]["file"] = json!("../headscale.yaml");
    let mut other = App::default();
    other.compose_assets(key, RELEASE, &head)?;
    assert!(other.network_configs.is_empty());
    Ok(())
}

#[test]
fn unchanged_project_name_does_not_authorize_another_instance_or_modified_compose_definition()
-> Result<()> {
    let own = deployment(Method::Compose, "prod")?;
    let sibling = deployment(Method::Compose, "stage")?;
    let key = own.config.runtime();
    let mut app = App::default();
    let kept = Retained {
        id: own.config.id(),
        method: Method::Compose,
        template: String::new(),
        template_data: None,
        uid: None,
        work: BTreeSet::new(),
        volumes: BTreeMap::new(),
        pending: false,
        removal: None,
    };
    assert!(kept.compatible(&sibling.config, false).is_err());
    let mut other_project = own.config.clone();
    other_project.project = "site2".into();
    assert!(kept.compatible(&other_project, false).is_err());
    let model = json!({"services":{"web":{"image":format!("{key}-web:{}",&RELEASE[..12]),
        "labels":{"io.arivo.instance":key,"io.arivo.release":&RELEASE[..12]}}},
        "volumes":{"db":{}},"networks":{"internal":{}}});
    for (kind, name) in [("volumes", "db"), ("networks", "internal")] {
        let mut rogue = model.clone();
        rogue[kind][name] = json!({"external":true,"name":"owner"});
        assert!(app.compose_assets(&key, RELEASE, &rogue).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn failed_detach_restores_receipts_and_keeps_the_active_deployment() -> Result<()> {
    for previous in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let item = deployment(Method::Docker, "prod")?;
        let mut plan = local_plan(root, &item, true)?;
        let marker = plan.dir.join("retained.json");
        let removed = plan.dir.join("removed");
        let active = plan.dir.join("active.json");
        let old = plan.dir.join("saved-active");
        plan.retained.pending = false;
        let before = serde_json::to_vec(&plan.retained)?;
        if previous {
            write_atomic(&marker, &before, 0o600)?;
            write_atomic(&removed, &plan.retained.id, 0o600)?;
        }
        plan.retained.pending = true;
        plan.stop().await?;
        // Simulate failure only at the last unlink without touching a service.
        fs::rename(&active, &old)?;
        fs::create_dir(&active)?;
        assert!(plan.detach().is_err());
        fs::remove_dir(&active)?;
        fs::rename(old, &active)?;
        assert!(
            plan.resume(
                &item,
                async |_| panic!("unexpected start"),
                async |_| panic!("unexpected lookup")
            )
            .await?
            .is_none()
        );
        assert_eq!(removed.exists(), previous);
        assert_eq!(marker.exists(), previous);
        if previous {
            assert_eq!(fs::read(&marker)?, before);
            assert_eq!(fs::read_to_string(&removed)?, item.config.id());
        }
        assert_eq!(
            runtime::deployment_index(root)?[&item.config.id()],
            Some(item.fingerprint()?)
        );
        assert!(plan.dir.join(RELEASE).join("env").exists());
    }
    Ok(())
}

#[tokio::test]
async fn unsafe_change_after_detach_reports_pending_without_reviving_the_instance() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let item = deployment(Method::Systemd, "prod")?;
    let mut plan = local_plan(root, &item, true)?;
    let work = root.join("work");
    fs::create_dir(&work)?;
    plan.detach()?;
    let foreign = work.join("unrelated");
    fs::write(&foreign, "other application")?;
    let outcome = plan.cleanup_files(root, &work, &root.join("state")).await;
    assert!(outcome.is_err());
    let reply = cleanup_result(&plan.key, outcome);
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["cleanup_pending"], true);
    assert!(
        reply["warning"]
            .as_str()
            .unwrap()
            .contains("some resources remain")
    );
    assert_eq!(reply["warning_key"], "server.removal.pending");
    assert!(!reply.to_string().contains("never-copy-this"));
    assert_eq!(fs::read_to_string(&foreign)?, "other application");
    assert_eq!(runtime::deployment_index(root)?[&item.config.id()], None);
    assert!(check_reuse(root, &item.config, false).is_err());
    assert!(check_reuse(root, &item.config, true).is_err());
    assert_eq!(cleanup_result(&plan.key, Ok(())), json!({"ok":true}));
    Ok(())
}

#[test]
fn stopped_or_never_started_peer_keeps_its_network_and_blocks_purge() -> Result<()> {
    let name = format!("{}_default", workload_id("site:prod"));
    let id = "e".repeat(64);
    for peer in [
        json!({"networks":{&name:{"NetworkID":""}},"mode":"bridge"}),
        json!({"networks":{"other":{"NetworkID":id}},"mode":"bridge"}),
        json!({"networks":null,"mode":name}),
        json!({"networks":{},"mode":id}),
    ] {
        let mut objects = Objects::default();
        objects.networks.insert(name.clone(), id.clone());
        objects
            .networks
            .insert("other_owned".into(), "f".repeat(64));
        assert!(check_peer(&mut objects, &[], true, &peer).is_err());
        assert_eq!(objects.networks.len(), 2);
        check_peer(&mut objects, &[], false, &peer)?;
        assert_eq!(objects.networks.len(), 1);
        assert!(objects.networks.contains_key("other_owned"));
        check_peer(&mut objects, &[], true, &peer)?;
    }
    Ok(())
}

#[tokio::test]
async fn partial_compose_failure_never_republishes_an_old_address_or_starts_the_worker()
-> Result<()> {
    for reachable in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut item = deployment(Method::Compose, "prod")?;
        item.config.service = "web".into();
        item.runtime.running = true;
        item.runtime.targets = vec!["docker:web".into(), "docker:worker".into()];
        item.runtime.endpoint = Some("172.19.0.2:80".into());
        let mut plan = local_plan(root, &item, false)?;
        plan.objects.running.push("web-id".into());
        let own = crate::routes::Route {
            host: "site.test".into(),
            instance: item.config.id(),
            enabled: true,
            external: false,
            target: item.runtime.endpoint.clone().unwrap(),
            tcp: false,
            paths: BTreeMap::new(),
            redirect_to: None,
            binding_port: None,
            editor: None,
        };
        let custom = crate::routes::Route {
            host: "alias.test".into(),
            instance: "@http:site:prod".into(),
            binding_port: Some(80),
            ..own.clone()
        };
        let other = crate::routes::Route {
            host: "other.test".into(),
            instance: "site:dev".into(),
            target: "172.19.0.3:80".into(),
            ..own.clone()
        };
        let routes = BTreeMap::from([
            (own.host.clone(), own),
            (custom.host.clone(), custom),
            (other.host.clone(), other),
        ]);
        write_atomic(
            &root.join("routes.json"),
            serde_json::to_vec(&routes)?,
            0o600,
        )?;
        let published = std::cell::Cell::new(0);
        crate::routes::suspend_for_removal(root, &item.config.id(), async |_, table| {
            assert!(!table["site.test"].enabled && !table["alias.test"].enabled);
            assert!(table["other.test"].enabled);
            published.set(published.get() + 1);
            Ok(())
        })
        .await?;
        assert_eq!(published.get(), 1);
        let failure =
            crate::routes::remove_instance(root, &item.config.id(), || bail!("failed commit"))
                .await
                .unwrap_err();
        assert_eq!(failure.to_string(), "failed commit");
        let starts = std::cell::RefCell::new(Vec::new());
        let recovery = plan
            .resume(
                &item,
                async |id| {
                    starts.borrow_mut().push(id.to_owned());
                    Ok(())
                },
                async |active| {
                    ensure!(reachable, "web unavailable");
                    active.runtime.endpoint = Some("172.19.0.5:80".into());
                    Ok(())
                },
            )
            .await;
        assert_eq!(starts.into_inner(), ["web-id"]);
        let paused = crate::routes::list(root)?;
        assert!(!paused["site.test"].enabled && !paused["alias.test"].enabled);
        assert!(paused["other.test"].enabled);
        if reachable {
            let checked = recovery?.unwrap();
            assert_eq!(checked.runtime.endpoint.as_deref(), Some("172.19.0.5:80"));
        } else {
            assert!(recovery.is_err());
        }
    }
    Ok(())
}

#[test]
fn keep_checks_shared_generated_checkouts_but_leaves_retained_files_and_named_volumes_alone()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut item = deployment(Method::Compose, "prod")?;
    item.config.repo = "https://example.test/owner/project.git".into();
    let mut plan = local_plan(root, &item, false)?;
    let work = root.join("work");
    let checkout = work.join(RELEASE).join("repo");
    let other = "fedcba9876543210fedcba9876543210";
    let kept = work.join(other);
    let volume = root.join("named").join("_data");
    fs::create_dir_all(&checkout)?;
    fs::create_dir_all(&kept)?;
    fs::create_dir_all(&volume)?;
    fs::write(checkout.join("peer"), "foreign data")?;
    fs::write(kept.join("db"), "persistent")?;
    plan.app.kept_work.insert(other.into());
    plan.retained.work = work_data(&work, &plan.app, Some(fs::metadata(&work)?.uid()))?;
    plan.objects.mountpoints.push(volume.clone());
    let paths = plan.removal_paths(root, &work, &root.join("state"))?;
    let peer = |source: &Path| json!({"mounts":[{"Source":source}]});
    assert!(check_peer(&mut plan.objects, &paths, false, &peer(&checkout)).is_err());
    check_peer(&mut plan.objects, &paths, false, &peer(&kept))?;
    check_peer(&mut plan.objects, &paths, false, &peer(&volume))?;
    plan.purge = true;
    let paths = plan.removal_paths(root, &work, &root.join("state"))?;
    for path in [&checkout, &kept, &volume] {
        assert!(check_peer(&mut plan.objects, &paths, true, &peer(path)).is_err());
    }
    assert_eq!(fs::read_to_string(checkout.join("peer"))?, "foreign data");
    Ok(())
}

#[test]
fn local_volume_device_unmasks_bind_backing_a_foreign_mount_without_reading_other_options()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let native = root.join("native");
    let alias = root.join("alias");
    fs::create_dir_all(native.join("db"))?;
    symlink(&native, &alias)?;
    let paths = vec![native.clone()];
    let unrelated = root.join("docker/volumes/foreign/_data");
    let peer =
        json!({"mounts":[{"Type":"volume","Driver":"local","Name":"foreign","Source":unrelated}]});
    check_peer(&mut Objects::default(), &paths, true, &peer)?;
    let safe = serde_json::to_string(&unrelated)?;
    check_volume_devices(&paths, &format!("\n{safe}\n\n"))?;
    for device in [
        native.clone(),
        native.join("db"),
        alias.join("db"),
        root.to_owned(),
    ] {
        let listing = format!("{safe}\n\n{}\n", serde_json::to_string(&device)?);
        assert!(check_volume_devices(&paths, &listing).is_err());
    }
    assert!(check_volume_devices(&paths, "bad data").is_err());
    Ok(())
}
