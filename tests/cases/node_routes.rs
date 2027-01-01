use super::*;

pub(crate) fn example(kind: Kind, host: &str, path: &str, port: u16, listen: u16) -> Route {
    let id = Uuid::new_v4().to_string();
    let mut spec = Draft {
        kind,
        host: host.to_owned(),
        path: path.to_owned(),
        priority: 0,
        strip: false,
        redirect: String::new(),
        target: "app:shop:prod".into(),
        port,
        listen,
        landing: String::new(),
        enabled: true,
    };
    let mut origin = None;
    let mut panel = String::new();
    let mut node = String::new();
    let mut target = format!("172.20.0.4:{port}");
    if kind == Kind::Reality {
        spec.target = "app:vpn:prod".into();
        spec.landing = "shop:prod".into();
        origin = Some(Origin {
            address: "172.17.0.1:31001".parse().unwrap(),
            client: "172.20.0.4".parse().unwrap(),
            backend: "127.0.0.1:9090".into(),
            paths: Default::default(),
        });
    }
    if kind == Kind::Dashboard {
        spec.target.clear();
        target.clear();
        panel = "panel.example.org".into();
        node = "local".into();
    }
    Route {
        host: spec.address(),
        instance: format!("@node:{id}"),
        target,
        enabled: true,
        external: false,
        tcp: !matches!(kind, Kind::Http | Kind::Dashboard),
        binding_port: None,
        paths: Default::default(),
        redirect_to: None,
        editor: Some(Box::new(Rule {
            id,
            spec,
            panel,
            node,
            shadow: String::new(),
            source_identity: String::new(),
            landing_identity: String::new(),
            origin,
        })),
    }
}

fn table(items: &[&Route]) -> Table {
    items
        .iter()
        .map(|r| {
            (
                if r.editor.is_some() {
                    r.instance.clone()
                } else {
                    r.host.clone()
                },
                (*r).clone(),
            )
        })
        .collect()
}

#[test]
fn segment_specific_routes_cannot_override_the_panel_or_shadow_an_independent_path() -> Result<()> {
    let mut app = example(Kind::Http, "demo.test", "/", 8080, 0);
    app.editor = None;
    app.instance = "site:prod".into();
    app.paths.insert("/docs".into(), "172.20.0.9:8888".into());
    let mut custom = example(Kind::Http, "demo.test", "/docs/api", 8080, 0);
    validate(&table(&[&app, &custom]))?;
    let old = serde_json::to_value(&app)?;
    assert!(old.get("editor").is_none());
    assert_eq!(serde_json::from_value::<Route>(old)?, app);
    let sni = example(Kind::Sni, "demo.test", "", 8443, 0);
    assert!(validate(&table(&[&app, &sni])).is_err());
    assert!(validate(&table(&[&sni, &custom])).is_err());
    assert!(conflicts(&table(&[&custom]), "demo.test", "@panel").is_err());
    assert!(conflicts(&table(&[&sni]), "demo.test", "shop:prod").is_err());
    app.instance = "@panel".into();
    assert!(validate(&table(&[&app, &custom])).is_err());
    app.instance = "site:prod".into();
    custom.editor.as_mut().unwrap().spec.priority = 2;
    assert!(validate(&table(&[&app, &custom])).is_err());
    for path in [
        "/",
        "/docs",
        "//outside",
        "/one/../two",
        "/api/",
        "/x?",
        "/x#x",
        "/path%00",
    ] {
        custom.editor.as_mut().unwrap().spec.path = path.into();
        assert!(validate(&table(&[&app, &custom])).is_err(), "{path}");
    }
    let mut one = example(Kind::Http, "demo.test", "/api", 0, 0);
    let mut two = example(Kind::Http, "demo.test", "/next", 0, 0);
    for (r, redirect) in [(&mut one, "/next/x"), (&mut two, "/api")] {
        r.target.clear();
        let s = &mut r.editor.as_mut().unwrap().spec;
        s.target.clear();
        s.redirect = redirect.into();
    }
    assert!(validate(&table(&[&one, &two])).is_err());
    two.editor.as_mut().unwrap().spec.redirect = "/apix".into();
    validate(&table(&[&one, &two]))?;
    Ok(())
}

#[test]
fn receipt_survives_domain_rotation_without_accepting_other_payloads() -> Result<()> {
    let id = Uuid::new_v4();
    let mut payload = json!({"request_id":id,"change":{"op":"save","id":"a"},
        "revision":"original","plan":"first","context":{"domain":"first.example.org","node":"local","owner":true}});
    let fingerprint = |v: &Value| crate::node::Node::operation_hash("traefik-apply", v);
    let first = fingerprint(&payload)?;
    payload["context"]["domain"] = json!("second.example.org");
    assert_eq!(fingerprint(&payload)?, first);
    for (field, v) in [
        ("revision", json!("later")),
        ("plan", json!("second")),
        ("change", json!({"op":"delete","id":"a"})),
        ("context", json!({"owner":false,"node":"local"})),
    ] {
        let mut changed = payload.clone();
        changed[field] = v;
        assert_ne!(fingerprint(&changed)?, first);
    }
    Ok(())
}

#[tokio::test]
async fn discovery_reapplies_the_durable_table_after_interruption_and_clears_the_marker_only_on_success()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut r = example(Kind::Http, "old.test", "/", 8080, 0);
    r.editor = None;
    r.instance = "@panel".into();
    let before = table(&[&r]);
    fs::write(root.join("routes.json"), serde_json::to_vec(&before)?)?;
    fs::write(root.join("published"), b"interrupted")?;
    fs::write(root.join(routes::REFRESH), b"1")?;
    // The marker is also used after a dashboard restart is interrupted.
    // Recovery must keep the persisted per-node choice.
    fs::write(root.join("traefik-dashboard"), b"1")?;
    fs::write(root.join("blocked-proxy"), b"1")?;
    crate::runtime::lifecycle_tests::SANDBOX
        .scope(root.into(), async {
            assert!(routes::refresh(root).await.is_err());
            assert!(root.join(routes::REFRESH).exists());
            assert_eq!(routes::list(root)?, before);
            fs::remove_file(root.join("blocked-proxy"))?;
            routes::refresh(root).await?;
            assert_eq!(
                serde_json::from_slice::<Table>(&fs::read(root.join("published"))?)?,
                before
            );
            assert!(!root.join(routes::REFRESH).exists());
            assert!(crate::dashboard::enabled(root)?);
            Ok::<(), anyhow::Error>(())
        })
        .await
}

#[tokio::test]
async fn invalid_grant_storage_withdraws_only_the_external_destination() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut external = example(Kind::Http, "site.test", "/external", 9201, 0);
    external.editor.as_mut().unwrap().spec.target = format!("grant:{}", Uuid::new_v4());
    external.target = "127.0.0.1:29999".into();
    let mut redirect = example(Kind::Http, "site.test", "/before", 0, 0);
    let s = &mut redirect.editor.as_mut().unwrap().spec;
    s.redirect = "/after".into();
    s.target.clear();
    redirect.target.clear();
    let mut all = table(&[&external, &redirect]);
    validate(&all)?;
    crate::util::write_atomic(&root.join("route-grants.json"), b"{", 0o600)?;
    assert!(route_guard::load(root).is_err());
    refresh(root, &mut all, None).await;
    assert!(!all[&external.instance].enabled);
    assert_eq!(all[&redirect.instance], redirect);
    assert!(route_guard::load(root).is_err());
    Ok(())
}

#[test]
fn private_origin_never_loops_and_real_listener_ports_are_reserved_per_transport() -> Result<()> {
    let tcp = example(Kind::Tcp, "", "", 8080, 22501);
    let udp = example(Kind::Udp, "", "", 8080, 22501);
    validate(&table(&[&tcp, &udp]))?;
    let mut other = example(Kind::Udp, "", "", 8080, 22501);
    assert!(validate(&table(&[&udp, &other])).is_err());
    assert!(check_port(&table(&[&udp]), 22501, "tcp").is_ok());
    assert!(check_port(&table(&[&udp]), 22501, "udp").is_err());
    for p in [443, 80, 0, 8731, 28731, 28732, 29000, 31090] {
        other.host = format!(":{p}");
        other.editor.as_mut().unwrap().spec.listen = p;
        assert!(validate(&table(&[&other])).is_err());
    }
    let mut origin = example(Kind::Reality, "site.test", "", 9443, 0);
    validate(&table(&[&origin]))?;
    assert!(origin.terminates_tls());
    assert!(crate::bindings::belongs_to(&origin, "shop:prod"));
    assert!(crate::bindings::belongs_to(&origin, "vpn:prod"));
    assert!(!crate::bindings::belongs_to(&origin, "vpn:prod2"));
    for addr in [
        "127.0.0.1:443",
        "172.17.0.1:443",
        "0.0.0.0:31000",
        "172.20.0.4:31000",
        "192.0.2.1:31000",
    ] {
        origin
            .editor
            .as_mut()
            .unwrap()
            .origin
            .as_mut()
            .unwrap()
            .address = addr.parse()?;
        assert!(validate(&table(&[&origin])).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn managed_reality_uses_only_private_declared_client_ports_and_follows_owned_containers()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut ui = Deployment {
        config: serde_json::from_value(
            json!({"project":"vpn","instance":"prod","method":"compose","service":"app","template":"3x-ui",
            "port":2053,"ports":[{"host":9443,"target":9443,"protocol":"tcp","public":false}]}),
        )?,
        runtime: crate::deploy::Runtime {
            running: true,
            release: Uuid::new_v4().to_string(),
            ..Default::default()
        },
    };
    let mut site = Deployment {
        config: serde_json::from_value(
            json!({"project":"shop","instance":"prod","method":"docker","port":8080}),
        )?,
        runtime: crate::deploy::Runtime {
            running: true,
            release: Uuid::new_v4().to_string(),
            ..Default::default()
        },
    };
    for item in [&mut ui, &mut site] {
        let name = item.config.runtime();
        item.runtime.targets.push(format!("docker:{name}"));
        fs::create_dir_all(runtime::control_dir(root, item))?;
        runtime::save(root, item)?;
    }
    assert!(!live::available(&ui, "tcp", 2053));
    let relay = "127.0.0.1:29999";
    let passive = live::Resolution::Refresh(None);
    for kind in [Kind::Tcp, Kind::Udp, Kind::Sni, Kind::Reality] {
        assert!(passive.retains_socket(true, kind, relay, relay));
        assert!(!passive.retains_socket(false, kind, relay, relay));
        assert!(!passive.retains_socket(true, kind, "127.0.0.1:29998", relay));
        for mode in [
            live::Resolution::Review,
            live::Resolution::Confirm,
            live::Resolution::Refresh(Some(&site)),
        ] {
            assert!(!mode.retains_socket(true, kind, relay, relay));
        }
    }
    assert!(!passive.retains_socket(true, Kind::Http, relay, relay));
    assert!(!live::available(&ui, "tcp", 10443));
    assert!(live::available(&ui, "tcp", 9443));
    ui.config.ports[0].public = true;
    assert!(!live::available(&ui, "tcp", 9443));
    ui.config.ports[0].public = false;
    let script = format!(
        r#"set -eu
case "$*" in
 'network inspect bridge '*) echo 172.17.0.1 ;;
 *State.Pid*) echo '{}|100|'$(cat "$FIXTURE/ip");;
 *{}) echo '/{}|{}|app|true|'$(cat "$FIXTURE/ip");;
 *{}) echo '/{}|{}||true|'$(cat "$FIXTURE/site-ip");;
 *) exit 1;;
esac"#,
        ui.config.runtime(),
        ui.config.runtime(),
        ui.config.runtime(),
        ui.config.runtime(),
        site.config.runtime(),
        site.config.runtime(),
        site.config.runtime()
    );
    fs::write(root.join("docker.sh"), script)?;
    fs::write(root.join("ip"), "172.21.0.5")?;
    fs::write(root.join("site-ip"), "172.19.0.12")?;
    crate::runtime::lifecycle_tests::SANDBOX
        .scope(root.into(), async {
            let mut r = example(Kind::Reality, "same.example.org", "", 9443, 0);
            let rule = r.editor.as_deref_mut().unwrap();
            rule.origin = Some(live::reserve(root, &Table::new(), None, &rule.spec).await?);
            let address = rule.origin.as_ref().unwrap().address;
            live::resolve(root, &mut r, &Grants::new(), live::Resolution::Review).await?;
            assert_eq!(r.target, "172.21.0.5:9443");
            let mut rules = table(&[&r]);
            fs::write(root.join("ip"), "172.22.0.8")?;
            refresh(root, &mut rules, None).await;
            let r = &rules[&r.instance];
            assert_eq!(r.target, "172.22.0.8:9443");
            let origin = r.editor.as_deref().unwrap().origin.as_ref().unwrap();
            assert_eq!(origin.client.to_string(), "172.22.0.8");
            assert_eq!(origin.address, address);
            assert_eq!(origin.backend, "172.19.0.12:8080");
            let key = r.instance.clone();

            // A backup of the managed 3x-ui can finish while its website is
            // down. Only verified addresses may return after discovery.
            crate::containers::resolve_endpoints(&mut ui).await?;
            fs::write(root.join("routes.json"), serde_json::to_vec(&rules)?)?;
            routes::suspend_for_removal(root, &ui.config.id(), routes::apply).await?;
            site.runtime.running = false;
            runtime::save(root, &site)?;
            routes::resume_after_copy(root, &ui, rules.clone()).await?;
            let paused = routes::list(root)?;
            assert!(!paused[&key].enabled);
            assert_eq!(paused[&key].editor, rules[&key].editor);
            site.runtime.running = true;
            runtime::save(root, &site)?;
            routes::refresh(root).await?;
            assert_eq!(routes::list(root)?, rules);

            // A passive lookup alone cannot adopt a new website release.
            let mut next_site = site.clone();
            next_site.runtime.release = Uuid::new_v4().simple().to_string();
            fs::create_dir_all(runtime::control_dir(root, &next_site))?;
            runtime::save(root, &next_site)?;
            let mut stale = rules.clone();
            refresh(root, &mut stale, None).await;
            assert!(!stale[&key].enabled);

            // Publish the new website through the normal locked update
            // while Xray is stopped. Keep the route closed until it returns.
            runtime::save(root, &site)?;
            ui.runtime.running = false;
            runtime::save(root, &ui)?;
            fs::write(root.join("site-ip"), "172.19.0.55")?;
            fs::write(root.join("routes.json"), serde_json::to_vec(&rules)?)?;
            routes::update(root, &next_site, || runtime::save(root, &next_site)).await?;
            let mut resumed = routes::list(root)?;
            assert!(!resumed[&key].enabled);
            ui.runtime.running = true;
            runtime::save(root, &ui)?;
            refresh(root, &mut resumed, None).await;
            assert!(
                resumed[&key].enabled,
                "the approved website must follow its deploy while Xray is stopped"
            );
            let editor = resumed[&key].editor.as_ref().unwrap();
            assert_eq!(editor.landing_identity, next_site.runtime.release);
            let new_origin = editor.origin.as_ref().unwrap();
            assert_eq!(new_origin.backend, "172.19.0.55:8080");
            assert_eq!(new_origin.address, address);
            let mut rules = resumed;
            ui.runtime.release = Uuid::new_v4().to_string();
            fs::create_dir_all(runtime::control_dir(root, &ui))?;
            runtime::save(root, &ui)?;
            refresh(root, &mut rules, None).await;
            assert!(!rules[&key].enabled);
            assert!(
                live::verify_origin(root, rules[&key].editor.as_deref().unwrap())
                    .await
                    .is_err()
            );
            Ok::<(), anyhow::Error>(())
        })
        .await
}
