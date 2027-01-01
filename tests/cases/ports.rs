use super::*;

const ACTIVE: &str = "Status: active\nDefault: deny (incoming), allow (outgoing), deny (routed)\n";
const SSH: &str = "### tuple ### allow tcp 2244 0.0.0.0/0 any 192.0.2.0/24 in comment=535348\n-A ufw-user-input -p tcp --dport 2244 -s 192.0.2.0/24 -j ACCEPT";
const UDP: &str = "### tuple ### deny udp 9000:9050 0.0.0.0/0 any 0.0.0.0/0 in\n-A ufw-user-input -p udp --dport 9000:9050 -j DROP";
const V6: &str = "### tuple ### allow tcp 443 ::/0 any 2001:db8::/32 in\n-A ufw6-user-input -p tcp --dport 443 -s 2001:db8::/32 -j ACCEPT";
const EMPTY: &str = "*filter\n### RULES ###\nCOMMIT\n";
fn file(rows: &[&str]) -> String {
    format!(
        "*filter\n### RULES ###\n\n{}\n\n### END RULES ###\nCOMMIT\n",
        rows.join("\n\n")
    )
}
fn firewall() -> Firewall {
    Firewall::parse(ACTIVE, true, [file(&[SSH, UDP]), file(&[V6])])
}
fn add() -> Change {
    serde_json::from_value(json!({"action":"add","port":"8080","protocol":"tcp","policy":"allow","source":"192.0.2.7"})).unwrap()
}
pub(crate) fn script(path: &Path, text: &str) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    crate::util::write_atomic(
        path,
        format!("#!/bin/sh\nset -eu\nif [ \"$1\" = --fixture-ready ]; then exit 0; fi\n{text}\n"),
        0o700,
    )?;
    // A concurrent test can briefly inherit the writer between fork and
    // exec. Probe only the fixture stub, never retry an operation itself.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match std::process::Command::new(path)
            .env_clear()
            .arg("--fixture-ready")
            .status()
        {
            Err(error)
                if error.raw_os_error() == Some(libc::ETXTBSY)
                    && std::time::Instant::now() < until =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            result => {
                assert!(result?.success());
                return Ok(());
            }
        }
    }
}

#[test]
fn agent_port_hint_uses_the_first_applicable_ipv4_ufw_rule_only() {
    let check = |rules: &[&str]| {
        agent_access(
            &Firewall::parse(ACTIVE, true, [file(rules), file(&[V6])]),
            9472,
        )
    };
    let allow = "### tuple ### allow tcp 9471:9474 0.0.0.0/0 any 0.0.0.0/0 in";
    let deny = "### tuple ### deny any 9472 0.0.0.0/0 any 0.0.0.0/0 in";
    let narrow = "### tuple ### allow tcp 9472 0.0.0.0/0 any 192.0.2.5 in";
    assert_eq!(check(&[]), "blocked");
    assert_eq!(check(&[SSH, UDP]), "blocked");
    assert_eq!(check(&[deny, allow]), "blocked");
    assert_eq!(check(&[allow, deny]), "allow");
    assert_eq!(check(&[narrow, deny]), "conditional");
    assert_eq!(check(&[&allow.replace(" in", " in_eth0")]), "conditional");
    assert_eq!(check(&["### tuple ### malformed"]), "unknown");
    assert_eq!(agent_access(&Firewall::default(), 8732), "unknown");
}

#[test]
fn validate_only_explicit_numbers_protocols_and_canonical_networks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fw = firewall();
    let mut change = add();
    for invalid in [
        "0",
        "65536",
        "1-0",
        "2-1",
        "1-1",
        "-1",
        "001",
        "1,0",
        "80/tcp",
        "80;echo 1",
        "1\n2",
        "1:3,2:4",
        "1,1",
        "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16",
    ] {
        change.port = invalid.into();
        assert!(fw.plan(&change, dir.path()).is_err(), "accepted {invalid}");
    }
    change.port = "1-65535".into();
    change.protocol = "both".into();
    assert!(fw.plan(&change, dir.path()).is_err());
    change.protocol = "udp".into();
    assert_eq!(fw.plan(&change, dir.path())?.new[0].port, "1:65535");
    for invalid in [
        "localhost",
        "-v",
        "127.0.0.1/32 --dry-run",
        "::1/129",
        "192.0.2.7/24",
        "192.0.2.0/33",
        "::/",
        "0.0.0.0/+1",
        "$(id)",
        "any\n",
    ] {
        change.source = invalid.into();
        assert!(fw.plan(&change, dir.path()).is_err(), "accepted {invalid}");
    }
    change.source = "any".into();
    let plan = fw.plan(&change, dir.path())?;
    assert_eq!(plan.new[0].source, "0.0.0.0/0");
    assert_eq!(plan.new[1].source, "::/0");
    change.protocol = "icmp".into();
    assert!(fw.plan(&change, dir.path()).is_err());
    change.protocol = "tcp".into();
    change.policy = "default".into();
    assert!(fw.plan(&change, dir.path()).is_err());
    change.action = "enable".into();
    assert!(fw.plan(&change, dir.path()).is_err());
    assert!(
        serde_json::from_value::<Change>(json!({"action":"add","command":"ufw disable"})).is_err()
    );
    assert!(contains("192.0.2.0/24", "192.0.2.255".parse()?));
    assert!(!contains("192.0.2.0/24", "192.0.3.1".parse()?));
    assert!(contains("2001:db8::/32", "2001:db8:1::1".parse()?));
    assert!(!contains("::/0", "192.0.2.1".parse()?));
    assert!(!contains("not-ip", "192.0.2.1".parse()?));
    Ok(())
}

#[test]
fn manual_records_require_explicit_selection_and_keep_order_family_and_comments() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fw = firewall();
    let mut change = Change {
        source: "192.0.2.0/24".into(),
        port: "2244".into(),
        policy: "deny".into(),
        ..add()
    };
    assert!(fw.plan(&change, dir.path()).is_err());
    change.action = "edit".into();
    change.rule = fw.rules[0].id();
    let swap = fw.plan(&change, dir.path())?;
    assert_eq!(swap.new[0].comment, "SSH");
    assert_eq!(swap.steps(&fw)?.len(), 1);
    let deny = SSH.replace("allow", "deny").replace("ACCEPT", "DROP");
    let step = &swap.steps(&fw)?[0];
    step.verify(&fw.raw[0], &file(&[&deny, UDP]), 0)?;
    assert!(step.verify(&fw.raw[0], &file(&[&deny]), 0).is_err());
    assert!(
        step.verify(
            &fw.raw[0],
            &file(&[&deny, &UDP.replace("DROP", "ACCEPT")]),
            0
        )
        .is_err()
    );
    assert!(
        step.verify(
            &fw.raw[0],
            &file(&[&format!("{deny}\n-A ufw-user-input -j DROP"), UDP]),
            0
        )
        .is_err()
    );
    change.source = "any".into();
    change.port = "9999".into();
    let edit = fw.plan(&change, dir.path())?;
    assert_eq!(edit.new.len(), 1);
    assert_eq!(edit.new[0].source, "0.0.0.0/0");
    let steps = edit.steps(&fw)?;
    assert_eq!(steps[0].prefix, ["insert", "1"]);
    assert_eq!(steps[1].prefix, ["delete"]);
    assert_eq!(steps[1].slot, 1);
    change.source = "2001:db8::1".into();
    assert!(fw.plan(&change, dir.path()).is_err());
    let mut del: Change =
        serde_json::from_value(json!({"action":"delete","rule":fw.rules[2].id()}))?;
    let delete = fw.plan(&del, dir.path())?;
    assert!(delete.new.is_empty());
    delete.steps(&fw)?[0].verify(&fw.raw[1], EMPTY, 0)?;
    del.rule = "stale".into();
    assert!(fw.plan(&del, dir.path()).is_err());
    Ok(())
}

#[test]
fn disabled_unsupported_ambiguous_and_forwarded_rules_are_view_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let profiles = file(&[
        "### tuple ### allow tcp 80 0.0.0.0/0 any 0.0.0.0/0 Web%20Server - in",
        "### tuple ### allow udp 443 0.0.0.0/0 any 0.0.0.0/0 Web%20Server - in",
        "### tuple ### route:allow tcp 25 0.0.0.0/0 any 0.0.0.0/0 in_eth0!out_eth1",
        "### tuple ### allow tcp 110 0.0.0.0/0 any 0.0.0.0/0 out",
        "### tuple ### limit_log tcp 22 0.0.0.0/0 any 0.0.0.0/0 OpenSSH - in_eth1",
    ]);
    let fw = Firewall::parse(ACTIVE, false, [profiles, file(&[V6])]);
    let data = view(&fw, &Inventory::default(), dir.path())?;
    assert_eq!(data["rules"].as_array().unwrap().len(), 6);
    assert_eq!(data["rules"][0]["profile"], "Web Server");
    for index in [0, 1, 2, 3, 5] {
        assert_eq!(data["rules"][index]["editable"], false);
    }
    assert_eq!(data["rules"][4]["editable"], true);
    let v6 = Change {
        source: "2001:db8::1".into(),
        ..add()
    };
    assert!(fw.plan(&v6, dir.path()).is_err());
    let disabled = Firewall::parse("Status: inactive", false, fw.raw);
    assert!(disabled.plan(&add(), dir.path()).is_err());
    assert!(!disabled.editable(&disabled.rules[0]));
    let broken = Firewall::parse(
        ACTIVE,
        false,
        [file(&["### tuple ### unknown"]), String::new()],
    );
    assert_eq!(broken.unknown, ["unknown"]);
    assert!(broken.plan(&add(), dir.path()).is_err());
    Ok(())
}

#[test]
fn only_matching_receipts_change_ownership_and_stale_reviews_never_match() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let id = uuid::Uuid::new_v4();
    let mark = data_encoding::HEXLOWER.encode(format!("Arivo-route-8080-{id}").as_bytes());
    let raw = format!("### tuple ### allow tcp 8080 192.0.2.7 any 0.0.0.0/0 in comment={mark}");
    let fw = Firewall::parse(ACTIVE, false, [file(&[&raw]), String::new()]);
    let old = &fw.rules[0];
    let path = dir.path().join("ufw-route-8080");
    fs::write(&path, format!("192.0.2.1 8080 {id}\n"))?;
    assert!(old.receipt(dir.path()).is_none());
    fs::write(&path, format!("192.0.2.7 8080 {id}\n"))?;
    assert_eq!(old.receipt(dir.path()), Some(path));
    let change = Change {
        action: "edit".into(),
        rule: old.id(),
        ..add()
    };
    let plan = fw.plan(&change, dir.path())?;
    assert_eq!(plan.new[0].owner(dir.path()).0, "server.port.manual_owner");
    assert_eq!(plan.new[0].owner(dir.path()).to_string(), "Arivo · manual");
    assert_eq!(plan.new[0].destination, "192.0.2.7");
    let info = Inventory::default();
    let before = review(&fw, &info, &plan, "node-a")?;
    assert_ne!(before["key"], review(&fw, &info, &plan, "node-b")?["key"]);
    assert_ne!(
        before["key"],
        review(&firewall(), &info, &plan, "node-a")?["key"]
    );
    Ok(())
}

#[tokio::test]
async fn sockets_docker_runtime_routes_ssh_panel_and_agents_are_correlated_without_env_secrets()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    for entry in ["etc/arivo", "proc/17", "var/run", "instances/demo"] {
        fs::create_dir_all(dir.join(entry))?;
    }
    fs::write(
        dir.join("etc/arivo/panel.env"),
        "ARIVO_LISTEN=127.0.0.1:10101\nARIVO_INTERNAL_PORT=28732\n",
    )?;
    fs::write(dir.join("proc/17/cgroup"), "0::/system.slice/ssh.service\n")?;
    fs::write(dir.join("var/run/docker.sock"), "")?;
    script(
        &dir.join("usr/bin/ss"),
        r#"if [ "$3" = "-4" ]; then
echo 'tcp LISTEN 0 128 0.0.0.0:2244 0.0.0.0:* users:(("sshd",pid=17,fd=9))'
echo 'tcp LISTEN 0 128 127.0.0.1:12345 0.0.0.0:* users:(("arivo",pid=18,fd=9))'
echo 'udp UNCONN 0 0 0.0.0.0:9030 0.0.0.0:*'
else
echo 'tcp LISTEN 0 128 [::]:443 [::]:*'
fi"#,
    )?;
    script(
        &dir.join("usr/bin/docker"),
        r#"if [ "$1" = ps ]; then
printf '%064d\n' 17
else
printf '/web\t%064d\t{"8080/tcp":[{"HostIp":"0.0.0.0","HostPort":"2244"}],"90/tcp":null}\n' 17
fi"#,
    )?;
    script(&dir.join("usr/sbin/sshd"), "echo 'port 2222'")?;
    script(
        &dir.join("usr/bin/systemctl"),
        "echo '0.0.0.0:2277 (Stream)'",
    )?;
    fs::write(dir.join("routes.json"),json!({"example.test":{"host":"example.test","target":"127.0.0.1:4321","instance":"site:prod","enabled":true,"external":false}}).to_string())?;
    fs::write(dir.join("instances/demo/active.json"),json!({
        "config":{"project":"site","instance":"prod","method":"docker","env":{"SECRET":"private"}},
        "runtime":{"release":"current","endpoint":"127.0.0.1:5555","targets":["docker:web"],"running":true,"changed":0,"revision":"id"}
    }).to_string())?;
    let info = inventory::inspect(dir, dir).await;
    assert!(info.warnings.is_empty(), "{:?}", info.warnings);
    assert_eq!(info.listeners.len(), 5);
    assert_eq!(
        info.listeners
            .iter()
            .find(|l| l.container == "web")
            .unwrap()
            .container_id,
        format!("{:064}", 17)
    );
    assert_eq!(info.apps[&2222].first().unwrap().to_string(), "SSH");
    assert!(
        info.apps[&2244]
            .iter()
            .any(|item| item.to_string() == "site:prod")
    );
    for port in [2277, 5555, 10101, 12345, 28731, 28732] {
        assert!(info.apps.contains_key(&port));
    }
    let fw = firewall();
    let data = view(&fw, &info, dir)?;
    assert!(!data.to_string().contains("private"));
    assert!(
        data["listeners"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["service"] == "ssh.service" && l["rules"][0] == fw.rules[0].id())
    );
    let change = Change {
        source: "192.0.2.12".into(),
        port: "2244".into(),
        ..add()
    };
    let plan = fw.plan(&change, dir)?;
    let display = review(&fw, &info, &plan, "node")?;
    assert!(display["affected"].to_string().contains("SSH"));
    assert!(display["affected"].to_string().contains("Docker"));
    assert_eq!(display["overlap"].as_array().unwrap().len(), 1);
    assert!(inventory::socket("tcp malformed", 0, dir).is_none());
    assert!(inventory::published("unexpected").is_err());
    Ok(())
}

#[test]
fn address_check_is_ordered_family_specific_and_conditional_rules_remain_uncertain() -> Result<()> {
    let mut fw = firewall();
    let info = Inventory::default();
    let query = |source: &str, port, protocol: &str| Check {
        source: source.parse().unwrap(),
        port,
        protocol: protocol.into(),
        destination: None,
    };
    assert_eq!(
        check(&fw, &info, query("192.0.2.8", 2244, "tcp"))?["decision"],
        "allow"
    );
    assert_eq!(
        check(&fw, &info, query("192.0.3.8", 2244, "tcp"))?["decision"],
        "deny"
    );
    assert_eq!(
        check(&fw, &info, query("192.0.2.8", 2244, "udp"))?["decision"],
        "deny"
    );
    assert_eq!(
        check(&fw, &info, query("2001:db8::7", 443, "tcp"))?["decision"],
        "allow"
    );
    assert_eq!(
        check(&fw, &info, query("192.0.2.8", 9030, "udp"))?["rule"],
        fw.rules[1].id()
    );
    fw.rules[0].direction = "in_eth1".into();
    assert_eq!(
        check(&fw, &info, query("192.0.2.8", 2244, "tcp"))?["decision"],
        "unknown"
    );
    assert!(check(&fw, &info, query("192.0.2.8", 0, "tcp")).is_err());
    Ok(())
}

#[tokio::test]
async fn ssh_change_requires_a_matching_active_rule_or_a_confirmed_inactive_firewall() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let etc = dir.path();
    let binary = etc.join("ufw-test");
    let source: IpAddr = "192.0.2.7".parse()?;
    let destination: IpAddr = "192.0.2.9".parse()?;
    let review = |ip, port| ssh_port_rule((etc, binary.to_str().unwrap()), ip, destination, port);
    // Missing is different from a broken installation or conflicting state.
    assert_eq!(review(source, 2244).await?, None);
    fs::create_dir(etc.join("ufw"))?;
    fs::create_dir(etc.join("default"))?;
    fs::write(etc.join("default/ufw"), "IPV6=no\n")?;
    let config = etc.join("ufw/ufw.conf");
    fs::write(&config, "ENABLED=yes\n")?;
    assert!(review(source, 2244).await.is_err());
    script(
        &binary,
        r#"cd "$(dirname "$0")"
[ "$*" = "status verbose" ]
cat status"#,
    )?;
    let status = etc.join("status");
    fs::write(&status, "Status: inactive\n")?;
    assert!(review(source, 2244).await.is_err());
    fs::write(&config, "ENABLED=no\n")?;
    assert_eq!(review(source, 2244).await?, None);
    fs::write(&status, "Status: unknown\n")?;
    assert!(review(source, 2244).await.is_err());
    fs::write(&config, "ENABLED=yes\n")?;
    fs::write(&status, ACTIVE)?;
    fs::write(etc.join("ufw/user.rules"), file(&[SSH]))?;
    assert!(review(source, 2244).await?.is_some());
    assert!(review("198.51.100.1".parse()?, 2244).await.is_err());
    assert!(review(source, 22).await.is_err());
    fs::write(
        &status,
        ACTIVE.replace("deny (incoming)", "allow (incoming)"),
    )?;
    assert!(review(source, 22).await.is_err());
    Ok(())
}

#[tokio::test]
async fn isolated_ufw_trial_verifies_exact_arguments_and_rejects_drift_before_writing() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let etc = temp.path();
    fs::create_dir_all(etc.join("ufw"))?;
    fs::create_dir_all(etc.join("default"))?;
    fs::write(etc.join("default/ufw"), "IPV6=no\n")?;
    fs::write(etc.join("ufw/ufw.conf"), "ENABLED=yes\n")?;
    fs::write(etc.join("status"), ACTIVE)?;
    fs::write(etc.join("ufw/user.rules"), EMPTY)?;
    fs::write(
        etc.join("result"),
        file(&[
            "### tuple ### allow tcp 8080 0.0.0.0/0 any 192.0.2.7 in comment=417269766f20506f727473\n-A ufw-user-input -p tcp --dport 8080 -s 192.0.2.7 -j ACCEPT",
        ]),
    )?;
    // Only this local script runs. No sudo, system UFW or network access.
    let binary = etc.join("fixture");
    script(
        &binary,
        r#"cd "$(dirname "$0")"
if [ "$1" = status ]; then cat status; exit 0; fi
dry=no
if [ "$1" = --dry-run ]; then dry=yes; shift; fi
[ "$#" -eq 13 ] && [ "$*" = "prepend allow in proto tcp from 192.0.2.7 to 0.0.0.0/0 port 8080 comment Arivo Ports" ] || exit 3
if [ "$dry" = yes ]; then cat result; else
  sed '/^COMMIT/i-A ufw-user-limit -j REJECT' result > ufw/user.rules
fi"#,
    )?;
    let host = ufw::Host {
        binary: binary.to_str().unwrap(),
        etc,
    };
    let fw = host.read().await;
    let plan = fw.plan(&add(), etc)?;
    host.run(&fw, &plan, None).await?;
    assert_eq!(fs::read_to_string(etc.join("ufw/user.rules"))?, EMPTY);
    fs::write(etc.join("ufw/user.rules"), file(&[UDP]))?;
    assert!(host.run(&fw, &plan, Some(etc)).await.is_err());
    assert!(!etc.join(netchange::EXPECTED[0]).exists());
    assert_eq!(
        fs::read_to_string(etc.join("ufw/user.rules"))?,
        file(&[UDP])
    );
    fs::write(etc.join("ufw/user.rules"), EMPTY)?;
    host.run(&fw, &plan, Some(etc)).await?;
    assert_eq!(host.read().await.rules, plan.new);
    verify_trial(etc, host.binary, etc).await?;
    fs::write(etc.join("ufw/user.rules"), file(&[UDP]))?;
    assert!(verify_trial(etc, host.binary, etc).await.is_err());
    assert!(
        dispatch(etc, "ports-apply", json!({"key":"x","acknowledged":false}))
            .await
            .is_err()
    );
    assert!(
        dispatch(etc, "ports", json!({"command":"any"}))
            .await
            .is_err()
    );
    assert!(dispatch(etc, "unknown", json!({})).await.is_err());
    Ok(())
}

#[test]
fn profile_tuples_are_one_cli_position_but_keep_their_physical_order() -> Result<()> {
    let root = tempfile::tempdir()?;
    let a = "### tuple ### allow tcp 80 0.0.0.0/0 any 0.0.0.0/0 Web - in\n-A ufw-user-input -p tcp --dport 80 -j ACCEPT";
    let b = "### tuple ### allow udp 443 0.0.0.0/0 any 0.0.0.0/0 Web - in\n-A ufw-user-input -p udp --dport 443 -j ACCEPT";
    let fw = Firewall::parse(ACTIVE, true, [file(&[a, b, SSH]), file(&[V6])]);
    let change = Change {
        action: "edit".into(),
        rule: fw.rules[2].id(),
        port: "2244".into(),
        ..add()
    };
    let plan = fw.plan(&change, root.path())?;
    let steps = plan.steps(&fw)?;
    assert!(steps[0].prefix.is_empty());
    assert_eq!(steps[0].slot, 3);
    assert_eq!(steps[1].slot, 2);
    let new = SSH.replace("192.0.2.0/24", "192.0.2.7");
    let expanded = file(&[a, b, SSH, &new]);
    steps[0].verify(&fw.raw[0], &expanded, steps[0].slot)?;
    steps[1].verify(&expanded, &file(&[a, b, &new]), steps[1].slot)?;
    let fw = Firewall::parse(ACTIVE, true, [file(&[a, b, SSH, UDP]), file(&[V6])]);
    let steps = plan.steps(&fw)?;
    assert_eq!(steps[0].prefix, ["insert", "2"]);
    assert_eq!(steps[0].slot, 2);
    let expanded = file(&[a, b, &new, SSH, UDP]);
    steps[0].verify(&fw.raw[0], &expanded, steps[0].slot)?;
    steps[1].verify(&expanded, &file(&[a, b, &new, UDP]), steps[1].slot)?;
    assert_eq!(
        rollback_rules(&file(&[SSH, UDP]), &file(&[UDP]), &file(&[a, b, UDP]), 0)?,
        file(&[a, b, SSH, UDP])
    );
    Ok(())
}

#[tokio::test]
async fn language_independent_legacy_port_review_samples() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fw = firewall();
    let mut info = Inventory::default();
    info.listeners.push(inventory::Listener {
        port: 8080,
        protocol: "tcp".into(),
        address: "127.0.0.1".into(),
        ..Default::default()
    });
    info.listeners.push(inventory::Listener {
        port: 8080,
        protocol: "tcp".into(),
        address: "0.0.0.0".into(),
        container: "fixture".into(),
        target: 9000,
        ..Default::default()
    });
    info.dependencies(dir.path(), "ARIVO_LISTEN=127.0.0.1:8080", "port 8080")?;
    let changes = [
        Change {
            source: "any".into(),
            protocol: "both".into(),
            ..add()
        },
        Change {
            port: "2244".into(),
            source: "any".into(),
            policy: "deny".into(),
            ..add()
        },
        Change {
            action: "edit".into(),
            rule: fw.rules[0].id(),
            ..add()
        },
        serde_json::from_value(json!({"action":"delete","rule":fw.rules[1].id()}))?,
    ];
    // Golden values produced by the pre-localization implementation with
    // these exact rules, selectors, affected applications and node identity.
    let expected = [
        "2f5a8f0bd9ab6bd6242c1b8e72bf1cf0a10e3beebff75149ce56b525328c2071",
        "de0ada43ad877d279994e9efa651fe70a3c4129ee9aadace473e784f5eb3b6ea",
        "4e410117cb85fdfcc6c4f174d1dda6b3edfd05055fba27e7694594839473b6f6",
        "5b891a96b9ab825976024c1ded0a0011e355634ceb827671a4ee2c401b51765b",
    ];
    for (change, key) in changes.into_iter().zip(expected) {
        let plan = fw.plan(&change, dir.path())?;
        let original = review(&fw, &info, &plan, "node-a")?;
        for tag in ["en", "ru", "de"] {
            let language = crate::language::resolve("panel", tag);
            let translated = language
                .scope(async {
                    let plan = fw.plan(&change, dir.path())?;
                    review(&fw, &info, &plan, "node-a")
                })
                .await?;
            assert_eq!(translated["key"], key, "{tag} · {}", change.action);
            assert!(!translated.to_string().contains("L-"));
            assert_eq!(translated["summary"], plan.summary.render(language));
            if tag != "en" {
                assert_ne!(translated["summary"], original["summary"]);
            }
            for identity in [
                "before",
                "after",
                "default",
                "key",
                "labels",
                "warnings_labels",
                "overlap_labels",
                "affected_labels",
            ] {
                assert_eq!(translated[identity], original[identity]);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn public_network_diagnostic_for_rejected_values_preserves_reason_and_scope() -> Result<()> {
    for (error, key) in [
        (
            ufw::network("private-marker").unwrap_err(),
            "server.gateway.cidr",
        ),
        (
            ufw::network("192.0.2.1/not-a-prefix").unwrap_err(),
            "server.gateway.prefix",
        ),
        (
            ranges("private-marker").unwrap_err(),
            "server.gateway.range",
        ),
        (
            rollback_rules(
                "unrecognized table",
                "different contents",
                "other contents",
                0,
            )
            .unwrap_err(),
            "server.port.unsafe",
        ),
    ] {
        let response = crate::problem::executor_reply(&error);
        assert_eq!(response["presentation"]["key"], key);
        assert!(!response.to_string().contains("private-marker"));
        let returned = crate::problem::from_executor(&response).unwrap();
        for tag in ["en", "ru", "de"] {
            let locale = crate::language::resolve("panel", tag);
            let visible = locale.scope(async { returned.to_string() }).await;
            assert_eq!(visible, Msg(key).presentation().render(locale));
            assert!(!visible.contains("L-"));
        }
    }
    Ok(())
}
