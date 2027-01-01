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

#[tokio::test]
async fn localized_launch_keeps_the_review_and_private_comparison_separate() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let old = installed(
        root,
        json!({
            "method":"systemd","project":"api","instance":"prod","port":8080,
            "repo":"https://code.example.test/team/api.git","branch":"main",
            "start":"npm start --password private-before",
            "build":"npm ci && npm run build","env":{"TOKEN":"private-one"},
            "domains":["one.example.test","alt.example.test"],"redirect_aliases":true
        }),
    )?;
    let mut next = old.config.clone();
    next.env.insert("TOKEN".into(), "private-two".into());
    next.start = "npm start --password private-after".into();
    next.build.clear();
    next.domains[0] = "two.example.test".into();
    let inputs = json!(["edit", next, null, null, null]);
    let proof = launch_state::seal("original", &inputs)?;
    let guard = json!({"launch_guard":{"state":"original","proof":proof}});
    let mut original = Value::Null;
    for (tag, start, hidden, removed, variables, redirected) in [
        (
            "ru",
            "Запуск",
            "часть аргументов скрыта",
            "убрано",
            "Переменные",
            "перенаправление на",
        ),
        (
            "en",
            "Launch",
            "some arguments hidden",
            "removed",
            "Variables",
            "redirect to",
        ),
        (
            "de",
            "Start",
            "einige Argumente ausgeblendet",
            "entfernt",
            "Variablen",
            "Weiterleitung an",
        ),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let mut answer = guard.clone();
                attach(&mut answer, root, &next, None, None)?;
                let raw = answer.clone();
                if original.is_null() {
                    original = raw.clone();
                }
                assert_eq!(raw, original);
                assert_eq!(
                    raw["deployment_review"]["Запуск"],
                    "npm start … (часть аргументов скрыта) · параметры изменились"
                );
                assert_eq!(
                    raw["deployment_review"]["Сборка"],
                    "npm ci && npm run build → убрано"
                );
                assert_eq!(
                    raw["deployment_review"]["Переменные"],
                    "Значения изменятся, содержимое скрыто"
                );
                assert!(!raw.to_string().contains("private-"));
                assert!(!raw.to_string().contains(&digest("private-two")));
                present("preview", &mut answer);
                for name in [
                    "deployment_review",
                    "deployment_fields",
                    "launch_plan",
                    "launch_guard",
                    "build_review",
                ] {
                    assert_eq!(answer[name], raw[name]);
                }
                assert!(answer.get("deployment_labels").is_none());
                let display = &answer["deployment_display"];
                assert_eq!(display["Запуск"]["name"], start);
                for field in ["value", "before", "after"] {
                    let command = display["Запуск"][field].as_str().unwrap();
                    assert!(command.contains(hidden) && command.contains("npm start …"));
                }
                assert!(
                    display["Сборка"]["value"]
                        .as_str()
                        .unwrap()
                        .ends_with(removed)
                );
                assert_eq!(display["Переменные"]["name"], variables);
                assert!(
                    display["Адреса"]["value"]
                        .as_str()
                        .unwrap()
                        .contains(redirected)
                );
                let variable = &display["Переменная · TOKEN"];
                assert!(variable["name"].as_str().unwrap().ends_with(" · TOKEN"));
                assert!(variable.get("before").is_none() && variable.get("after").is_none());
                assert!(!answer.to_string().contains("private-"));
                assert_eq!(
                    launch_state::confirm(&answer, &inputs)?.as_deref(),
                    Some("original")
                );
                let mut changed = inputs.clone();
                changed[1]["env"]["TOKEN"] = json!("different-value");
                assert!(launch_state::confirm(&answer, &changed).is_err());
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn forged_and_incomplete_launch_captions_cannot_supply_new_evidence() -> Result<()> {
    let mut reply = json!({
        "deployment_review":{"Запуск · api":"npm start … (часть аргументов скрыта)","Образ":"demo:1"},
        "deployment_display":{"injected":"private-display"},
        "deployment_labels":{
           "Запуск · api":{
                "name":[{"key":"server.launch.start","args":{}},{"key":"server.value.literal","args":{"value":" · api"}}],
                "value":[{"key":"server.launch.partial","args":{"command":"private-command"}}]
           },
           "Образ":{"name":[{"key":"server.launch.volumes","args":{}}]},
           "not visible":{"name":[{"key":"server.value.literal","args":{"value":"private-name"}}]}
        }
    });
    let summary = reply["deployment_review"].clone();
    let mut labels = crate::review_text::ReviewText::default();
    let mut approved = json!({});
    for (name, value) in summary.as_object().unwrap() {
        labels.deployment(
            Msg("server.launch.settings").into(),
            name,
            value.as_str().unwrap(),
            &reply["deployment_labels"][name],
        );
        approved[format!("Настройки · {name}")] = value.clone();
    }
    assert!(!serde_json::to_string(&labels)?.contains("private-"));
    let visible = labels.show(&approved);
    assert_eq!(
        visible["Настройки · Запуск · api"]["name"],
        "Settings · Launch · api"
    );
    assert!(visible["Настройки · Запуск · api"].get("value").is_none());
    present("preview", &mut reply);
    assert_eq!(reply["deployment_review"], summary);
    assert_eq!(
        reply["deployment_display"]["Запуск · api"]["name"],
        "Launch · api"
    );
    assert!(
        reply["deployment_display"]["Образ"]["name"]
            .as_str()
            .unwrap()
            .contains("Образ")
    );
    assert!(reply["deployment_display"].get("not visible").is_none());
    assert!(!reply.to_string().contains("private-"));
    let mut legacy = json!({"deployment_review":{"Неизвестный раздел":"unrecognized agent text"}});
    present("project-version", &mut legacy);
    assert_eq!(
        legacy["deployment_display"]["Неизвестный раздел"]["labels"]["name"]["key"],
        "server.detail.original"
    );
    assert_eq!(
        legacy["deployment_review"]["Неизвестный раздел"],
        "unrecognized agent text"
    );
    Ok(())
}

#[test]
fn captions_cover_every_launch_field_and_fixed_wire_commands() {
    for (field, old) in [
        (Field::Addresses, "Адреса"),
        (Field::Variable, "Переменная"),
        (Field::Port, "Порт приложения"),
        (Field::Directory, "Папка"),
        (Field::Rotation, "Ротация логов Docker"),
        (Field::Restart, "Перезапуск"),
        (Field::Build, "Сборка"),
        (Field::Start, "Запуск"),
        (Field::Image, "Образ"),
        (Field::Services, "Сервисы"),
        (Field::Primary, "Основной сервис"),
        (Field::ComposeLogs, "Логи Compose"),
        (Field::Context, "Контекст"),
        (Field::Entrypoint, "Точка входа"),
        (Field::Healthcheck, "Проверка"),
        (Field::Volumes, "Тома"),
    ] {
        let line = field.label("web");
        assert_eq!(line.source, format!("{old} · web"));
        let mut metadata = json!({});
        line.save(&mut metadata, "name");
        assert!(Line::checked(&line.source, &metadata["name"]).is_some());
        assert!(Line::checked("changed", &metadata["name"]).is_none());
    }
    let file=build_description(b"FROM scratch\nRUN npm ci --secret private-marker\nENTRYPOINT [\"private-entry\"]\nCMD [\"npm\", \"start\"]\n");
    assert_eq!(
        file.source,
        "Dockerfile · RUN npm ci … (часть аргументов скрыта) · ENTRYPOINT собственная команда, содержимое скрыто · CMD npm start"
    );
    let mut metadata = json!({});
    file.save(&mut metadata, "value");
    assert!(!metadata.to_string().contains("private-"));
    assert!(Line::checked(&file.source, &metadata["value"]).is_some());
    metadata["value"].as_array_mut().unwrap().pop();
    assert!(Line::checked(&file.source, &metadata["value"]).is_none());
    assert_eq!(command(&Value::Null).source, "без команды");
    assert_eq!(mount(&json!("/tmp/private")).source, "путь скрыт");
}

#[tokio::test]
async fn compose_review_preserves_order_redaction_and_storage_veto() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let yaml = "services:\n  web:\n    image: site:stable\n    command: npm start --token private-old\n    volumes: [store:/data]\n    logging:\n      driver: local\n      options:\n        max-size: \"5m\"\n        max-file: \"2\"\nvolumes:\n  store: {}\n";
    let old = installed(
        root,
        json!({"method":"compose","project":"site","instance":"prod","source":"compose.yaml","compose_yaml":yaml,"service":"web","port":8080}),
    )?;
    let mut next = old.config.clone();
    next.compose_yaml = yaml
        .replace("store", "fresh")
        .replace("private-old", "private-new")
        .replace("5m", "8m");
    let raw = preview_on(root, &next, false).await?;
    assert_eq!(
        raw["deployment_review"]["Логи Compose · web"],
        "local · 5m × 2 · сжатие по умолчанию → local · 8m × 2 · сжатие по умолчанию"
    );
    for (tag, label, compression) in [
        ("en", "Compose logs", "default compression"),
        ("ru", "Логи Compose", "сжатие по умолчанию"),
        ("de", "Compose-Protokolle", "Standardkomprimierung"),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let mut view = raw.clone();
                present("preview", &mut view);
                assert!(
                    view["launch_plan"]["blocked"] == true
                        && view["launch_plan"]["storage"] == "changed"
                );
                assert_eq!(view["launch_plan"], raw["launch_plan"]);
                assert_eq!(view["hash"], digest(next.compose_yaml.as_bytes()));
                let field = &view["deployment_display"]["Логи Compose · web"];
                assert_eq!(field["name"], format!("{label} · web"));
                assert_eq!(field["after"], format!("local · 8m × 2 · {compression}"));
                assert_eq!(field["before"], format!("local · 5m × 2 · {compression}"));
                assert_eq!(
                    view["deployment_review"]["Тома · web"],
                    "store:/data → fresh:/data"
                );
                assert!(!view.to_string().contains("private-"));
            })
            .await;
    }
    Ok(())
}

#[tokio::test]
async fn localized_prerequisites_and_compose_hints_do_not_change_detection_or_bindings()
-> Result<()> {
    let invalid = crate::compose::inspect(b"services:\n  web:\n    environment: [VALUE]\n")?;
    let env = crate::compose::inspect(
        b"services:\n  web:\n    image: site:test\n    env_file: private.env\n",
    )?;
    let git = Msg("server.prerequisite.git");
    let tools = json!({"tools":[{"kind":"git","ready":false,"required":true,"providers":["git"],
        "reason":git.english(),"labels":{"reason":git.presentation()}},{"kind":"compose","ready":true,"reason":""}]});
    assert_eq!(invalid.rank(), 0);
    assert_eq!(env.rank(), 0);
    let hints = json!({"compose":{"compose.yaml":invalid.view(),"another.yaml":env.view()}});
    let cfg: Config = serde_json::from_value(
        json!({"method":"compose","project":"site","instance":"prod","service":"web","source":"compose.yaml"}),
    )?;
    let input=b"services:\n  web:\n    image: site:stable\n    ports: [\"${PRIVATE_PORT:?private-no-show}\", \"9000:80\"]\n";
    let preview = crate::compose::preview(input, &cfg)?;
    assert_eq!(preview["changes"][0]["hidden_ports"], json!([0]));
    assert!(!preview.to_string().contains("private-no-show"));
    let bad_logging =
        b"services:\n  web:\n    image: site:stable\n    logging:\n      driver: private-log\n";
    let err = crate::compose::preview(bad_logging, &cfg).unwrap_err();
    let notice = crate::problem::presentation(&err).unwrap();
    assert_eq!(notice.key, "server.compose.logging");
    assert_eq!(notice.args, json!({"name":"web"}));
    for (tag, git_word, override_word, hidden) in [
        ("en", "This server", "override", "settings hidden"),
        ("ru", "На сервере", "Дополнение", "параметры скрыты"),
        ("de", "Zum Lesen", "Ergänzung", "Einstellungen ausgeblendet"),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let mut list = tools.clone();
                present("package-requirements", &mut list);
                assert!(
                    list["tools"][0]["reason"]
                        .as_str()
                        .unwrap()
                        .contains(git_word)
                );
                assert_eq!(
                    list["tools"][0]["providers"],
                    tools["tools"][0]["providers"]
                );
                assert_eq!(list["tools"][1], tools["tools"][1]);
                let mut ready=json!({"tools":[{"ready":true,"reason":"","labels":{"reason":git.presentation()}}]});
                present("package-requirements",&mut ready);
                assert!(ready["tools"][0]["labels"].get("reason").is_none());
                let mut found = hints.clone();
                present("detect", &mut found);
                assert!(
                    found["compose"]["compose.yaml"]["issue"]
                        .as_str()
                        .unwrap()
                        .contains(override_word)
                );
                assert!(
                    found["compose"]["another.yaml"]["issue"]
                        .as_str()
                        .unwrap()
                        .contains("env_file")
                );
                assert!(!found.to_string().contains("private.env"));
                let mut answer = preview.clone();
                // Untrusted positions may not hide an actual binding or create a row.
                answer["changes"][0]["hidden_ports"]=json!([0,1,1,1234567]);
                present("preview", &mut answer);
                assert_eq!(answer["changes"][0]["hidden_ports"],json!([0]));
                assert_eq!(answer["hash"], digest(input));
                assert_eq!(
                    answer["changes"][0]["removed_ports"],
                    json!([hidden, "9000:80"])
                );
                assert!(!notice.to_string().contains("private-log"));
            })
            .await;
    }
    Ok(())
}

#[test]
fn lengthy_literal_lists_keep_all_reviewed_names_across_message_boundaries() -> Result<()> {
    let domains = (0..128)
        .map(|i| format!("site-{i:03}.{}.example.test", "x".repeat(38)))
        .collect::<Vec<_>>();
    let config: Config = serde_json::from_value(
        json!({"project":"wide","instance":"prod","method":"systemd","source":"app","domains":domains,
        "port":8080,"redirect_aliases":true,"publish":18080}),
    )?;
    let addresses = addresses(&config);
    assert!(addresses.source.len() > 8192);
    let mut labels = json!({});
    addresses.save(&mut labels, "value");
    let checked = Line::checked(&addresses.source, &labels["value"]).expect("all 128 domains");
    let mut row = json!({});
    checked.display(&mut row, "value");
    let rendered = row["value"].as_str().unwrap();
    assert!(
        rendered.contains("redirect to site-000")
            && rendered.contains("HTTP on server IP:18080 → 8080")
    );
    assert_eq!(rendered.matches("https://").count(), 128);
    for domain in &config.domains {
        assert!(rendered.contains(domain));
    }
    Ok(())
}
