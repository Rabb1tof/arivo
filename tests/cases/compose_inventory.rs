use super::*;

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
        names(&model, service)?,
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
