use super::*;
use crate::{compose, deploy::Runtime, templates};

fn application() -> Result<Config> {
    Ok(serde_json::from_value(json!({
        "method":"compose","service":"app","project":"dns","instance":"prod",
        "source":"templates/adguard-home/compose.yaml","template":"adguard-home","bind":13000,"port":3000,
        "dns":{"interface":"wg0","address":"10.70.0.1","clients":["10.70.0.2","192.168.1.0/24"],"confirm":true},
        "env":{"ADMIN_PASSWORD":"not-a-real-password-1234"}
    }))?)
}

#[test]
fn no_generic_low_port_or_direct_dns_and_only_explicit_private_ranges() -> Result<()> {
    let cfg = application()?;
    cfg.validate()?;
    assert!(crate::runtime::validate_received(&cfg).is_err());
    let dns = cfg.dns.as_ref().unwrap();
    let mut rule = dns.clone();
    for invalid in [
        "0.0.0.0/0",
        "192.168.1.7/24",
        "8.8.8.8",
        "127.0.0.1",
        "100.128.0.1",
        "10.0.0.0/7",
        "192.168.0.1/32\nallow net *",
        "::1",
        "10.0.0.1/33",
    ] {
        rule.clients = vec![invalid.into()];
        assert!(rule.check().is_err(), "{invalid}");
    }
    rule.clients = vec!["100.64.0.0/10".into(), "172.16.0.0/12".into()];
    rule.check()?;
    rule.clients.push("172.16.0.1".into());
    assert!(rule.check().is_err());
    rule = dns.clone();
    rule.confirm = false;
    assert!(rule.check().is_err());
    let mut bad = cfg.clone();
    bad.publish = 13080;
    assert!(bad.validate().is_err());
    let mut bad = cfg.clone();
    bad.domains.push("dns.example.test".into());
    assert!(bad.validate().is_err());
    let mut bad = cfg.clone();
    bad.template.clear();
    assert!(bad.validate().is_err());
    bad.dns = None;
    for protocol in ["tcp", "udp"] {
        bad.ports = serde_json::from_value(json!([{"host":53,"target":5353,"protocol":protocol}]))?;
        assert!(bad.validate().is_err());
    }
    Ok(())
}

#[test]
fn old_mapping_cannot_restore_previous_dns_clients_or_skip_acl() -> Result<()> {
    let cfg = application()?;
    let mut item = Deployment {
        config: cfg,
        runtime: Runtime {
            release: "active".into(),
            ..Runtime::default()
        },
    };
    let temp = tempfile::tempdir()?;
    let dir = runtime::control_dir(temp.path(), &item);
    fs::create_dir_all(&dir)?;
    let template = templates::source("adguard-home")?;
    let mut model = compose::plan(template, &item.config, "sample")?.model;
    for (field, invalid) in [
        ("image", json!("different/coredns:1.15.0")),
        ("image", json!("coredns/coredns:latest")),
        ("cap_drop", json!([])),
        ("read_only", json!(false)),
        ("security_opt", json!([])),
    ] {
        let mut bad = model.clone();
        bad["services"]["dns"][field] = invalid;
        assert!(templates::configure(&mut bad, &item.config).is_err());
    }
    use std::os::unix::fs::PermissionsExt;
    let old_name = crate::util::text(&model["services"]["dns"]["configs"][0], "source")?.to_owned();
    assert_eq!(model["configs"][&old_name], json!({"file":"./Corefile"}));
    write_config(&dir, &item.config)?;
    let path = dir.join("Corefile");
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o444);
    assert!(fs::read_to_string(&path)?.contains("drop net *"));
    model["services"]["app"]["ports"] = json!(["0.0.0.0:53:5353/udp"]);
    fs::write(dir.join("compose.json"), serde_json::to_vec(&model)?)?;
    fs::write(dir.join("env"), item.config.env_text())?;
    item.config.dns.as_mut().unwrap().clients = vec!["10.70.0.12".into()];
    crate::containers::sync_ports(temp.path(), &item)?;
    let saved: Value = serde_json::from_slice(&fs::read(dir.join("compose.json"))?)?;
    assert!(saved["services"]["app"].get("ports").is_none());
    assert_eq!(saved["services"]["app"]["network_mode"], "service:dns");
    assert_eq!(
        saved["services"]["dns"]["cap_add"],
        json!(["NET_BIND_SERVICE"])
    );
    assert!(saved["services"]["app"].get("cap_add").is_none());
    assert_eq!(
        saved["services"]["dns"]["ports"],
        json!([
            "127.0.0.1:13000:3000",
            "10.70.0.1:53:1053/tcp",
            "10.70.0.1:53:1053/udp"
        ])
    );
    let source = crate::util::text(&saved["services"]["dns"]["configs"][0], "source")?;
    assert_ne!(source, old_name);
    assert!(saved["configs"].get(&old_name).is_none());
    assert_eq!(saved["configs"][source], json!({"file":"./Corefile"}));
    let acl = fs::read_to_string(&path)?;
    assert!(acl.contains("allow net 10.70.0.12\n") && !acl.contains("192.168."));
    assert!(!saved.to_string().contains("not-a-real-password"));
    Ok(())
}

#[test]
fn first_login_is_hashed_once_and_unsafe_existing_config_blocks_start() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let pass = "only-used-by-the-temporary-dns-test";
    seed(temp.path(), pass)?;
    let path = temp.path().join("AdGuardHome.yaml");
    let raw = fs::read_to_string(&path)?;
    assert!(!raw.contains(pass));
    let parsed: Value = serde_json::from_str(&raw)?;
    assert!(bcrypt::verify(
        pass,
        field(&parsed["users"][0], "password")
    )?);
    seed(temp.path(), "other-ignored-password")?;
    assert_eq!(raw, fs::read_to_string(&path)?);
    fs::write(&path, "users: []\n")?;
    assert!(seed(temp.path(), pass).is_err());
    fs::write(&path, raw.replace("127.0.0.1", "0.0.0.0"))?;
    assert!(seed(temp.path(), pass).is_err());
    Ok(())
}

#[test]
fn interface_candidates_and_each_dns_transport_are_checked_separately() -> Result<()> {
    let current = devices(&[
        json!({"ifname":"docker0","addr_info":[{"local":"172.17.0.1"}]}),
        json!({"ifname":"eth0","addr_info":[{"local":"198.51.100.1"}]}),
        json!({"ifname":"tailscale0","addr_info":[{"local":"100.70.10.1"}]}),
        json!({"ifname":"wg0","addr_info":[{"local":"10.70.0.1"}]}),
    ]);
    assert_eq!(current.len(), 2);
    let ip = Ipv4Addr::LOCALHOST;
    let tcp = TcpListener::bind((ip, 0))?;
    let port = tcp.local_addr()?.port();
    let udp = UdpSocket::bind((ip, port))?;
    assert_eq!(occupancy(ip, port, "", &[]), (true, true));
    drop(tcp);
    assert_eq!(occupancy(ip, port, "", &[]), (false, true));
    drop(udp);
    assert_eq!(occupancy(ip, port, "", &[]), (false, false));
    Ok(())
}

#[test]
fn signed_editions_can_only_change_approved_images_and_keep_private_endpoints() -> Result<()> {
    for id in ["headscale", "adguard-home"] {
        let raw = std::str::from_utf8(templates::source(id)?)?;
        let first = raw.find("@sha256:").unwrap();
        let mut pinned = raw.to_owned();
        pinned.replace_range(first + 8..first + 72, &"1".repeat(64));
        templates::validate_document(id, pinned.as_bytes())?;
        let mut mutable = raw.to_owned();
        mutable.replace_range(first..first + 72, "");
        assert!(templates::validate_document(id, mutable.as_bytes()).is_err());
        let rogue = raw.replace("restart: unless-stopped", "network_mode: host");
        assert!(templates::validate_document(id, rogue.as_bytes()).is_err());
        if id == "adguard-home" {
            let replaced = raw.replace("coredns/coredns:", "foreign/dns:");
            assert!(templates::validate_document(id, replaced.as_bytes()).is_err());
            let mut cfg = application()?;
            cfg.dns = None;
            assert!(cfg.validate().is_err());
        } else {
            let mut cfg: Config = serde_json::from_value(
                json!({"template":id,"method":"compose","service":"app",
                "project":"site","instance":"prod","port":8080,"source":"templates/headscale/compose.yaml",
                "domains":["mesh.test"]}),
            )?;
            cfg.validate()?;
            let mut model = json!({"services":{"app":{"ports":["0.0.0.0:8080:8080"]}}});
            render(&mut model, &cfg)?;
            assert!(model["services"]["app"].get("ports").is_none());
            let source = field(&model["services"]["app"]["configs"][0], "source").to_owned();
            assert_eq!(
                model["configs"][&source],
                json!({"file":"./headscale.yaml"})
            );
            let folder = tempfile::tempdir()?;
            write_config(folder.path(), &cfg)?;
            let path = folder.path().join("headscale.yaml");
            assert!(fs::read_to_string(&path)?.contains("https://mesh.test"));
            cfg.domains[0] = "changed.test".into();
            render(&mut model, &cfg)?;
            write_config(folder.path(), &cfg)?;
            assert!(model["configs"].get(&source).is_none());
            assert!(fs::read_to_string(path)?.contains("https://changed.test"));
            cfg.domains.push("secondary.test".into());
            assert!(cfg.validate().is_err());
        }
    }
    Ok(())
}
