use super::*;

#[test]
fn review_distinguishes_volume_root_from_a_subpath_in_either_direction() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let bundle = Bundle {
        folder: bundle::Directory::fixture(tmp.path())?,
        model: json!({"volumes":{"store":{"name":"shop_pgdata","external":true}}}),
        dynamic: Default::default(),
    };
    let spec = json!({"volumes":[{"type":"volume","source":"store","target":"/data","volume":{}}]});
    let row = json!({"mounts":[{"Type":"volume","Name":"shop_pgdata","Destination":"/data","RW":true}],
        "host_mounts":[{"Type":"volume","Source":"shop_pgdata","Target":"/data","VolumeOptions":{}}]});
    let (active, declared, _) = storage(&bundle, &spec, &row)?;
    assert_eq!(active, declared);
    for (declared, mounted) in [
        (json!({"subpath":"other"}), json!({"Subpath":"other"})),
        (json!({"nocopy":true}), json!({"NoCopy":true})),
        (json!({"future":true}), json!({"Future":true})),
    ] {
        let mut changed = spec.clone();
        changed["volumes"][0]["volume"] = declared;
        assert!(storage(&bundle, &changed, &row).is_err());
        let mut other = row.clone();
        other["host_mounts"][0]["VolumeOptions"] = mounted;
        assert!(storage(&bundle, &spec, &other).is_err());
        assert!(storage(&bundle, &changed, &other).is_err());
    }

    std::fs::create_dir(tmp.path().join("files"))?;
    let mut bind = json!({"volumes":[{"type":"bind","source":"./files","target":"/files",
        "read_only":true,"bind":{"create_host_path":true}}]});
    let mut bound = json!({"host_mounts":null,"mounts":[{"Type":"bind","Source":tmp.path().join("files"),
        "Destination":"/files","RW":false,"Mode":"ro","Propagation":"rprivate"}]});
    let (active, declared, stamps) = storage(&bundle, &bind, &bound)?;
    assert_eq!(active, declared);
    assert_eq!(stamps.len(), 1);
    bound["mounts"][0]["Propagation"] = json!("rshared");
    assert!(storage(&bundle, &bind, &bound).is_err());
    bound["mounts"][0]["Propagation"] = json!("rprivate");
    bound["host_mounts"] = json!([{"Type":"bind","Target":"/files",
        "BindOptions":{"CreateMountpoint":true,"Propagation":"rprivate"}}]);
    assert!(storage(&bundle, &bind, &bound).is_ok());
    bound["host_mounts"][0]["BindOptions"]["NonRecursive"] = json!(true);
    assert!(storage(&bundle, &bind, &bound).is_err());
    bound["host_mounts"] = Value::Null;
    bind["volumes"][0]["bind"]["propagation"] = json!("rshared");
    assert!(storage(&bundle, &bind, &bound).is_err());
    Ok(())
}

#[test]
fn network_settings_must_match_even_before_the_first_link() {
    let name = json!("shop");
    let net = json!({
        "name":"shop_inside","driver":"bridge","internal":false,"attachable":false,
        "labels":{(PROJECT):name, "com.docker.compose.network":"inside","group":"apps"},
        "ipam":{"Driver":"default","Config":[{"Subnet":"192.0.2.0/24","Gateway":"192.0.2.1"}]}
    });
    let matches = |expected: Value| network_matches(&name, "inside", &expected, &net);
    assert!(matches(json!({"name":"shop_inside"})));
    assert!(matches(
        json!({"driver":"bridge","internal":false,"labels":{"group":"apps"}})
    ));
    assert!(
        !matches(json!({"internal":true})),
        "network isolation changed"
    );
    assert!(!matches(json!({"attachable":true})));
    assert!(!matches(json!({"driver":"overlay"})));
    assert!(!matches(json!({"labels":{"group":"other"}})));
    assert!(matches(
        json!({"ipam":{"config":[{"subnet":"192.0.2.0/24"}]}})
    ));
    assert!(!matches(
        json!({"ipam":{"config":[{"subnet":"198.51.100.0/24"}]}})
    ));
    assert!(!matches(
        json!({"ipam":{"config":[{"subnet":"192.0.2.0/24","gateway":"192.0.2.2"}]}})
    ));
    assert!(!matches(json!({"ipam":{"driver":"custom"}})));
    assert!(!matches(
        json!({"ipam":{"config":[{"subnet":"192.0.2.0/24","ip_range":"192.0.2.32/28"}]}})
    ));
    assert!(!matches(
        json!({"ipam":{"config":[{"subnet":"192.0.2.0/24","unknown":true}]}})
    ));
    assert!(!matches(json!({"ipam":{"options":{"address":"other"}}})));
    let mut other = net.clone();
    other["internal"] = json!(true);
    assert!(!network_matches(&name, "inside", &json!({}), &other));
    assert!(network_matches(
        &name,
        "inside",
        &json!({"internal":true}),
        &other
    ));
    other["labels"] = Value::Null;
    assert!(!network_matches(
        &name,
        "inside",
        &json!({"internal":true}),
        &other
    ));
    // Compose only references an external network, without claiming its settings.
    assert!(network_matches(
        &name,
        "inside",
        &json!({"external":true}),
        &other
    ));
}

#[test]
fn review_checks_the_configured_and_running_address_on_each_network() -> Result<()> {
    let model = json!({"networks":{"default":{"name":"shop_default"}}});
    let spec = json!({"networks":{"default":{"ipv4_address":"192.0.2.30"}}});
    let mut row = json!({"networks":{"shop_default":{"IPAddress":"192.0.2.31",
        "IPAMConfig":{"IPv4Address":"192.0.2.31"}}},"state":"running"});
    let dynamic = json!({"networks":{"default":null}});
    assert!(network_names(&model, &spec, &row).is_err());
    assert!(network_names(&model, &dynamic, &row).is_err());
    row["networks"]["shop_default"]["IPAMConfig"]["IPv4Address"] = json!("192.0.2.30");
    assert!(network_names(&model, &spec, &row).is_err());
    row["networks"]["shop_default"]["IPAddress"] = json!("192.0.2.30");
    assert_eq!(
        network_names(&model, &spec, &row)?,
        BTreeSet::from(["shop_default".into()])
    );
    row["networks"]["shop_default"]["IPAMConfig"] = Value::Null;
    assert!(network_names(&model, &spec, &row).is_err());
    assert!(network_names(&model, &dynamic, &row).is_ok());
    let mut other = spec.clone();
    other["networks"]["default"] = json!({"driver_opts":{"option":"value"}});
    assert!(network_names(&model, &other, &row).is_err());
    row["networks"]["shop_default"]["DriverOpts"] = json!({"option":"value"});
    assert!(network_names(&model, &dynamic, &row).is_err());
    Ok(())
}

#[test]
fn review_distinguishes_generated_names_and_offline_addresses_from_drift() -> Result<()> {
    let model = json!({"networks":{"inside":{"name":"existing","external":true}}});
    let mut spec = json!({"networks":{"inside":{"ipv6_address":"2001:db8::1"}}});
    let mut row = json!({"networks":{"existing":{"Aliases":["shop-api-1","api","aaaaaaaaaaaa"],
        "IPAMConfig":{"IPv6Address":"2001:0db8::1"},"GlobalIPv6Address":""}},
        "state":"exited","name":"/shop-api-1","id":"a".repeat(64),"config":{"Labels":{(SERVICE):"api"}}});
    assert!(network_names(&model, &spec, &row).is_ok());
    row["state"] = json!("running");
    assert!(network_names(&model, &spec, &row).is_err());
    row["networks"]["existing"]["GlobalIPv6Address"] = json!("2001:db8::2");
    assert!(network_names(&model, &spec, &row).is_err());
    row["networks"]["existing"]["GlobalIPv6Address"] = json!("2001:db8::1");
    assert!(network_names(&model, &spec, &row).is_ok());
    row["networks"]["existing"]["Aliases"] = json!(["api", "shop-api-1", "custom"]);
    assert!(network_names(&model, &spec, &row).is_err());
    spec["networks"]["inside"]["aliases"] = json!(["custom"]);
    assert!(network_names(&model, &spec, &row).is_ok());
    spec["networks"]["inside"]["aliases"] = json!(["other"]);
    assert!(network_names(&model, &spec, &row).is_err());
    Ok(())
}

#[test]
fn command_default_overrides_and_unnamed_values_are_never_equivalent_to_empty() -> Result<()> {
    let base = json!({"Cmd":["serve","default"],"Entrypoint":["init"],"Env":["MODE=fixture","FALLBACK=a=b"]});
    let spec = json!({"environment":{"MODE":""}});
    let mut actual = base.clone();
    assert!(command_matches(&base, &spec, &actual));
    assert!(!environment(&base, &spec, &actual)?.1);
    actual["Env"] = json!(["FALLBACK=a=b", "MODE="]);
    assert_eq!(
        environment(&base, &spec, &actual)?,
        (vec!["MODE".into()], true)
    );
    assert!(environment(&base, &json!({"environment":{"MODE":null}}), &actual).is_err());
    actual["Cmd"] = json!(["serve", "changed"]);
    assert!(!command_matches(&base, &spec, &actual));
    actual["Entrypoint"] = json!(["other"]);
    actual["Cmd"] = Value::Null;
    assert!(command_matches(
        &base,
        &json!({"entrypoint":["other"]}),
        &actual
    ));
    assert!(!image_name("https://user:token@private.test/repo:tag"));
    assert!(!image_name("owner:pass@example.org/image:latest"));
    assert!(image_name(&format!("shop/api@sha256:{}", "a".repeat(64))));
    Ok(())
}

#[test]
fn explicit_scale_does_not_hide_unrecognised_replica_and_physical_network_changes() -> Result<()> {
    let model = json!({"networks":{"inside":{"name":"shop_inside"}},"services":{"api":{"networks":{"inside":null}}}});
    let service = &model["services"]["api"];
    assert_eq!(
        network_names(&model, service, &json!({"networks":{"shop_inside":{}}}))?,
        BTreeSet::from(["shop_inside".into()])
    );
    let mut selection = Selection::default();
    let seen = BTreeMap::from([("api".into(), BTreeSet::from([1, 2]))]);
    let mut report = Report::default();
    replicas(&model, &selection, &seen, &mut report)?;
    assert_eq!(report.issues[0]["field"], "replicas");
    selection.source.replicas.insert("api".into(), 2);
    report.issues.clear();
    replicas(&model, &selection, &seen, &mut report)?;
    assert!(report.issues.is_empty());
    let unexpected = BTreeMap::from([("api".to_string(), BTreeSet::from([1, 3]))]);
    replicas(&model, &selection, &unexpected, &mut report)?;
    assert!(!report.issues.is_empty());
    let spec = json!({"ports":[{"host_ip":"127.0.0.1","target":8080,"protocol":"tcp","published":"8099"}]});
    let row = json!({"bindings":{"8080/tcp":[{"HostIp":"127.0.0.1","HostPort":"8099"}]},
        "config":{"ExposedPorts":{"8080/tcp":{},"9000/udp":{}}}});
    let base = json!({"ExposedPorts":{"9000/udp":{}}});
    let (a, b) = ports(&spec, &row, &base)?;
    assert_eq!(a, b);
    let mut declared = spec.clone();
    declared["expose"] = json!(["9000/udp", 8080]);
    let (a, b) = ports(&declared, &row, &Value::Null)?;
    assert_eq!(a, b);
    declared["expose"] = json!(["9000/tcp"]);
    let (a, b) = ports(&declared, &row, &base)?;
    assert_ne!(a, b);
    assert!(ports(&json!({"expose":["0"]}), &row, &base).is_err());
    let (a, b) = ports(
        &spec,
        &json!({"bindings":{"8080/udp":[{"HostIp":"","HostPort":"8099"}]}}),
        &base,
    )?;
    assert_ne!(a, b);
    Ok(())
}

#[test]
fn ownership_must_match_each_member_and_transient_states_are_blocked() -> Result<()> {
    let selector = Selection {
        project: "test".into(),
        ..Default::default()
    };
    let c = json!({"id":"a".repeat(64),"name":"/test-1","image":format!("sha256:{}","b".repeat(64)),
        "auto_remove":false,"privileged":false,"state":"exited","config":{"Image":"example:latest",
        "Labels":{(PROJECT):"test",(SERVICE):"safe","com.docker.compose.oneoff":"False"}}});
    source_labels(&c, &selector)?;
    for (flag, value) in [
        ("state", json!("restarting")),
        ("auto_remove", json!(true)),
        ("privileged", json!(true)),
    ] {
        let mut item = c.clone();
        item[flag] = value;
        assert!(source_labels(&item, &selector).is_err());
    }
    for key in [
        "io.arivo.instance",
        "io.arivo.panel.owner",
        "com.docker.swarm.service.id",
        PROJECT,
        "com.docker.compose.oneoff",
    ] {
        let mut item = c.clone();
        item["config"]["Labels"][key] = json!("other");
        assert!(source_labels(&item, &selector).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn external_compose_captions_are_separate_from_ports_commands_and_consent() {
    let literal = "127.0.0.1:8080 → 80/tcp";
    let ports = Line::join(
        [
            Port::Published(literal.into()).caption(),
            Port::Internal("443/tcp".into()).caption(),
        ],
        ", ",
    );
    let hidden = Line::from(Msg("server.compose.substitution"));
    let command =
        runtime::deploy_review::command(&json!(["npm", "start", "--password", "private-marker"]));
    let mut labels = json!({});
    ports.save(&mut labels, "ports");
    hidden.save(&mut labels, "networks");
    command.save(&mut labels, "command");
    let mut report = Report::default();
    report.members.push(
        json!({"id":"a".repeat(64),"service":"site","ports":[literal,"внутри 443/tcp"],
        "command":command.source,"networks":[hidden.source],"display_labels":labels}),
    );
    report.port_issue("site", ports, Port::Internal("443/tcp".into()).caption());
    let raw = json!({"token":"opaque","ready":false,"review":report});
    for (tag, inside, masked, dynamic) in [
        ("en", "internal", "arguments hidden", "substitution"),
        ("ru", "внутри", "аргументов скрыта", "подстановку"),
        ("de", "intern", "Argumente ausgeblendet", "Ersetzung"),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let mut view = raw.clone();
                runtime::deploy_review::present("compose-review", &mut view);
                let member = &view["review"]["members"][0];
                assert_eq!(member["ports"], raw["review"]["members"][0]["ports"]);
                assert_eq!(
                    member["display"]["ports"],
                    format!("{literal}, {inside} 443/tcp")
                );
                assert_eq!(
                    view["review"]["issues"][0]["display"]["proposed"],
                    format!("{inside} 443/tcp")
                );
                assert!(
                    member["display"]["command"]
                        .as_str()
                        .unwrap()
                        .contains(masked)
                );
                assert!(
                    member["display"]["networks"]
                        .as_str()
                        .unwrap()
                        .contains(dynamic)
                );
                assert_eq!(view["token"], "opaque");
                assert_eq!(view["ready"], false);
                assert!(!view.to_string().contains("private-marker"));
            })
            .await;
    }
}
