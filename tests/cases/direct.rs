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
    old.ports = serde_json::from_value(
        json!([{"host":18091,"target":9443,"protocol":"tcp","public":true}]),
    )?;
    current.ports =
        serde_json::from_value(json!([{"host":18091,"target":51820,"protocol":"udp"}]))?;
    rollback_access(dir.path(), &mut old, &current)?;
    assert_eq!(old.domains, current.domains);
    assert!(old.redirect_aliases);
    assert_eq!(old.publish, 0);
    assert_eq!(old.ports, current.ports);
    assert_eq!(old.mappings(), ["127.0.0.1:18091:51820/udp"]);
    assert_eq!(old.port, 8080);
    assert!(rollback_access(dir.path(), &mut app("docker", 0)?, &current).is_err());
    current.domains.clear();
    current.redirect_aliases = false;
    current.publish = 19282;
    assert!(rollback_access(dir.path(), &mut app("docker", 0)?, &current).is_err());
    rollback_access(dir.path(), &mut old, &current)?;
    assert!(old.domains.is_empty() && !old.redirect_aliases);
    assert_eq!(old.publish, 19282);
    Ok(())
}

#[tokio::test]
async fn preview_keeps_local_binding_and_service_for_non_compose_placements() -> Result<()> {
    let mut cfg = app("docker", 8080)?;
    cfg.bind = 18443;
    for placement in [false, true] {
        let preview = preview(&cfg, placement).await?;
        assert_eq!(preview["bind"], cfg.bind);
        assert_eq!(preview["service"], cfg.source);
        assert!(preview.get("revision").is_none());
    }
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
    assert_eq!(free["presentation"]["key"], "server.checks.used");
    assert_eq!(
        free["presentation"]["args"],
        json!({"port":"18080","instance":"site:dev"})
    );
    assert!(!free.to_string().contains("not-for-client"));
    let mut rival = app("systemd", 28882)?;
    rival.instance = "rival".to_owned();
    configure_access(root, &mut rival)?;
    assert!(crate::routes::check_addresses(root, &rival).is_err());
    assert_eq!(item.exposed()["local_port"], 18080);
    Ok(())
}

#[test]
fn container_ports_are_protocol_scoped_in_every_gateway_mode() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut value = serde_json::to_value(app("compose", 0)?)?;
    value["ports"] = json!([
        {"host":41580,"target":5300,"protocol":"udp","public":true},
        {"host":41580,"target":5300,"protocol":"tcp"}
    ]);
    let mut cfg: Config = serde_json::from_value(value.clone())?;
    for engine in ["none", "traefik", "caddy"] {
        fs::write(root.join("gateway"), engine)?;
        configure_access(root, &mut cfg)?;
        assert_eq!(
            cfg.mappings(),
            ["0.0.0.0:41580:5300/udp", "127.0.0.1:41580:5300/tcp"]
        );
        let item = Deployment {
            config: cfg.clone(),
            runtime: Default::default(),
        };
        fs::create_dir_all(control_dir(root, &item))?;
        save(root, &item)?;
        let mut rival = cfg.clone();
        rival.instance = "other".into();
        for port in value["ports"].as_array().unwrap() {
            rival.ports = serde_json::from_value(json!([port]))?;
            assert!(crate::routes::check_addresses(root, &rival).is_err());
        }
        assert_eq!(
            crate::routes::port_status(root, "other:prod", 41580, 0, &[])?["available"],
            false
        );
    }
    for (field, invalid) in [("method", json!("systemd")), ("port", json!(41580))] {
        let mut bad = value.clone();
        bad[field] = invalid;
        fs::write(root.join("gateway"), "none")?;
        assert!(configure_access(root, &mut serde_json::from_value(bad)?).is_err());
    }
    for (field, invalid) in [
        ("protocol", json!("udp")),
        ("target", json!(0)),
        ("host", json!(8731)),
        ("host", json!(443)),
    ] {
        let mut bad = value.clone();
        bad["ports"][1][field] = invalid;
        assert!(serde_json::from_value::<Config>(bad)?.validate().is_err());
    }
    Ok(())
}

#[test]
fn udp_occupancy_is_checked_before_stopping_any_workload() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
    let occupied = socket.local_addr()?.port();
    let mut cfg = app("docker", 0)?;
    cfg.ports = serde_json::from_value(json!([{"host":occupied,"target":51234,"protocol":"udp"}]))?;
    assert!(crate::routes::check_addresses(dir.path(), &cfg).is_err());
    drop(socket);
    crate::routes::check_addresses(dir.path(), &cfg)?;
    Ok(())
}

#[test]
fn rollback_keeps_closed_proxy_ports_and_current_telegram_credentials() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut previous: Config = serde_json::from_value(json!({
        "project":"tg","instance":"prod","service":"app","method":"compose",
        "template":"telemt","source":"templates/telemt/compose.yaml",
        "env":{"TG_SECRET":"a".repeat(32),"PUBLIC_HOST":"example.org"},
        "ports":[{"host":18091,"target":8443,"protocol":"tcp","public":true}]
    }))?;
    let old_env = previous.env_text();
    let mut current = previous.clone();
    current.ports[0].public = false;
    current.ports[0].host = 18092;
    current.env.insert("TG_SECRET".into(), "b".repeat(32));
    rollback_access(tmp.path(), &mut previous, &current)?;
    let release = Deployment {
        config: previous,
        runtime: Default::default(),
    };
    let dir = control_dir(tmp.path(), &release);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("env"), old_env)?;
    fs::write(
        dir.join("compose.json"),
        r#"{"services":{"app":{"ports":["0.0.0.0:18091:8443/tcp"]}}}"#,
    )?;
    crate::containers::sync_ports(tmp.path(), &release)?;
    let model: Value = serde_json::from_slice(&fs::read(dir.join("compose.json"))?)?;
    assert_eq!(
        model["services"]["app"]["ports"],
        json!(["127.0.0.1:18092:8443/tcp"])
    );
    assert_eq!(fs::read_to_string(dir.join("env"))?, current.env_text());
    Ok(())
}
