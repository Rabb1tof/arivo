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
            Access::new(&node, listen, Some(origin.into()), false, None)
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
