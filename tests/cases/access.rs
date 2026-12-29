use super::*;
use crate::store::Store;

#[tokio::test]
async fn explicit_proxy_origin_and_internal_listener_stay_independent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        None,
    );
    let listen = "127.0.0.1:8731".parse()?;
    let access = Access::new(
        &node,
        listen,
        Some("https://panel.example.org".into()),
        false,
        None,
        None,
    )
    .await?;
    assert!(access.permits("panel.example.org", false, None));
    assert!(!access.permits("panel.example.org:8080", false, None));
    assert!(access.permits("localhost:8731", false, None));
    assert!(!access.permits("localhost:8732", false, None));
    assert_eq!(
        access.origin("panel.example.org").as_deref(),
        Some("https://panel.example.org")
    );
    for origin in [
        "http://panel.example.org",
        "https://panel.example.org/private",
        "https://other@panel.example.org",
        "https://panel.example.org/?name=value",
        "https://panel.example.org/#settings",
    ] {
        assert!(
            Access::new(&node, listen, Some(origin.into()), false, None, None)
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn private_tls_checks_the_peer_and_keeps_the_ssh_recovery_listener() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        None,
    );
    node.db
        .save(
            "access",
            &Policy {
                mode: "private".into(),
                ..Default::default()
            },
        )
        .await?;
    let name = "panel.example.org";
    let access = Access::new(
        &node,
        "0.0.0.0:8731".parse()?,
        Some(format!("https://{name}")),
        true,
        Some(8733),
        None,
    )
    .await?;
    for (peer, accepted) in [
        ("127.0.0.1", true),
        ("10.0.0.5", true),
        ("172.16.0.7", true),
        ("::1", true),
        ("fd00::7", true),
        ("198.51.100.10", false),
        ("2001:db8::1", false),
    ] {
        assert_eq!(
            access.permits(name, true, Some(peer.parse()?)),
            accepted,
            "{peer}"
        );
    }
    assert!(!access.permits(name, true, None));
    assert!(access.permits("localhost:8733", false, None));
    assert!(!access.permits("localhost:8731", false, None));
    Ok(())
}

#[tokio::test]
async fn lan_checks_listener_private_peer_exact_host_and_local_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        None,
    );
    let ip = "10.0.2.15:8731";
    let host = "192.168.10.8:8731";
    let info = crate::lan::Info {
        address: ip.parse()?,
        alias: Some(host.parse()?),
        fingerprint: "fixture".into(),
        certificate: "public".into(),
        authority: String::new(),
        authority_fingerprint: String::new(),
    };
    let access = Access::new(
        &node,
        "127.0.0.1:8731".parse()?,
        None,
        false,
        None,
        Some(info),
    )
    .await?;
    let peer = Some("10.0.2.30".parse()?);
    for name in [ip, host] {
        assert!(access.permits(name, true, peer));
        assert_eq!(access.origin(name), Some(format!("https://{name}")));
        assert!(!access.permits(name, false, peer));
        assert!(!access.permits(name, true, Some("203.0.113.1".parse()?)));
        assert!(!access.permits(name, true, None));
    }
    for name in [
        "localhost:8731",
        "10.0.2.15:8741",
        "example.test",
        "192.168.10.7:8731",
    ] {
        assert!(!access.permits(name, true, peer));
    }
    assert!(access.permits("localhost:8731", false, Some("127.0.0.1".parse()?)));
    access.current.write().unwrap().mode = "local".into();
    assert!(access.origin(ip).is_none());
    assert!(!access.permits(ip, true, peer));
    Ok(())
}
#[test]
fn legacy_domain_does_not_open_ip_and_confirm_adds_without_replacing_other_names() -> Result<()> {
    let mut p: Policy = serde_json::from_value(
        json!({"mode":"domain","domain":"one.example.org","pending":"two.example.org"}),
    )?;
    assert!(!p.private());
    assert!(p.accepts("one.example.org") && p.accepts("two.example.org"));
    p.confirm(false);
    assert!(!p.private());
    assert_eq!(p.domains(), vec!["one.example.org", "two.example.org"]);
    assert!(!p.accepts("other.example.org"));
    assert!(
        p.edit(
            &json!({"action":"remove","domain":"one.example.org"}),
            "https://two.example.org"
        )
        .is_err()
    );
    assert!(
        p.edit(
            &json!({"action":"remove","domain":"two.example.org"}),
            "https://two.example.org"
        )
        .is_err()
    );
    assert!(
        p.edit(
            &json!({"action":"primary","domain":"missing.example.org"}),
            "https://one.example.org"
        )
        .is_err()
    );
    p.pending = "three.example.org".into();
    assert!(
        p.edit(
            &json!({"action":"remove","domain":"two.example.org"}),
            "https://one.example.org"
        )
        .is_err()
    );
    let mut private = Policy {
        mode: "private".into(),
        pending: "three.example.org".into(),
        ..Default::default()
    };
    private.confirm(false);
    assert!(private.private());
    private.edit(
        &json!({"action":"remove","domain":"three.example.org"}),
        "http://localhost:8731",
    )?;
    assert!(private.domains().is_empty() && private.private());
    Ok(())
}
#[test]
fn one_hundred_panel_addresses_keep_private_access_and_the_primary() -> Result<()> {
    let mut p = Policy {
        mode: "private".into(),
        ..Default::default()
    };
    for i in 0..100 {
        p.pending = format!("panel-{i}.example.test");
        p.confirm(false);
    }
    let mut p: Policy = serde_json::from_slice(&serde_json::to_vec(&p)?)?;
    assert_eq!(p.domains().len(), 100);
    assert_eq!(p.domain, "panel-0.example.test");
    assert!(p.private() && p.accepts("panel-99.example.test"));
    p.edit(
        &json!({"action":"primary","domain":"panel-99.example.test"}),
        "http://localhost:8731",
    )?;
    assert_eq!(p.domain, "panel-99.example.test");
    assert!(p.accepts("panel-0.example.test"));
    assert_eq!(p.domains().len(), 100);
    assert!(!p.accepts("panel-100.example.test"));
    Ok(())
}

#[tokio::test]
async fn public_ip_survives_confirmation_toggle_and_restart_without_reopening_legacy_installs()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        None,
    );
    let auth = Auth::new(node.db.clone());
    let ip = "93.184.216.34:8731";
    let origin = format!("https://{ip}");
    let peer = Some("192.0.2.1".parse()?);
    let listen = "0.0.0.0:8731".parse()?;
    let open = || Access::new(&node, listen, Some(origin.clone()), true, Some(8733), None);
    let base = open().await?;
    let mut policy = base.current.read().unwrap().clone();
    assert!(policy.direct());
    assert!(base.public_ip.is_some());
    policy.pending = "panel.example.org".into();
    policy.confirm(true);
    policy.pending = "other.example.org".into();
    policy.confirm(true);
    assert!(policy.direct());
    node.db.save("access", &policy).await?;
    let panel = open().await?;
    assert!(panel.permits(ip, true, peer));
    assert!(!panel.permits("untrusted.example.org", true, peer));
    assert!(panel.active_origin(&origin));
    assert!(panel.permits("localhost:8733", false, None));
    assert!(panel.permits("other.example.org", false, None));
    let mut grant = Grant {
        member: None,
        origin: origin.clone(),
        owner: "test".into(),
        expires: crate::now() + 240,
        key: "fixture".into(),
        revoked: tokio::sync::watch::channel(false).1,
    };
    let disable = json!({"enabled":false});
    assert!(
        panel
            .change(&node, &auth, &grant, "access-ip", &disable)
            .await
            .is_err()
    );
    grant.origin = "https://panel.example.org".into();
    panel
        .change(&node, &auth, &grant, "access-ip", &disable)
        .await?;
    let panel = open().await?;
    assert!(!panel.permits(ip, true, peer));
    assert!(!panel.active_origin(&origin));
    assert!(panel.permits("panel.example.org", false, None));
    assert!(panel.permits("other.example.org", false, None));
    assert!(panel.permits("localhost:8733", false, None));
    let enable = json!({"enabled":true});
    assert!(
        panel
            .change(&node, &auth, &grant, "access-ip", &enable)
            .await
            .is_err()
    );
    node.db
        .save(
            "access",
            &json!({"mode":"domain","domain":"panel.example.org","pending":""}),
        )
        .await?;
    let legacy = open().await?;
    assert!(!legacy.permits(ip, true, peer));
    assert_eq!(
        legacy
            .change(&node, &auth, &grant, "access", &json!({}))
            .await?["ip_enabled"],
        false
    );
    policy.edit(
        &json!({"action":"remove","domain":"other.example.org"}),
        &origin,
    )?;
    policy.edit(
        &json!({"action":"remove","domain":"panel.example.org"}),
        &origin,
    )?;
    assert!(policy.direct() && policy.domains().is_empty());
    Ok(())
}
