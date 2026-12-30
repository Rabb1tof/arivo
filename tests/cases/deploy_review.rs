use super::*;

#[test]
fn compose_log_review_has_an_explicit_id_and_no_variable_values() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg: Config = serde_json::from_value(json!({
        "method":"compose","project":"site","instance":"prod","service":"web","source":"compose.yaml",
        "env":{"PRIVATE_VAR":"redacted-value"}
    }))?;
    let logging = b"services:\n  web:\n    image: site:stable\n    logging:\n      driver: local\n      options:\n        max-size: \"5m\"\n        max-file: \"2\"\n";
    for (yaml, expected) in [
        (logging.as_slice(), true),
        (
            b"services:\n  web:\n    image: site:stable\n".as_slice(),
            false,
        ),
    ] {
        let mut reply = json!({});
        attach(&mut reply, dir.path(), &cfg, Some(yaml), None)?;
        assert_eq!(
            reply["deployment_fields"]
                .as_array()
                .unwrap()
                .contains(&json!("compose_logs")),
            expected
        );
        assert_eq!(
            reply["deployment_review"]["Логи Compose · web"].is_string(),
            expected
        );
        assert!(!reply.to_string().contains("PRIVATE_VAR"));
        assert!(!reply.to_string().contains("redacted-value"));
        assert!(!reply.to_string().contains(&digest("redacted-value")));
    }
    Ok(())
}

fn installed(root: &Path, config: Value) -> Result<Deployment> {
    let item = Deployment {
        config: serde_json::from_value(config)?,
        runtime: Runtime {
            release: "f".repeat(32),
            running: true,
            ..Default::default()
        },
    };
    fs::create_dir_all(control_dir(root, &item))?;
    save(root, &item)?;
    Ok(item)
}

#[tokio::test]
async fn owner_preview_compares_commands_volumes_and_addresses_without_secrets() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let yaml = r#"
services:
  web:
    image: site:stable
    entrypoint: ["/bin/sh", "-ec"]
    command: "npm start --token private-old"
    ports:
      - "127.0.0.1:9123:80"
      - "${PORT:-private-old-port}:81"
      - {target: 82, name: "private-old-name", published: 9101}
    environment:
      TOKEN: private-in-env
    volumes: [store:/data]
volumes:
  store: {}
"#;
    let item = installed(
        root,
        json!({"method":"compose","project":"site","instance":"prod",
        "source":"compose.yaml","compose_yaml":yaml,"service":"web","port":8080,
        "domains":["old.example.test"],"env":{"PASSWORD":"private-old-password"}}),
    )?;
    let mut next = item.config;
    next.compose_yaml = yaml
        .replace("store", "fresh")
        .replace("npm start", "npm run serve")
        .replace("private-old", "private-new");
    next.domains = vec!["new.example.test".into()];
    next.env
        .insert("PASSWORD".into(), "private-new-password".into());
    let result = preview_on(root, &next, false).await?;
    let review = &result["deployment_review"];
    assert_eq!(
        result["changes"][0]["removed_ports"],
        json!(["127.0.0.1:9123:80", 81, 82])
    );
    assert_eq!(review["Тома · web"], "store:/data → fresh:/data");
    assert_eq!(
        review["Адреса"],
        "https://old.example.test → https://new.example.test"
    );
    assert!(
        review["Запуск · web"]
            .as_str()
            .unwrap()
            .contains("npm run serve")
    );
    assert!(review["Переменные"].is_string());
    let impact = &result["launch_plan"];
    assert_eq!(impact["storage"], "changed");
    assert_eq!(impact["blocked"], true);
    let list = impact["items"].as_array().unwrap();
    assert!(
        list.iter()
            .any(|r| r["field_id"] == "volumes" && r["effect"] == "storage")
    );
    assert!(list.iter().any(|r| r["field_id"] == "variable"
        && r["effect"] == "variable"
        && r["change"] == "changed"));
    assert!(
        list.iter()
            .any(|r| r["field_id"] == "addresses" && r["effect"] == "address")
    );
    assert!(list.iter().any(|r| r["field"] == "Тома · web"
        && r["before"] == "store:/data"
        && r["after"] == "fresh:/data"));
    assert!(
        list.iter()
            .any(|r| r["field"] == "Переменная · PASSWORD" && r["change"] == "changed")
    );
    assert!(
        !list
            .iter()
            .any(|r| r["field"] == "Переменная · web · TOKEN")
    );
    assert!(!result.to_string().contains("private-"));
    Ok(())
}

#[test]
fn same_service_names_do_not_authorize_another_volume_even_before_the_version_check() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let old = installed(
        root,
        json!({"method":"compose","project":"source","instance":"prod",
        "source":"compose.yaml","service":"web"}),
    )?;
    let prior =
        b"services:\n  web:\n    image: api:1\n    volumes: [data:/data]\nvolumes:\n  data: {}\n";
    let next = String::from_utf8_lossy(prior).replace("data:", "fresh:");
    assert!(changed_settings(root, &old, Some(prior), None)?.is_some());
    fs::write(control_dir(root, &old).join("compose-source.yaml"), prior)?;
    assert!(changed_settings(root, &old, Some(prior), None)?.is_none());
    let blocked = changed_settings(root, &old, Some(next.as_bytes()), None)?.unwrap();
    assert_eq!(blocked["kind"], "settings");
    assert_eq!(blocked["available"], false);
    assert_eq!(
        blocked["deployment_review"]["Тома · web"],
        "data:/data → fresh:/data"
    );
    assert!(blocked.get("check").is_none());
    assert_eq!(
        active(root, "source:prod")?.fingerprint()?,
        old.fingerprint()?
    );
    Ok(())
}

#[test]
fn native_deploy_and_webhook_require_the_reviewed_build_start_and_exposure() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let old = installed(
        root,
        json!({"method":"systemd","project":"api","instance":"prod",
        "repo":"https://code.example.org/group/api.git", "branch":"main", "port":8080,
        "build":"npm ci && npm run build", "start":"npm start --password private-before"}),
    )?;
    let mut next = old.config.clone();
    next.version = "new".into();
    require_unchanged(&old, &next, false)?;
    next.build = "cargo build --release".into();
    assert!(require_unchanged(&old, &next, false).is_err());
    next.start = "npm start --password private-after".into();
    next.domains.push("api.example.test".into());
    let report = describe(root, &next, None, None)?;
    assert!(report.build.is_none());
    let review = report.summary;
    assert_eq!(
        review["Сборка"],
        "npm ci && npm run build → cargo build --release"
    );
    assert!(review["Запуск"].as_str().unwrap().contains("изменились"));
    assert!(
        review["Адреса"]
            .as_str()
            .unwrap()
            .contains("api.example.test")
    );
    assert!(!review.to_string().contains("private-"));
    let mut child = old.config.clone();
    child.instance = "feature".into();
    child.branch = "feature".into();
    child.port = 19000;
    child.automatic = true;
    require_unchanged(&old, &child, true)?;
    child.start = "echo private-body".into();
    assert!(require_unchanged(&old, &child, true).is_err());
    child = old.config.clone();
    child.domains.push("public.example.test".into());
    assert!(require_unchanged(&old, &child, false).is_err());
    Ok(())
}

#[test]
fn git_compose_and_dockerfile_changes_require_review_before_building() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let repo = root.join("repo");
    fs::create_dir_all(repo.join("nested"))?;
    let compose = "services:\n  web:\n    build: ./nested\n    command: npm start\n";
    let path = repo.join("nested/Dockerfile");
    fs::write(repo.join("compose.yaml"), compose)?;
    fs::write(&path, "FROM scratch\nCMD [\"npm\", \"start\"]\n")?;
    let mut old = installed(
        root,
        json!({"method":"compose","project":"api","instance":"prod",
        "repo":"https://code.example.org/api/project.git","branch":"dev","source":"compose.yaml",
        "service":"web"}),
    )?;
    fs::write(control_dir(root, &old).join("compose-source.yaml"), compose)?;
    let checked = git_files(&old.config, &repo)?;
    assert!(verify_files(root, Some(&old), &checked).is_err());
    old.runtime.build_inputs = checked.builds.clone();
    save(root, &old)?;
    assert_eq!(
        verify_files(root, Some(&old), &checked)?,
        Some(digest(compose))
    );
    assert!(changed_settings(root, &old, Some(compose.as_bytes()), Some(&repo))?.is_none());
    fs::write(
        &path,
        "FROM scratch\nRUN npm ci --secret private-secret\nENTRYPOINT [\"node\", \"server.js\"]",
    )?;
    let altered = git_files(&old.config, &repo)?;
    assert!(verify_files(root, Some(&old), &altered).is_err());
    let review = changed_settings(root, &old, Some(compose.as_bytes()), Some(&repo))?.unwrap();
    assert!(
        review["deployment_review"]["Сборка · web"]
            .as_str()
            .unwrap()
            .contains("RUN npm ci")
    );
    assert!(!review.to_string().contains("private-secret"));
    fs::write(&path, "FROM scratch\nCMD [\"npm\", \"start\"]\n")?;
    fs::write(
        repo.join("compose.yaml"),
        compose.replace("npm start", "npm run worker"),
    )?;
    assert!(verify_files(root, Some(&old), &git_files(&old.config, &repo)?).is_err());
    let mut single = old.config.clone();
    single.method = Method::Docker;
    single.source = String::new();
    assert_eq!(
        git_files(&single, &repo.join("nested"))?.builds["Dockerfile"],
        checked.builds["web"]
    );
    assert!(old.exposed()["runtime"].get("build_inputs").is_none());
    Ok(())
}

#[test]
fn parameter_changes_preserve_installed_docker_and_compose_image_receipts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut old = installed(
        root,
        json!({"method":"docker","project":"site","instance":"prod","source":"site:latest"}),
    )?;
    let id = format!("sha256:{}", "b".repeat(64));
    let manifest = format!("sha256:{}", "c".repeat(64));
    let dir = control_dir(root, &old);
    fs::write(dir.join("image"), &id)?;
    old.runtime
        .registry_manifests
        .insert("prod".into(), manifest);
    let mut next = old.config.clone();
    next.env.insert("MARK".into(), "change".into());
    let pins = crate::versions::preserve_images(root, &old, &next)?.unwrap();
    assert_eq!(pins.images["prod"], id);
    next.source = "site:new".into();
    assert!(crate::versions::preserve_images(root, &old, &next)?.is_none());
    fs::write(dir.join("image"), "site:moved")?;
    assert!(crate::versions::preserve_images(root, &old, &old.config).is_err());
    let yaml = "services:\n  web:\n    image: site:latest\n";
    let stack = installed(
        root,
        json!({"method":"compose","project":"site","instance":"web",
        "source":"compose.yaml","service":"web","compose_yaml":yaml}),
    )?;
    let dir = control_dir(root, &stack);
    fs::write(
        dir.join("compose-images.json"),
        serde_json::to_vec(&json!({"web":id}))?,
    )?;
    let mut next = stack.config.clone();
    next.env.insert("MARK".into(), "edit".into());
    let plan = crate::compose::plan(yaml.as_bytes(), &next, "test")?;
    let target = Deployment {
        config: next.clone(),
        runtime: Default::default(),
    };
    let pins = crate::versions::retained_compose(root, &stack, &target, yaml.as_bytes(), &plan)?;
    assert_eq!(pins["web"], id);
    next.compose_yaml = yaml.replace("latest", "new");
    let changed = crate::compose::plan(next.compose_yaml.as_bytes(), &next, "test")?;
    assert!(
        crate::versions::retained_compose(
            root,
            &stack,
            &target,
            next.compose_yaml.as_bytes(),
            &changed
        )?
        .is_empty()
    );
    Ok(())
}

#[test]
fn a_push_requires_the_exact_live_branch_not_a_tag_or_an_obsolete_commit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = installed(
        dir.path(),
        json!({"method":"docker","project":"api","instance":"prod",
        "repo":"https://code.example.org/group/api.git","branch":"dev","source":"Dockerfile"}),
    )?;
    let sha = "a".repeat(40);
    let review = crate::versions::git_check(&old, &sha);
    let live = vec![("refs/heads/dev".into(), sha.clone())];
    check_push_head(&live, &old.config, &old, Some(&review), None)?;
    check_push_head(&live, &old.config, &old, None, Some(&sha))?;
    for (name, value) in [("refs/tags/dev", sha), ("refs/heads/dev", "b".repeat(40))] {
        assert!(
            check_push_head(
                &[(name.into(), value)],
                &old.config,
                &old,
                Some(&review),
                None
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn local_compose_approval_binds_every_recipe_and_ignore_file_without_showing_hidden_arguments()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let base = root.join("src");
    fs::create_dir_all(base.join("web"))?;
    fs::create_dir_all(base.join("worker"))?;
    let document = b"services:\n  web:\n    build: ./web\n  worker:\n    build: ./worker\n";
    fs::write(base.join("compose.yaml"), document)?;
    for folder in ["web", "worker"] {
        fs::write(
            base.join(folder).join("Dockerfile"),
            "FROM scratch\nRUN npm ci --private fixture-private-value\n",
        )?;
    }
    fs::write(base.join("web/.dockerignore"), "private-directory")?;
    let cfg: Config = serde_json::from_value(
        json!({"project":"files","instance":"prod","method":"compose","service":"web","source":"compose.yaml"}),
    )?;
    let mut reply = json!({});
    attach(&mut reply, root, &cfg, Some(document), Some(&base))?;
    let expected = reply["build_review"].as_str().unwrap();
    assert!(expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(
        !reply.to_string().contains("fixture-private-value")
            && !reply.to_string().contains("private-directory")
    );
    let files = git_files(&cfg, &base)?;
    let hash = digest(document);
    assert_eq!(files.builds.len(), 2);
    verify_builds(&files, Some(&hash), Some(expected), true)?;
    assert!(verify_builds(&files, None, Some(expected), true).is_err());
    assert!(verify_builds(&files, Some(&hash), None, true).is_err());
    assert!(verify_builds(&files, Some("stale"), Some(expected), true).is_err());
    fs::write(
        base.join("worker/Dockerfile"),
        "FROM scratch\nRUN npm ci --private different-credential\n",
    )?;
    let changed = git_files(&cfg, &base)?;
    assert!(verify_builds(&changed, Some(&hash), Some(expected), true).is_err());
    let mut next = json!({});
    attach(&mut next, root, &cfg, Some(document), Some(&base))?;
    assert_eq!(reply["deployment_review"], next["deployment_review"]);
    assert_ne!(reply["build_review"], next["build_review"]);
    assert!(!next.to_string().contains("different-credential"));
    fs::write(base.join("web/.dockerignore"), "different-directory")?;
    assert!(
        verify_builds(
            &git_files(&cfg, &base)?,
            Some(&hash),
            next["build_review"].as_str(),
            true
        )
        .is_err()
    );
    let stale = git_files(&cfg, &base)?;
    fs::write(base.join("worker/Dockerfile.dockerignore"), "special")?;
    assert!(
        verify_builds(
            &git_files(&cfg, &base)?,
            Some(&hash),
            build_hash(&stale.builds)?.as_deref(),
            true
        )
        .is_err()
    );
    Ok(())
}
