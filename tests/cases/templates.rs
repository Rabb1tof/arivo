use super::*;
use crate::{
    compose,
    deploy::{Deployment, Runtime},
};

fn example(id: &str) -> Result<Config> {
    let entry = get(id)?;
    let mut cfg: Config = serde_json::from_value(json!({
        "method":"compose","project":"demo","instance":"prod","service":"app",
        "source":format!("templates/{id}/compose.yaml"),"template":id,
        "port":entry.port,"ports":entry.ports,
        "domains": if entry.domain { vec!["app.example.org"] } else { vec![] }
    }))?;
    if id == "plainstats" {
        cfg.repo = PLAINSTATS_REPO.into();
        cfg.branch = format!("v{}", entry.version);
    }
    if id == "adguard-home" {
        cfg.bind = 13000;
        cfg.dns = Some(serde_json::from_value(
            json!({"interface":"lan0","address":"192.168.10.1","clients":["192.168.10.2/32"],"confirm":true}),
        )?);
    }
    if id == "adminer" {
        cfg.bind = 18081;
    }
    for key in entry.secrets {
        cfg.env.insert(
            key.clone(),
            "c".repeat(if key == "TG_SECRET" { 32 } else { 64 }),
        );
    }
    for (key, value) in entry.fields {
        cfg.env.insert(
            key,
            if value.is_empty() {
                "edge.example.org".into()
            } else {
                value
            },
        );
    }
    Ok(cfg)
}

#[test]
fn catalog_includes_original_and_all_new_installable_recipes() -> Result<()> {
    let listing = list()?;
    let records = listing.as_array().unwrap();
    assert!(records.len() >= 24);
    assert_eq!(
        std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("templates"))?
            .flatten()
            .filter(|e| e.path().join("compose.yaml").is_file())
            .count(),
        records.len()
    );
    let mut ids = std::collections::BTreeSet::new();
    for record in records {
        let id = record["id"].as_str().unwrap();
        assert!(ids.insert(id));
        let cfg = example(id)?;
        cfg.validate()?;
        let source = source(id)?;
        let preview = compose::preview(source, &cfg)?;
        assert_eq!(preview["service"], "app", "{id}");
        assert_eq!(preview["missing"], json!([]), "{id}");
        let plan = compose::plan(source, &cfg, "test")?;
        assert!(plan.missing.is_empty(), "{id}");
        assert_eq!(plan.builds.is_empty(), id != "plainstats");
        for (name, service) in plan.model["services"].as_object().unwrap() {
            if id == "adguard-home" && name == "dns" {
                assert_eq!(
                    service["ports"],
                    json!([
                        "127.0.0.1:13000:3000",
                        "192.168.10.1:53:1053/tcp",
                        "192.168.10.1:53:1053/udp"
                    ])
                );
            } else if name != "app" || id == "adguard-home" {
                assert!(service.get("ports").is_none());
            }
            assert!(service.get("privileged").is_none());
            if id == "adguard-home" && name == "app" {
                assert_eq!(service["network_mode"], "service:dns");
            } else {
                assert!(service.get("network_mode").is_none());
            }
            assert!(!service["image"].as_str().unwrap().ends_with(":latest"));
            match (id, name.as_str()) {
                ("wg-easy" | "amneziawg", "app") => {
                    assert_eq!(service["cap_add"], json!(["NET_ADMIN"]))
                }
                ("adguard-home", "dns") => {
                    assert_eq!(service["cap_drop"], json!(["ALL"]));
                    assert_eq!(service["cap_add"], json!(["NET_BIND_SERVICE"]));
                    assert_eq!(service["read_only"], true);
                }
                _ => assert!(service.get("cap_add").is_none()),
            }
        }
        let public = Deployment {
            config: cfg,
            runtime: Runtime::default(),
        }
        .exposed();
        for response in [&preview, &public, record] {
            assert!(!response.to_string().contains(&"c".repeat(32)));
        }
    }
    Ok(())
}

#[test]
fn apps_wait_for_postgres_tcp_not_the_temporary_first_boot_socket() -> Result<()> {
    for (id, db) in [("immich", "database"), ("n8n", "db"), ("umami", "db")] {
        let services = &compose::plan(source(id)?, &example(id)?, "preview")?.model["services"];
        assert_eq!(
            services["app"]["depends_on"][db]["condition"],
            "service_healthy"
        );
        let probe = services[db]["healthcheck"]["test"].as_array().unwrap();
        assert_eq!(&probe[1..4], ["pg_isready", "-h", "127.0.0.1"]);
        // The Immich PostgreSQL 19 image stores its cluster under 19/docker.
        // PostgreSQL 17 declares a separate VOLUME at the data subdirectory.
        let mount = if id == "immich" {
            "database:/var/lib/postgresql"
        } else {
            "database:/var/lib/postgresql/data"
        };
        assert_eq!(services[db]["volumes"], json!([mount]));
    }
    Ok(())
}

#[test]
fn template_identity_cannot_grant_privileges_to_foreign_compose() -> Result<()> {
    let mut cfg = example("wg-easy")?;
    let untrusted = b"services:\n  app:\n    image: other:test";
    assert!(compose::plan(untrusted, &cfg, "preview").is_err());
    cfg.repo = "https://example.org/a".into();
    cfg.branch = "main".into();
    assert!(cfg.validate().is_err());
    cfg = example("wg-easy")?;
    cfg.env.insert("LD_PRELOAD".into(), "/untrusted".into());
    assert!(compose::plan(source("wg-easy")?, &cfg, "preview").is_err());
    cfg.template.clear();
    let plain = compose::plan(source("wg-easy")?, &cfg, "preview")?;
    assert!(plain.model["services"]["app"].get("cap_add").is_none());
    assert!(plain.model["services"]["app"].get("devices").is_none());
    assert!(get("../untrusted").is_err());
    Ok(())
}

#[test]
fn mismatched_tunnel_ports_and_unsafe_domains_are_rejected() -> Result<()> {
    let mut cfg = example("outline")?;
    cfg.ports[0].host += 1;
    assert!(cfg.validate().is_err());
    let mut cfg = example("vaultwarden")?;
    cfg.domains.clear();
    assert!(cfg.validate().is_err());
    let mut cfg = example("postgres")?;
    cfg.ports[0].public = true;
    assert!(cfg.validate().is_err());
    let mut cfg = example("telemt")?;
    cfg.env.insert("TG_SECRET".into(), "not hex".into());
    assert!(compose::preview(source("telemt")?, &cfg).is_err());
    Ok(())
}

#[test]
fn outline_api_identity_is_persistent_and_private() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut item = Deployment {
        config: example("outline")?,
        runtime: Runtime::default(),
    };
    let mut fingerprints = std::collections::BTreeSet::new();
    for version in ["first", "second"] {
        item.runtime.release = version.into();
        let control = control_dir(dir.path(), &item);
        std::fs::create_dir_all(&control)?;
        outline_identity(dir.path(), &mut item)?;
        let cert = std::fs::read(control.join("outline.crt"))?;
        let (_, pem) = x509_parser::pem::parse_x509_pem(&cert).unwrap();
        assert_eq!(
            item.runtime.outline_fingerprint,
            digest(&pem.contents).to_uppercase()
        );
        fingerprints.insert(item.runtime.outline_fingerprint.clone());
        assert!(!item.exposed().to_string().contains("PRIVATE KEY"));
    }
    assert_eq!(fingerprints.len(), 1);
    Ok(())
}

#[test]
fn telegram_provisioning_encodes_only_explicit_owner_input() -> Result<()> {
    let mut data = json!({"host":"edge.example.org","port":18443,"secret":"d".repeat(32)});
    let answer = telegram_link(&data)?;
    assert_eq!(
        answer["link"],
        format!(
            "tg://proxy?server=edge.example.org&port=18443&secret=dd{}",
            "d".repeat(32)
        )
    );
    assert!(
        STANDARD
            .decode(answer["qr"].as_str().unwrap())?
            .starts_with(b"<?xml")
    );
    for host in ["bad&port=1", "example.org/path", "https://example.org"] {
        data["host"] = json!(host);
        assert!(telegram_link(&data).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn placement_preview_pins_plainstats_without_losing_the_recipe_hash() -> Result<()> {
    let cfg = example("plainstats")?;
    let preview = crate::runtime::preview(&cfg, true).await?;
    assert_eq!(preview["revision"], PLAINSTATS_COMMIT);
    assert_eq!(preview["hash"], digest(source("plainstats")?));
    assert_eq!(preview["service"], "app");
    assert!(
        crate::runtime::preview(&cfg, false)
            .await?
            .get("revision")
            .is_none()
    );
    assert!(
        crate::runtime::preview(&example("n8n")?, true)
            .await?
            .get("revision")
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn preview_uses_embedded_bytes_and_keeps_database_secrets_out_of_the_response() -> Result<()>
{
    let cfg = example("n8n")?;
    let preview = crate::runtime::preview(&cfg, false).await?;
    assert_eq!(preview["hash"], digest(source("n8n")?));
    assert_eq!(preview["services"], json!(["app", "db", "runner"]));
    assert_eq!(preview["missing"], json!([]));
    assert!(cfg.env_text().contains("ARIVO_DOMAIN=\"app.example.org\""));
    let plan = compose::plan(source("n8n")?, &cfg, "preview")?;
    assert!(
        plan.model["services"]["runner"]["environment"]
            .get("DB_PASSWORD")
            .is_none()
    );
    assert!(
        plan.model["services"]["db"]["environment"]
            .get("N8N_ENCRYPTION_KEY")
            .is_none()
    );
    assert!(!preview.to_string().contains(&cfg.env["DB_PASSWORD"]));
    Ok(())
}

#[test]
#[ignore = "requires Docker Compose CLI, never starts containers"]
fn docker_compose_validates_each_rendered_template() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = std::env::var_os("ARIVO_TEMPLATE_TEST_OUTPUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| tmp.path().into());
    std::fs::create_dir_all(&root)?;
    write_atomic(
        &root.join("catalog.json"),
        serde_json::to_vec(&list()?)?,
        0o600,
    )?;
    for &(id, bytes, _) in RECIPES {
        let mut item = Deployment {
            config: example(id)?,
            runtime: Runtime {
                release: id.into(),
                ..Default::default()
            },
        };
        let dir = control_dir(&root, &item);
        std::fs::create_dir_all(&dir)?;
        let plan = compose::plan(bytes, &item.config, "sample")?;
        if id == "outline" {
            outline_identity(&root, &mut item)?;
        }
        if id == "adguard-home" {
            crate::network_templates::seed(&dir, &item.config.env["ADMIN_PASSWORD"])?;
        }
        crate::network_templates::write_config(&dir, &item.config)?;
        write_atomic(&dir.join("env"), item.config.env_text(), 0o600)?;
        write_atomic(
            &dir.join("compose.json"),
            serde_json::to_vec(&plan.model)?,
            0o600,
        )?;
        let result = std::process::Command::new("docker")
            .current_dir(&dir)
            .args([
                "compose",
                "--project-name",
                "arivo-test",
                "-f",
                "compose.json",
                "--env-file",
                "env",
                "config",
                "-q",
            ])
            .output()?;
        assert!(
            result.status.success(),
            "{id}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    Ok(())
}

#[test]
fn translations_only_change_reviewed_display_fields() -> Result<()> {
    let source = list()?;
    let records = source.as_array().unwrap();
    let mut keys = BTreeMap::new();
    for tag in ["en", "de", "ru"] {
        let locale = crate::language::resolve("panel", tag);
        let mut catalog = source.clone();
        present(&mut catalog, locale);
        let localized = catalog.as_array_mut().unwrap();
        assert_eq!(localized.len(), records.len());
        for (original, row) in records.iter().zip(localized) {
            let id = original["id"].as_str().unwrap();
            let labels = row
                .as_object_mut()
                .unwrap()
                .remove("metadata_keys")
                .unwrap();
            assert_eq!(keys.entry(id).or_insert_with(|| labels.clone()), &labels);
            for name in ["category", "about", "notice"] {
                if original[name] == "" {
                    assert!(labels.get(name).is_none());
                    continue;
                }
                let key = labels[name].as_str().unwrap();
                assert!(key.starts_with("recipe."));
                let caption = row[name].as_str().unwrap();
                assert!(!caption.is_empty() && !caption.contains("Support code"));
                assert_eq!(caption, locale.format(key, &json!({})));
                // Reviewed notices can clarify access and exposure without
                // changing the original bytes in a signed catalog.
                let clarified =
                    name == "notice" && matches!(id, "adminer" | "gost" | "vaultwarden");
                assert_eq!(
                    row[name] == original[name],
                    tag == "ru" && !clarified,
                    "{id}.{name} in {tag}"
                );
                row[name] = original[name].clone();
            }
            assert_eq!(row, original, "{id} runtime or identity changed");
        }
    }
    Ok(())
}

#[test]
fn old_signed_and_newer_catalogs_keep_unrecognized_notices_and_proofs() -> Result<()> {
    let german = crate::language::resolve("panel", "de");
    let mut row = list()?
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "gitea")
        .unwrap()
        .clone();
    let proof = json!({"payload":"opaque catalog entry","signature":"fixture"});
    row["recipe"] = proof.clone();
    row["name"] = json!("My Git · 東京");
    row["notice"] = json!("New instruction · <b>server</b>");
    row["metadata_keys"] = json!({"notice":"recipe.app_gitea.notice","name":"wrong"});
    let hash = row["hash"].clone();
    present(&mut row, german);
    assert_eq!(row["recipe"], proof);
    assert_eq!(row["hash"], hash);
    assert_eq!(row["name"], "My Git · 東京");
    assert_eq!(row["notice"], "New instruction · <b>server</b>");
    assert_eq!(
        row["metadata_keys"],
        json!({"category":"recipe.group_development","about":"recipe.app_gitea.about"})
    );
    assert_eq!(row["category"], "Entwicklung");
    let mut unexpected = json!([{"id":"custom","name":"Gitea","about":"original"},false,null,{}]);
    let original = unexpected.clone();
    unexpected[0]["metadata_keys"] = json!({"about":"untrusted"});
    present(&mut unexpected, german);
    assert_eq!(unexpected, original);
    Ok(())
}
