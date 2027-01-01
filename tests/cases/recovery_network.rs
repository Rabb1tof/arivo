use super::*;
use crate::{deploy::Runtime, templates};

const SECRET: &str = "original-token-visible-nowhere";
const NAME: &str = "do-not-forward.example.test";

fn fixture(root: &Path, dir: &Path, id: &str) -> Result<(Deployment, Snapshot)> {
    fs::create_dir(dir)?;
    let source = templates::source(id)?;
    let meta = templates::metadata(source)?;
    let mut cfg: crate::deploy::Config = serde_json::from_value(json!({
        "method":"compose","service":"app","project":"fixture","instance":"prod","template":id,
        "template_hash":digest(source),"source":format!("templates/{id}/compose.yaml"),"port":meta.port,
        "ports":meta.ports,"version":meta.version
    }))?;
    let mut images = BTreeMap::from([("app".to_owned(), format!("sha256:{}", "1".repeat(64)))]);
    let volumes = match id {
        "adguard-home" => {
            images.insert("dns".to_owned(), format!("sha256:{}", "2".repeat(64)));
            cfg.bind = 18433;
            cfg.dns = Some(serde_json::from_value(
                json!({"interface":"wg0","address":"10.70.0.1","clients":["10.70.0.2"],"confirm":true}),
            )?);
            cfg.env.insert("ADMIN_PASSWORD".into(), SECRET.into());
            fs::create_dir_all(dir.join("volumes/settings"))?;
            fs::create_dir_all(dir.join("volumes/work"))?;
            crate::network_templates::seed(&dir.join("volumes/settings"), SECRET)?;
            vec!["settings".into(), "work".into()]
        }
        "headscale" => {
            cfg.domains.push(NAME.into());
            let data = dir.join("volumes/data");
            fs::create_dir_all(&data)?;
            fs::write(data.join("noise_private.key"), SECRET)?;
            rusqlite::Connection::open(data.join("db.sqlite"))?
                .execute_batch("CREATE TABLE sample(id INTEGER)")?;
            vec!["data".into()]
        }
        _ => {
            cfg.env.insert("PUBLIC_HOST".into(), NAME.into());
            cfg.env.insert("SB_API_PREFIX".into(), SECRET.into());
            fs::create_dir_all(dir.join("volumes/state"))?;
            fs::write(
                dir.join("volumes/state/shadowbox_server_config.json"),
                "{\"portForNewAccessKeys\":18388}",
            )?;
            vec!["state".into()]
        }
    };
    cfg.validate()?;
    let mut item = Deployment {
        config: cfg,
        runtime: Runtime {
            release: "1".repeat(32),
            running: true,
            ..Runtime::default()
        },
    };
    let frozen = runtime::control_dir(root, &item);
    fs::create_dir_all(&frozen)?;
    if id == "outline" {
        templates::outline_identity(root, &mut item)?;
        for name in ["outline.crt", "outline.key"] {
            fs::copy(frozen.join(name), dir.join(name))?;
        }
    }
    fs::write(frozen.join("template.yaml"), source)?;
    fs::write(
        frozen.join("compose-images.json"),
        serde_json::to_vec(&images)?,
    )?;
    fs::write(dir.join("deployment.json"), serde_json::to_vec(&item)?)?;
    fs::write(dir.join("source.yaml"), source)?;
    fs::write(dir.join("images.json"), serde_json::to_vec(&images)?)?;
    let snapshot = Snapshot {
        id: item.config.id(),
        release: item.runtime.release.clone(),
        fingerprint: item.fingerprint()?,
        volumes,
        created: crate::now(),
        ..Default::default()
    };
    Ok((item, snapshot))
}

#[tokio::test]
async fn archived_template_rejects_keep_before_invalidating_an_existing_receipt() -> Result<()> {
    use crate::backups::{execute, store};
    if !store::restic().is_file() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dir = root.join("snapshot");
    let (app, mut row) = fixture(root, &dir, "headscale")?;
    row.lineage = app.runtime.lineage().into();
    let settings = json!({"settings":{"kind":"local","namespace":"sandbox","keep":2,
        "password":uuid::Uuid::new_v4().simple().to_string()},"stored":true,"initialize":true});
    store::configure(root, &settings).await?;
    let repo = store::Repository::open(root)?;
    let mut saved = repo.archive(&dir, row).await?;
    saved.verification = Some(Verification {
        archive: now(),
        services: now(),
        ..Default::default()
    });
    repo.verified(&mut saved, false).await?;
    fs::rename(
        runtime::control_dir(root, &app),
        root.join("removed-release"),
    )?;
    let mut query = json!({"id":saved.id,"snapshot":saved.snapshot,"destination":"0".repeat(64),"keep":true,"confirm":true});
    assert!(execute(root, "backup-restore-mode", &query).await.is_err());
    assert!(execute(root, "backup-verify", &query).await.is_err());
    query["destination"] = json!(repo.settings.destination);
    for replaced in [false, true] {
        if replaced {
            let mut other = app.clone();
            other.config.template.clear();
            other.runtime.release = "2".repeat(32);
            fs::create_dir_all(runtime::control_dir(root, &other))?;
            runtime::save(root, &other)?;
        }
        assert_eq!(execute(root, "backup-restore-mode", &query).await?, false);
        for action in ["backup-verify", "backup-verify-kept"] {
            let error = execute(root, action, &query).await.unwrap_err();
            assert!(
                error.to_string().contains("Turn off the option to keep"),
                "{error:#}"
            );
            assert!(repo.select(&saved.id, &saved.snapshot)?.verified());
        }
    }
    assert_eq!(repo.sync().await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn special_checks_pin_all_images_and_do_not_relax_ordinary_recovery_or_migration()
-> Result<()> {
    assert!(Check::for_template("untrusted")?.is_none());
    for id in ["headscale", "adguard-home", "outline"] {
        if id == "outline" && !cfg!(target_arch = "x86_64") {
            continue;
        }
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = root.join("snapshot");
        let (item, row) = fixture(root, &dir, id)?;
        let raw = serde_json::to_vec(&item)?;
        async fn no_source() -> Result<Vec<u8>> {
            panic!("unchanged recipes use the deployment receipt")
        }
        assert!(!super::super::keep_allowed(&raw, &row, no_source()).await?);
        let mut changed = item.clone();
        changed.runtime.release = "a".repeat(32);
        assert!(
            super::super::keep_allowed(&serde_json::to_vec(&changed)?, &row, no_source())
                .await
                .is_err()
        );
        let check = Check::for_template(id)?.unwrap();
        assert!(super::super::model(&dir, &row).is_err());
        assert!(
            super::super::verify_saved(root, &dir, &row, true, &mut Default::default())
                .await
                .is_err()
        );
        let (_, original, images) = super::super::payload(&dir, &row)?;
        let expected = check.identities(root, &dir, &item, &original, &images)?;
        assert_eq!(expected.len(), images.len());
        assert!(
            expected
                .iter()
                .all(|(reference, expected)| reference == expected)
        );

        let mut model = check.isolated(&dir, &item)?;
        let only = BTreeMap::from([("app".to_owned(), images["app"].clone())]);
        super::super::quarantine(&mut model, &row.volumes.iter().cloned().collect(), &only)?;
        check.mounts(root, &mut model)?;
        assert_eq!(model["networks"]["default"]["internal"], true);
        assert!(model["services"].as_object().unwrap().len() == 1);
        let service = &model["services"]["app"];
        for key in [
            "network_mode",
            "ports",
            "cap_add",
            "privileged",
            "networks",
            "devices",
            "labels",
        ] {
            assert!(service.get(key).is_none());
        }
        assert_eq!(service["logging"]["driver"], "none");
        assert_eq!(service["restart"], "no");
        for private in [
            SECRET,
            NAME,
            "10.70.0.1",
            "controlplane.tailscale.com",
            "/bin/sh",
        ] {
            assert!(!model.to_string().contains(private));
        }
        if id == "outline" {
            assert_ne!(
                fs::read(root.join("trial.key"))?,
                fs::read(dir.join("outline.key"))?
            );
            fs::write(dir.join("outline.key"), fs::read(root.join("trial.key"))?)?;
            assert!(check.isolated(&dir, &item).is_err());
        } else if id == "adguard-home" {
            fs::write(dir.join("volumes/settings/AdGuardHome.yaml"), "users: []")?;
            assert!(check.isolated(&dir, &item).is_err());
        } else {
            fs::write(dir.join("volumes/data/db.sqlite"), b"untrusted bytes!")?;
            assert!(check.isolated(&dir, &item).is_err());
        }

        let mut changed = images.clone();
        let service = if id == "adguard-home" { "dns" } else { "app" };
        changed.insert(service.to_owned(), format!("sha256:{}", "3".repeat(64)));
        fs::write(dir.join("images.json"), serde_json::to_vec(&changed)?)?;
        let error = super::super::verify_saved(root, &dir, &row, false, &mut Default::default())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("The snapshot has been kept"));
        let missing = root.join("no-release-receipt");
        let by_digest = check.identities(&missing, &dir, &item, &original, &images);
        if id == "outline" {
            assert!(by_digest.is_err())
        } else {
            assert!(by_digest?.iter().all(|(name, _)| name.contains("@sha256:")));
        }
        fs::write(
            dir.join("source.yaml"),
            "services: {app: {image: fake:1, command: arbitrary}}",
        )?;
        assert!(super::super::payload(&dir, &row).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn restored_api_checks_are_local_and_accept_only_the_expected_response() -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for id in ["headscale", "adguard-home", "outline"] {
        let check = Check::for_template(id)?.unwrap();
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let tls = if let Check::Outline { cert, key, .. } = &check {
            let config = axum_server::tls_rustls::RustlsConfig::from_pem(
                cert.as_bytes().to_vec(),
                key.as_bytes().to_vec(),
            )
            .await?;
            Some(tokio_rustls::TlsAcceptor::from(config.get_inner()))
        } else {
            None
        };
        let mock = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let status = if id == "adguard-home" {
                "401 Unauthorized"
            } else {
                "200 OK"
            };
            let reply =
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let mut request = [0; 1024];
            if let Some(tls) = tls {
                let mut stream = tls.accept(client).await.unwrap();
                let n = stream.read(&mut request).await.unwrap();
                assert!(String::from_utf8_lossy(&request[..n]).contains("/access-keys "));
                stream.write_all(reply.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            } else {
                let n = client.read(&mut request).await.unwrap();
                assert!(
                    String::from_utf8_lossy(&request[..n]).starts_with(if id == "headscale" {
                        "GET /health "
                    } else {
                        "GET /control/status "
                    })
                );
                client.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        tokio::time::timeout(
            Duration::from_secs(8),
            check.probe(Ipv4Addr::LOCALHOST, port),
        )
        .await??;
        mock.await?;
    }
    Ok(())
}
