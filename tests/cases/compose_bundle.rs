use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn authorised_files_are_ordered_and_never_follow_links_or_hard_links() -> Result<()> {
    let base = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let folder = base.path();
    fs::create_dir(folder.join("data"))?;
    fs::write(folder.join("service.yaml"), "services: {}")?;
    fs::write(folder.join("private.env"), "KEY=private")?;
    fs::write(outside.path().join("outside.env"), "NEVER=read")?;
    symlink(outside.path(), folder.join("other"))?;
    symlink(outside.path().join("outside.env"), folder.join("moved.env"))?;
    fs::hard_link(outside.path().join("outside.env"), folder.join("copy.env"))?;
    let mut d = Directory::new(folder, "")?;
    assert!(Directory::new(folder, "other").is_err());
    assert!(Directory::new(folder, "/").is_err());
    fs::create_dir(folder.join(".git"))?;
    assert!(Directory::new(folder, ".git").is_err());
    assert!(Directory::new(folder, outside.path().to_str().unwrap()).is_err());
    assert!(d.read("other/outside.env").is_err());
    assert!(d.read("moved.env").is_err());
    assert!(d.read("copy.env").is_err());
    assert!(d.read("data").is_err());
    assert!(d.relative("../outside.env").is_err());
    assert!(d.relative("/etc/hosts").is_err());
    assert!(d.relative(".git/config").is_err());
    assert!(d.relative("https://outside.invalid/app.yml").is_err());
    fs::set_permissions(
        folder.join("private.env"),
        fs::Permissions::from_mode(0o000),
    )?;
    assert!(d.read("private.env").is_err());
    assert!(d.bind("other").is_err());
    assert!(d.bind("./data").is_ok());
    let original = d.read("service.yaml")?;
    fs::write(folder.join("changed"), original)?;
    fs::rename(folder.join("changed"), folder.join("service.yaml"))?;
    assert!(d.read("service.yaml").is_err());
    assert_eq!(
        d.ordered(&[], "base.yaml,override.yml")?,
        ["base.yaml", "override.yml"]
    );
    assert_eq!(
        d.ordered(&[], "prod.env,defaults.env")?,
        ["prod.env", "defaults.env"]
    );
    assert!(d.ordered(&[], "base.yml,base.yml").is_err());
    Ok(())
}

#[test]
fn missing_input_stays_unknown_and_explicit_empty_is_a_value() -> Result<()> {
    let mut keys = BTreeSet::new();
    let service = json!({"command":"echo $TOKEN","environment":{"NEEDED":null}});
    assert!(require_inputs(&service, &keys).is_err());
    assert!(references("text $TOKEN", &keys).is_err());
    assert!(references("text $$TOKEN", &keys).is_ok());
    assert!(references("text \u{24}{TOKEN}", &keys).is_err());
    assert!(references("text \u{24}{TOKEN:-safe}", &keys).is_ok());
    dotenv(b"TOKEN=\nNEEDED=\n", &mut keys, true)?;
    require_inputs(&service, &keys)?;
    assert!(dotenv(b"NAME=$MISSING\n", &mut keys, true).is_err());
    assert!(dotenv(b"NAME\n", &mut keys, true).is_err());
    assert!(dotenv(b"HOME=/etc\n", &mut keys, true).is_err());
    assert_eq!(
        dotenv(
            b"COMPOSE_FILE=a.yaml:b.yaml\nCOMPOSE_ENV_FILES=x,y\n",
            &mut keys,
            true
        )?,
        Vec::<u8>::new()
    );
    assert!(env_paths(&json!({"env_file":{"path":"vars.env","format":"unknown"}})).is_err());
    assert_eq!(
        env_paths(&json!({"env_file":["first.env",{"path":"last.env","required":true}]}))?,
        ["first.env", "last.env"]
    );
    Ok(())
}

#[test]
fn labels_select_exact_paths_but_never_decide_between_unrelated_sources() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    for file in [
        "compose.yaml",
        "compose.override.yml",
        "docker-compose.yml",
        ".env",
    ] {
        fs::write(path.join(file), "")?;
    }
    let mut dir = Directory::new(path, "")?;
    let mut stage = "";
    let manual = Source {
        directory: path.display().to_string(),
        ..Default::default()
    };
    let labels = Labels {
        directory: path.display().to_string(),
        files: "-".into(),
        ..Default::default()
    };
    assert!(dir.select(&Source::default(), &labels, &mut stage).is_err());
    assert!(dir.select(&manual, &labels, &mut stage).is_err());
    assert_eq!(stage, "ambiguous");
    let explicit = Source {
        files: vec!["docker-compose.yml".into()],
        ..manual.clone()
    };
    let source = dir.select(&explicit, &labels, &mut stage)?;
    assert_eq!(source.files, ["docker-compose.yml"]);
    assert_eq!(source.environment, [".env"]);
    fs::remove_file(path.join("docker-compose.yml"))?;
    let source = dir.select(&manual, &labels, &mut stage)?;
    assert_eq!(source.files, ["compose.yaml", "compose.override.yml"]);
    let order = Labels {
        directory: labels.directory,
        files: "compose.override.yml,compose.yaml".into(),
        environment: "second.env,first.env".into(),
    };
    let source = dir.select(&Source::default(), &order, &mut stage)?;
    assert_eq!(source.files, ["compose.override.yml", "compose.yaml"]);
    assert_eq!(source.environment, ["second.env", "first.env"]);
    Ok(())
}

#[test]
fn dormant_service_retains_its_declaration_without_exposing_other_inputs() -> Result<()> {
    let mut model = json!({"services":{
        "active":{"image":"app:v1","env_file":"mine.env"},
        "inactive":{"image":"app:v2","profiles":["another"],"env_file":"elsewhere.env"}
    }});
    restrict_files(
        &mut model,
        &BTreeMap::from([("active".into(), BTreeSet::from([1]))]),
    )?;
    assert_eq!(model["services"]["active"]["env_file"], "mine.env");
    assert!(model["services"]["inactive"].get("env_file").is_none());
    assert_eq!(
        model["services"]["inactive"]["profiles"],
        json!(["another"])
    );
    Ok(())
}

#[test]
fn unsupported_compose_is_stopped_before_any_file_reference_can_be_followed() {
    let doc = json!({"services":{"web":{"image":"app:tag"}}});
    assert!(model_input(doc.to_string().as_bytes()).is_ok());
    for (field, raw) in [
        ("include", json!("https://example.invalid/no.yaml")),
        ("version", json!("9.8")),
        ("configs", json!({})),
        ("secrets", json!({})),
    ] {
        let mut v = doc.clone();
        v[field] = raw;
        assert!(model_input(v.to_string().as_bytes()).is_err());
    }
    for field in [
        "build",
        "label_file",
        "volumes_from",
        "extends",
        "provider",
        "configs",
        "secrets",
        "post_start",
        "develop",
    ] {
        let mut v = doc.clone();
        v["services"]["web"][field] = json!("elsewhere");
        assert!(model_input(v.to_string().as_bytes()).is_err());
    }
}

#[tokio::test]
async fn local_commit_verifies_tracked_yaml_and_ref_without_a_checkout_or_hooks() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let git = |args: &[&str]| -> Result<String> {
        let out = std::process::Command::new("git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(root)
            .args([
                "-c",
                "user.name=Arivo test",
                "-c",
                "user.email=qa@example.invalid",
            ])
            .args(args)
            .output()?;
        ensure!(out.status.success(), "git fixture");
        Ok(String::from_utf8(out.stdout)?.trim().to_string())
    };
    git(&["init", "--template=", "--initial-branch=main"])?;
    fs::create_dir(root.join("backend"))?;
    let file = "backend/compose.yaml";
    let content = b"services: {api: {image: test:local}}";
    fs::write(root.join(file), content)?;
    git(&["add", file])?;
    git(&["commit", "-m", "fixture"])?;
    let head = git(&["rev-parse", "HEAD"])?;
    let check = async |revision: &str, name: &str, bytes: &[u8]| -> Result<()> {
        git::check(&mut Directory::new(root, "")?, revision, name, bytes).await
    };
    check(&head, file, content).await?;
    assert!(check(&head, file, b"changed").await.is_err());
    assert!(check(&head, "other.yml", content).await.is_err());
    git(&["commit", "--allow-empty", "-m", "new tip"])?;
    assert!(check(&head, file, content).await.is_err());
    let current = git(&["rev-parse", "HEAD"])?;
    check(&current, file, content).await?;
    git(&["gc", "--prune=now"])?;
    check(&current, file, content).await?;
    assert!(check(&current, file, b"changed").await.is_err());
    // Untrusted configuration must not be interpreted by the local reader.
    fs::write(root.join(".git/config"), "[unclosed")?;
    check(&current, file, content).await?;
    Ok(())
}

#[test]
fn interpolated_resource_names_remain_private_across_all_overrides() {
    let mut fields = Dynamic::default();
    fields.record(
        &json!({"services":{"api":{"image":"app:v1","environment":{"APP_KEY":"$SECRET"}}}}),
    );
    assert!(!fields.image && !fields.volumes);
    fields.record(
        &json!({"volumes":{"data":{"name":"$DATA"}},"services":{"api":{
        "image":"app:$TAG","container_name":"$NAME"}}}),
    );
    fields.record(&json!({"networks":{"internal":{"name":"$NETWORK"}}}));
    assert!(fields.image && fields.name && fields.volumes && fields.networks);
}
