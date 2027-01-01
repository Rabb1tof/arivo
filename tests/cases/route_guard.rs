use super::*;

pub(super) fn grant() -> Grant {
    Grant {
        id: "c2d657ad-32b7-4af6-9aa4-c9321d48c213".into(),
        target: "systemd:x-ui-lab.service".into(),
        protocol: "tcp".into(),
        port: 9443,
        listen: 29123,
        container: None,
        group: "/system.slice/x-ui-lab.service".into(),
        executable: digest("xray"),
        xray: true,
    }
}

#[test]
fn grants_are_strict_and_disjoint_from_management() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    assert!(load(root)?.is_empty());
    let mut entry = grant();
    assert!(entry.is_xray());
    let mut all = Grants::from([(entry.id.clone(), entry.clone())]);
    write_atomic(&root.join(FILE), serde_json::to_vec(&all)?, 0o600)?;
    assert_eq!(load(root)?, all);
    assert!(!crate::external::granted(
        root,
        &entry.target,
        &entry.target
    ));
    let port = private_port(root, &all, &entry.id)?;
    assert_ne!(port, entry.listen);
    assert_eq!(port, private_port(root, &all, &entry.id)?);
    assert!(validate_request(&entry.id, &entry.target, "udp", 9443).is_err());
    let dir = crate::runtime::state_dir(root, "shop:prod");
    fs::create_dir_all(&dir)?;
    let stopped = serde_json::json!({"config":{"project":"shop","instance":"prod","method":"docker","publish":port},"runtime":{"running":false}});
    write_atomic(
        &dir.join("active.json"),
        serde_json::to_vec(&stopped)?,
        0o600,
    )?;
    assert_ne!(private_port(root, &all, &entry.id)?, port);
    entry.id = uuid::Uuid::new_v4().to_string();
    all.insert(entry.id.clone(), entry.clone());
    assert!(validate(&all).is_err());
    entry.listen = port;
    all.insert(entry.id.clone(), entry.clone());
    assert!(validate(&all).is_err());
    entry.port += 1;
    all.insert(entry.id.clone(), entry.clone());
    validate(&all)?;
    for bad in [
        "systemd:ssh.service",
        "systemd:arivo.service",
        "docker:arivo-controller",
        "127.0.0.1:8123",
        "systemd:../x-ui-lab.service",
    ] {
        assert!(validate_request(&entry.id, bad, "tcp", 9443).is_err());
    }
    for port in [
        0, 22, 443, 2053, 2375, 5432, 8731, 8732, 8733, 28731, 28732, 29032, 31123,
    ] {
        assert!(validate_request(&entry.id, &entry.target, "tcp", port).is_err());
    }
    assert!(validate_request(&entry.id, &entry.target, "sctp", 9443).is_err());
    entry.group = "/other/../system.slice/x-ui-lab.service".into();
    assert!(entry.validate().is_err());
    entry.group = "/system.slice/not-the-unit.service".into();
    assert!(entry.validate().is_err());
    write_atomic(&root.join(FILE), b"{}", 0o644)?;
    assert!(load(root).is_err());
    write_atomic(&root.join(FILE), b"{broken", 0o600)?;
    assert!(load(root).is_err());
    Ok(())
}
