use super::*;

fn app(method: &str, port: u16) -> Result<Config> {
    Ok(serde_json::from_value(json!({
        "method":method, "project":"site", "instance":"dev", "port":port,
        "source":if method=="docker" {"site:test"} else {"start"}, "service":"web"
    }))?)
}

#[test]
fn rollback_keeps_the_current_domain_policy_and_refuses_incompatible_releases() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut old = app("docker", 8080)?;
    old.domains = vec!["removed.example.test".into()];
    old.publish = 19280;
    let mut current = app("docker", 9090)?;
    current.domains = vec!["main.example.test".into(), "alias.example.test".into()];
    current.redirect_aliases = true;
    rollback_access(dir.path(), &mut old, &current)?;
    assert_eq!(old.domains, current.domains);
    assert!(old.redirect_aliases);
    assert_eq!(old.publish, 0);
    assert_eq!(old.port, 8080);
    assert!(rollback_access(dir.path(), &mut app("docker", 0)?, &current).is_err());
    current.domains.clear();
    current.redirect_aliases = false;
    rollback_access(dir.path(), &mut old, &current)?;
    assert!(old.domains.is_empty() && !old.redirect_aliases);
    Ok(())
}

#[test]
fn direct_container_local_port_survives_public_port_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("gateway"), "none")?;
    for method in ["docker", "compose"] {
        for (port, bind, local) in [
            (0, 0, 0),
            (80, 0, 18080),
            (8080, 0, 8080),
            (8080, 20100, 20100),
            (65535, 0, 65535),
        ] {
            let mut cfg = app(method, port)?;
            cfg.bind = bind;
            configure_access(dir.path(), &mut cfg)?;
            assert_eq!(cfg.host_port(), local);
            if port == 0 {
                assert!(cfg.mappings().is_empty());
                continue;
            }
            let private = format!("127.0.0.1:{local}:{port}");
            assert_eq!(cfg.mappings(), std::slice::from_ref(&private));
            cfg.publish = local;
            assert!(configure_access(dir.path(), &mut cfg).is_err());
            cfg.direct_public = true;
            configure_access(dir.path(), &mut cfg)?;
            assert_eq!(cfg.mappings(), [format!("0.0.0.0:{local}:{port}")]);
            cfg.publish = 28881;
            configure_access(dir.path(), &mut cfg)?;
            assert_eq!(
                cfg.mappings(),
                [format!("0.0.0.0:28881:{port}"), private.clone()]
            );
            cfg.publish = 0;
            cfg.direct_public = false;
            configure_access(dir.path(), &mut cfg)?;
            assert_eq!(cfg.mappings(), [private]);
        }
    }
    Ok(())
}

#[test]
fn direct_mode_is_authoritative_and_never_uses_proxy_for_a_private_port() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut cfg = app("docker", 18080)?;
    cfg.direct = true;
    cfg.publish = 18080;
    cfg.direct_public = true;
    for engine in ["caddy", "traefik"] {
        fs::write(root.join("gateway"), engine)?;
        assert!(configure_access(root, &mut cfg).is_err());
        assert!(!cfg.direct);
        cfg.direct_public = false;
        configure_access(root, &mut cfg)?;
        assert!(cfg.mappings().is_empty());
        cfg.direct_public = true;
    }
    fs::write(root.join("gateway"), "none")?;
    cfg.domains.push("example.org".to_owned());
    assert!(configure_access(root, &mut cfg).is_err());
    let mut cfg = app("systemd", 18080)?;
    cfg.env.insert("HOST".to_owned(), "0.0.0.0".to_owned());
    cfg.env.insert("PORT".to_owned(), "1".to_owned());
    configure_access(root, &mut cfg)?;
    assert_eq!(
        systemd_environment(&cfg),
        "HOST=\"127.0.0.1\"\nPORT=\"18080\"\n"
    );
    cfg.direct_public = true;
    cfg.publish = 18081;
    assert!(configure_access(root, &mut cfg).is_err());
    cfg.publish = 18080;
    configure_access(root, &mut cfg)?;
    assert!(systemd_environment(&cfg).contains("HOST=\"0.0.0.0\""));
    cfg.direct_public = false;
    cfg.publish = 0;
    cfg.port = 8731;
    assert!(crate::routes::check_addresses(root, &cfg).is_err());
    Ok(())
}

#[test]
fn competing_direct_port_is_reserved_even_while_the_app_is_stopped() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("gateway"), "none")?;
    let mut cfg = app("docker", 18080)?;
    cfg.publish = 28882;
    cfg.direct_public = true;
    configure_access(root, &mut cfg)?;
    cfg.env
        .insert("PASSWORD".to_owned(), "not-for-client".to_owned());
    let item = Deployment {
        config: cfg,
        runtime: Default::default(),
    };
    fs::create_dir_all(control_dir(root, &item))?;
    save(root, &item)?;
    let free = crate::routes::port_status(root, "other:prod", 18080, 0, &[])?;
    assert_eq!(free["available"], false);
    assert!(
        free["message"]
            .as_str()
            .is_some_and(|s| s.contains("site:dev"))
    );
    assert!(!free.to_string().contains("not-for-client"));
    let mut rival = app("systemd", 28882)?;
    rival.instance = "rival".to_owned();
    configure_access(root, &mut rival)?;
    assert!(crate::routes::check_addresses(root, &rival).is_err());
    assert_eq!(item.exposed()["local_port"], 18080);
    Ok(())
}
