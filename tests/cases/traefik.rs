use super::*;
use crate::broker::program;
use axum::{
    Router,
    extract::Request,
    http::{Method, StatusCode, header},
};
use std::net::UdpSocket;
use tokio::net::TcpListener as Listener;

fn route(host: &str, addr: &str) -> Route {
    Route {
        host: host.into(),
        target: addr.into(),
        instance: "site:prod".into(),
        enabled: true,
        external: false,
        tcp: false,
        binding_port: None,
        editor: None,
        paths: BTreeMap::new(),
        redirect_to: None,
    }
}

fn table(items: &[Route]) -> Routes {
    items.iter().cloned().map(|r| (r.host.clone(), r)).collect()
}

fn profile(dir: &Path) -> Settings {
    Settings {
        dashboard: false,
        dir: dir.into(),
        preview: false,
        ip: Some(Ipv4Addr::LOCALHOST.into()),
        ports: (80, 443),
        bridge: SocketAddr::from((Ipv4Addr::LOCALHOST, bridge::PORT)),
        secret: random_token(32),
        probe: random_token(32),
    }
}

#[test]
fn same_sni_returns_only_to_the_chosen_private_website_and_keeps_its_certificate() -> Result<()> {
    use crate::node_routes::{Kind, tests::example};
    let temp = tempfile::tempdir()?;
    let params = profile(temp.path());
    let host = "return.example.org";
    let mut site = route(host, "172.18.0.2:8080");
    site.instance = "shop:prod".into();
    let mut reality = example(Kind::Reality, host, "", 9443, 0);
    reality.editor.as_mut().unwrap().shadow = site.instance.clone();
    assert!(reality.editor.as_ref().unwrap().app_only());
    let mut entries = table(&[site]);
    entries.insert(reality.instance.clone(), reality.clone());
    let cfg = Config::render(&entries, &Certificates::new(), &params)?;
    assert_eq!(
        cfg.startup["entryPoints"]["origin31001"]["address"],
        "172.17.0.1:31001"
    );
    assert_eq!(
        cfg.rules["http"]["middlewares"]["origin31001"]["ipAllowList"]["sourceRange"],
        json!(["172.20.0.4/32"])
    );
    assert_eq!(
        cfg.rules["tls"]["options"]["origin"]["minVersion"],
        "VersionTLS13"
    );
    assert!(
        cfg.rules["tls"]["options"]["origin"]["alpnProtocols"]
            .as_array()
            .unwrap()
            .contains(&json!("h2"))
    );
    let public = cfg.rules["tcp"]["routers"].as_object().unwrap();
    assert_eq!(public.len(), 1);
    let passthrough = public.values().next().unwrap();
    assert_eq!(passthrough["rule"], format!("HostSNI(`{host}`)"));
    assert_eq!(passthrough["tls"]["passthrough"], true);
    let web = cfg.rules["http"]["routers"].as_object().unwrap();
    assert!(web.values().all(|r| r["entryPoints"] != json!(["secure"])));
    let internal = web
        .values()
        .find(|r| r["entryPoints"] == json!(["origin31001"]))
        .unwrap();
    assert_eq!(
        internal["tls"],
        json!({"certResolver":"arivo","options":"origin"})
    );
    assert_eq!(internal["middlewares"][0], "origin31001");
    assert_eq!(internal["rule"], format!("Host(`{host}`)"));
    assert!(cfg.rules.to_string().contains("http://127.0.0.1:9090"));
    assert!(!cfg.rules.to_string().contains("172.18.0.2:8080"));
    entries.get_mut(&reality.instance).unwrap().enabled = false;
    entries
        .get_mut(&reality.instance)
        .unwrap()
        .editor
        .as_mut()
        .unwrap()
        .spec
        .enabled = false;
    let restored = Config::render(&entries, &Certificates::new(), &params)?;
    assert!(restored.rules.to_string().contains("172.18.0.2:8080"));
    assert!(restored.rules.get("tcp").is_none());
    Ok(())
}

#[test]
fn stopped_http_destination_keeps_its_private_path_until_explicit_disable() -> Result<()> {
    use crate::node_routes::{Kind, tests::example};
    let temp = tempfile::tempdir()?;
    let params = profile(temp.path());
    let host = "website.example.org";
    let site = route(host, "172.18.0.2:8080");
    let mut custom = example(Kind::Http, host, "/private", 8181, 0);
    custom.enabled = false;
    let key = router_name(&custom, "secure", "/private");
    let mut entries = table(&[site]);
    entries.insert(custom.instance.clone(), custom.clone());
    let blocked = Config::render(&entries, &Certificates::new(), &params)?;
    let http = &blocked.rules["http"];
    assert_eq!(http["routers"][&key]["service"], "noop@internal");
    assert_eq!(http["routers"][&key]["priority"], 9);
    assert!(!http["services"].to_string().contains("8181"));
    assert!(http["services"].to_string().contains("8080"));
    entries
        .get_mut(&custom.instance)
        .unwrap()
        .editor
        .as_mut()
        .unwrap()
        .spec
        .enabled = false;
    let released = Config::render(&entries, &Certificates::new(), &params)?;
    assert!(released.rules["http"]["routers"].get(&key).is_none());
    Ok(())
}

#[test]
fn stopped_compose_child_never_falls_through_to_an_editor_parent() -> Result<()> {
    use crate::node_routes::{Kind, tests::example};
    let temp = tempfile::tempdir()?;
    let params = profile(temp.path());
    let host = "website.example.org";
    let child = "/api/private";
    let mut site = route(host, "");
    site.enabled = false;
    site.paths.insert(child.into(), String::new());
    let key = router_name(&site, "secure", child);
    let custom = example(Kind::Http, host, "/api", 8181, 0);
    let parent = router_name(&custom, "secure", "/api");
    let mut entries = table(&[site.clone()]);
    entries.insert(custom.instance.clone(), custom.clone());
    let paused = Config::render(&entries, &Certificates::new(), &params)?;
    let routers = &paused.rules["http"]["routers"];
    assert_eq!(routers[&key]["service"], "noop@internal");
    assert_eq!(routers[&key]["priority"], child.len() + 1);
    assert_eq!(routers[&parent]["priority"], 5);
    assert!(routers[&parent]["service"].is_string());
    assert_ne!(routers[&parent]["service"], "noop@internal");
    assert!(routers[&key]["middlewares"].is_null());
    let current = entries.get_mut(host).unwrap();
    current.enabled = true;
    current.target = "172.18.0.2:8080".into();
    current.paths.insert(child.into(), "172.18.0.3:8080".into());
    let active = Config::render(&entries, &Certificates::new(), &params)?;
    assert_eq!(
        active.rules["http"]["services"][&key]["loadBalancer"]["servers"][0]["url"],
        "http://172.18.0.3:8080"
    );
    entries.remove(host);
    let removed = Config::render(&entries, &Certificates::new(), &params)?;
    assert!(removed.rules["http"]["routers"].get(&key).is_none());
    entries.insert(format!("~{host}"), site);
    let parked = Config::render(&entries, &Certificates::new(), &params)?;
    assert!(parked.rules["http"]["routers"].get(&key).is_none());
    Ok(())
}

#[test]
fn dashboard_alias_requires_confirmed_local_panel_and_never_redirects_to_a_prior_domain()
-> Result<()> {
    use crate::node_routes::{Kind, panel_changed, tests::example};
    let temp = tempfile::tempdir()?;
    let mut params = profile(temp.path());
    let mut panel = route("panel.example.org", "127.0.0.1:8731");
    panel.instance = "@panel".into();
    let alias = example(Kind::Dashboard, "dash.example.org", "", 0, 0);
    assert!(!alias.editor.as_ref().unwrap().app_only());
    let mut entries = table(std::slice::from_ref(&panel));
    entries.insert(alias.instance.clone(), alias.clone());
    let render =
        |entries: &Routes, params: &Settings| Config::render(entries, &Certificates::new(), params);
    assert!(
        !render(&entries, &params)?
            .rules
            .to_string()
            .contains("traefik-dashboard")
    );
    params.dashboard = true;
    let rule_id = &alias.editor.as_ref().unwrap().id;
    let destination = format!("https://panel.example.org/#traefik-dashboard/local/{rule_id}");
    panel_changed(&mut entries, Some(&panel.host));
    let live = render(&entries, &params)?;
    let http = &live.rules["http"];
    let redirect = format!("route-{rule_id}");
    let service = format!("panel-{redirect}");
    assert_eq!(
        http["middlewares"][&redirect]["redirectRegex"]["replacement"],
        destination
    );
    assert!(!live.rules.to_string().contains("query"));
    for entry in ["web", "secure"] {
        let link = &http["routers"][router_name(&alias, entry, "")];
        assert_eq!(link["entryPoints"], json!([entry]));
        assert_eq!(link["middlewares"], json!([redirect]));
        assert_eq!(link["service"], "noop@internal");
        assert_eq!(link["priority"], 1);
        assert_eq!(
            link["rule"],
            "Host(`dash.example.org`) && (Method(`GET`) || Method(`HEAD`))"
        );
    }
    let endpoint = &http["services"][&service]["loadBalancer"];
    assert_eq!(
        endpoint["servers"],
        json!([{"url":"http://127.0.0.1:8731"}])
    );
    assert_eq!(endpoint["passHostHeader"], true);
    let bound = http["routers"]
        .as_object()
        .unwrap()
        .values()
        .filter(|router| router["service"] == service)
        .collect::<Vec<_>>();
    assert_eq!(bound.len(), 3);
    for (method, path) in [
        ("POST", "traefik-view"),
        ("POST", "traefik-read"),
        ("GET", "traefik-frame"),
    ] {
        let router = &http["routers"][format!("{service}-{path}")];
        assert_eq!(router["entryPoints"], json!(["secure"]));
        assert_eq!(router["priority"], 2);
        assert!(router["tls"].is_object());
        assert_eq!(
            router["rule"],
            format!("Host(`dash.example.org`) && Method(`{method}`) && Path(`/{path}`)")
        );
        let read = path == "traefik-read";
        assert_eq!(
            router["middlewares"],
            if read {
                json!(["authenticate", "cookies", "dashboard-read"])
            } else {
                json!(["dashboard-public"])
            }
        );
        let middleware = if read {
            "dashboard-read"
        } else {
            "dashboard-public"
        };
        let strip = &http["middlewares"][middleware]["headers"]["customRequestHeaders"];
        for key in [
            "Authorization",
            "X-Arivo-Bridge",
            "X-Arivo-Action",
            "X-Arivo-Probe",
        ] {
            assert_eq!(strip[key], "");
        }
        assert_eq!(strip.get("Cookie"), (!read).then_some(json!("")).as_ref());
        for key in ["Origin", "Sec-Fetch-Site", "X-Arivo-View"] {
            assert!(strip.get(key).is_none());
        }
    }
    for case in [
        "missing",
        "external",
        "off",
        "other",
        "ipv6",
        "api",
        "bridge",
        "paused",
        "noncanonical",
    ] {
        let mut copy = entries.clone();
        let route = copy.get_mut(&panel.host).unwrap();
        match case {
            "missing" => {
                copy.remove(&panel.host);
            }
            "external" => route.external = true,
            "off" => route.enabled = false,
            "other" => route.target = "127.0.0.2:8731".into(),
            "ipv6" => route.target = "[::1]:8731".into(),
            "api" => route.target = format!("127.0.0.1:{API_PORT}"),
            "bridge" => route.target = format!("127.0.0.1:{}", bridge::PORT),
            "paused" => copy.get_mut(&alias.instance).unwrap().enabled = false,
            _ => {
                let mut changed = copy.remove(&alias.instance).unwrap();
                let id = uuid::Uuid::new_v4().simple().to_string();
                changed.instance = format!("@node:{id}");
                changed.editor.as_mut().unwrap().id = id;
                copy.insert(changed.instance.clone(), changed);
            }
        }
        let body = render(&copy, &params)?.rules.to_string();
        assert!(
            !body.contains("dash.example.org")
                && !body.contains("traefik-read")
                && !body.contains("traefik-dashboard/"),
            "{case}"
        );
    }
    for next in [None, Some(&"new.example.org".into())] {
        let mut copy = entries.clone();
        panel_changed(&mut copy, next);
        let saved = &copy[&alias.instance];
        assert!(!saved.enabled && !saved.editor.as_ref().unwrap().spec.enabled);
        assert!(
            !render(&copy, &params)?
                .rules
                .to_string()
                .contains(&destination)
        );
    }
    entries
        .get_mut(&alias.instance)
        .unwrap()
        .editor
        .as_mut()
        .unwrap()
        .node = uuid::Uuid::new_v4().simple().to_string();
    assert!(render(&entries, &params).is_err());
    Ok(())
}

#[tokio::test]
async fn refuses_unowned_services_and_missing_candidate_inputs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let missing = temp.path().join("missing");
    let runtime = candidate_unit::runtime();
    assert!(
        candidate_unit::run(&runtime, &missing, "config", &[PROXY], async { Ok(()) })
            .await
            .is_err()
    );
    assert!(!runtime.exists());
    if !crate::install::root() && !owned_unit() {
        assert!(check_guards().await.is_err());
        assert!(verify().await.is_err());
        assert!(resume().await.is_err());
        assert!(retry().await.is_err());
        check_removal()?;
    }
    let mut routes = Routes::new();
    routes.insert(
        "stopped.test".into(),
        Route {
            enabled: false,
            ..route("stopped.test", "127.0.0.1:8080")
        },
    );
    candidate(temp.path(), &routes, &Certificates::new()).await?;
    Ok(())
}

fn tls(dir: &Path, names: &[&str]) -> Result<Certificates> {
    let pair = rcgen::generate_simple_self_signed(
        names.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
    )?;
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    fs::write(&cert, pair.cert.pem())?;
    fs::write(&key, pair.signing_key.serialize_pem())?;
    Ok(names
        .iter()
        .map(|n| (n.to_string(), (cert.clone(), key.clone())))
        .collect())
}

#[test]
fn guarded_service_requires_the_exact_loaded_unit() -> Result<()> {
    let active = format!(
        "Id={SERVICE}\nLoadState=loaded\nActiveState=active\nFragmentPath={UNIT}\nDropInPaths=\nNeedDaemonReload=no\n"
    );
    assert!(system::checked_state(&active, UNIT, true)?);
    for changed in [
        active.replace("=no", "=yes"),
        active.replace("NeedDaemonReload=no", ""),
        active.replace(UNIT, "/run/other.service"),
        active.replace("DropInPaths=", "DropInPaths=/etc/foreign.conf"),
        active.replace("Id=arivo-", "Id=other-"),
    ] {
        assert!(system::checked_state(&changed, UNIT, true).is_err());
    }
    let missing = format!("Id={SERVICE}\nLoadState=not-found\n");
    assert!(!system::checked_state(&missing, UNIT, false)?);
    assert!(system::checked_state(&missing, UNIT, true).is_err());
    Ok(())
}

#[tokio::test]
async fn boot_guard_is_reversible_and_never_adopts_an_unknown_service() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join(SERVICE);
    write_atomic(&path, system::SERVICE, 0o644)?;
    let ok = || async { Ok(()) };
    system::replace_guard(&path, true, ok).await?;
    let guarded = fs::read_to_string(&path)?;
    assert!(guarded.contains("ExecStartPre=+/usr/local/lib/arivo/bridge check-route-guards\n"));
    // A daemon-reload failure after publishing the plain unit must put
    // back exactly the protected variant before the old routes return.
    let calls = std::cell::Cell::new(0);
    let fail = || async {
        calls.set(calls.get() + 1);
        ensure!(calls.get() != 1, "simulated daemon reload failure");
        Ok(())
    };
    assert!(system::replace_guard(&path, false, fail).await.is_err());
    assert_eq!(calls.get(), 2);
    assert_eq!(fs::read_to_string(&path)?, guarded);
    system::replace_guard(&path, false, ok).await?;
    assert_eq!(fs::read_to_string(&path)?, system::SERVICE);
    let altered = || async {
        write_atomic(&path, "other unit", 0o644)?;
        Ok(())
    };
    assert!(system::replace_guard(&path, true, altered).await.is_err());
    assert!(system::replace_guard(&path, false, ok).await.is_err());
    assert_eq!(fs::read_to_string(&path)?, "other unit");
    Ok(())
}

#[test]
fn log_migration_waits_for_confirmed_capture_change_or_required_restart() -> Result<()> {
    let mut desired = json!({"entryPoints":{"web":{"address":":80"}}});
    crate::requests::proxy::traefik(&mut desired, false);
    let mut old = desired.clone();
    let fields = old["accessLog"]["fields"]["names"].as_object_mut().unwrap();
    fields.remove("RouterName");
    fields.remove("entryPointName");
    fields.insert("RequestPort".into(), json!("keep"));
    fields.insert("RequestScheme".into(), json!("keep"));
    let snapshot = Snapshot {
        startup: Some(serde_json::to_vec(&old)?),
        rules: None,
    };
    let mut same = desired.clone();
    snapshot.defer_log_migration(&mut same);
    assert_eq!(same, old);
    let mut disabled = desired.clone();
    disabled.as_object_mut().unwrap().remove("accessLog");
    snapshot.defer_log_migration(&mut disabled);
    assert!(disabled.get("accessLog").is_none());
    let off = Snapshot {
        startup: Some(serde_json::to_vec(&disabled)?),
        rules: None,
    };
    let mut reenabled = desired.clone();
    off.defer_log_migration(&mut reenabled);
    assert_eq!(reenabled, desired);
    let mut restart = desired.clone();
    restart["entryPoints"]["web"]["address"] = json!(":8080");
    snapshot.defer_log_migration(&mut restart);
    assert_eq!(restart["accessLog"], desired["accessLog"]);
    let mut with_client = desired.clone();
    crate::requests::proxy::traefik(&mut with_client, true);
    snapshot.defer_log_migration(&mut with_client);
    assert_eq!(
        with_client["accessLog"]["fields"]["names"]["RouterName"],
        "keep"
    );
    assert_eq!(
        with_client["accessLog"]["fields"]["headers"]["names"]["User-Agent"],
        "keep"
    );
    Ok(())
}

#[test]
fn tls_rules_load_without_delay_and_only_the_throttle_migration_can_defer_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = route("site.example.org", "127.0.0.1:8080");
    let config = Config::render(&table(&[app]), &Certificates::new(), &profile(dir.path()))?;
    assert_eq!(config.rules["tls"]["options"]["default"]["sniStrict"], true);
    assert_eq!(
        config.startup["providers"]["providersThrottleDuration"],
        "0s"
    );
    let mut old = config.startup.clone();
    old["providers"]["providersThrottleDuration"] = json!("100ms");
    let mut saved = Snapshot {
        startup: Some(serde_json::to_vec(&old)?),
        rules: None,
    };
    assert!(saved.only_throttle_changed(&config.startup));
    old["entryPoints"]["secure"]["address"] = json!(":8443");
    saved.startup = Some(serde_json::to_vec(&old)?);
    assert!(!saved.only_throttle_changed(&config.startup));
    saved.startup = Some(b"invalid".to_vec());
    assert!(!saved.only_throttle_changed(&config.startup));
    saved.startup = None;
    assert!(!saved.only_throttle_changed(&config.startup));
    Ok(())
}

#[test]
fn tcp_only_has_no_empty_http_maps_or_site_certificates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut params = profile(dir.path());
    params.ip = None;
    let tcp = Route {
        tcp: true,
        ..route("tcp.test", "127.0.0.1:8800")
    };
    let config = Config::render(&table(&[tcp]), &Certificates::new(), &params)?;
    let http = &config.rules["http"];
    assert!(http.get("middlewares").is_none());
    assert!(http.get("services").is_none());
    let routers = http["routers"].as_object().unwrap();
    assert_eq!(routers.len(), 1);
    assert_eq!(routers.values().next().unwrap()["service"], "api@internal");
    assert!(config.rules["tls"].get("certificates").is_none());
    assert_eq!(
        config.rules["tcp"]["routers"]["r0"]["tls"]["passthrough"],
        true
    );
    Ok(())
}

#[test]
fn active_sites_share_https_with_exact_sni_without_fallback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let params = profile(dir.path());
    let app = route("site.example.org", "172.20.0.3:8080");
    let tcp = Route {
        tcp: true,
        ..route("sni.example.org", "[::1]:8700")
    };
    let stopped = Route {
        enabled: false,
        ..route("stopped.example.org", "127.0.0.1:8082")
    };
    let external = Route {
        external: true,
        ..route("external.example.org", "127.0.0.1:8083")
    };
    let all = table(&[app.clone(), tcp.clone(), stopped, external]);
    let config = Config::render(&all, &Certificates::new(), &params)?;
    assert_eq!(
        config.startup["api"],
        json!({"dashboard":false,"insecure":false})
    );
    assert_eq!(
        config.startup["entryPoints"]["control"]["address"],
        "127.0.0.1:28732"
    );
    assert_eq!(
        config.startup["entryPoints"]["secure"]["http3"]["advertisedPort"],
        443
    );
    assert_eq!(
        config.startup["certificatesResolvers"]["arivo"]["acme"]["tlsChallenge"],
        json!({})
    );
    assert!(config.startup["providers"].get("docker").is_none());
    assert_eq!(config.rules["tcp"]["routers"].as_object().unwrap().len(), 1);
    let matcher = &config.rules["tcp"]["routers"]["r1"];
    assert_eq!(matcher["entryPoints"], json!(["secure"]));
    assert_eq!(matcher["rule"], "HostSNI(`sni.example.org`)");
    assert_eq!(matcher["tls"], json!({"passthrough":true}));
    assert_eq!(
        config.rules["tcp"]["services"]["r1"]["loadBalancer"]["servers"],
        json!([{"address":"[::1]:8700"}])
    );
    let http = &config.rules["http"]["routers"][router_name(&app, "secure", "")];
    assert_eq!(http["entryPoints"], matcher["entryPoints"]);
    assert_eq!(http["tls"]["certResolver"], "arivo");
    assert!(!config.rules["http"].to_string().contains("sni.example.org"));
    for absent in [
        "stopped.example.org",
        "external.example.org",
        "proxyProtocol",
    ] {
        assert!(!config.rules.to_string().contains(absent));
    }
    let only = Config::render(&table(&[tcp]), &Certificates::new(), &params)?;
    assert_eq!(only.startup, config.startup);
    assert!(!only.rules.to_string().contains("certResolver"));
    let ports = Config::render(
        &table(&[route(":18080", &app.target)]),
        &Certificates::new(),
        &params,
    )?;
    assert!(ports.startup["entryPoints"].get("secure").is_none());
    assert!(ports.startup.get("certificatesResolvers").is_none());
    assert_eq!(
        ports.startup["entryPoints"]["port18080"]["address"],
        ":18080"
    );
    assert_eq!(
        ports.rules["http"]["routers"][router_name(&route(":18080", &app.target), "port18080", "")]
            ["middlewares"],
        json!(["authenticate", "cookies", "strip"])
    );
    Ok(())
}

#[test]
fn malformed_targets_rules_and_keys_never_reach_the_provider() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let params = profile(dir.path());
    let render = |item: Route| Config::render(&table(&[item]), &Certificates::new(), &params);
    for invalid in [
        ":0",
        ":18080\n",
        ":018080",
        ":28731",
        ":28732",
        "site.invalid`) || Host(`x.org",
        "test.test",
    ] {
        assert!(render(route(invalid, "127.0.0.1:9001")).is_err());
    }
    let app = route("site.example.org", "127.0.0.1:9001");
    assert!(
        render(Route {
            paths: BTreeMap::from([("/api`)".into(), app.target.clone())]),
            ..app.clone()
        })
        .is_err()
    );
    assert!(
        render(Route {
            tcp: true,
            redirect_to: Some("other.example.org".into()),
            ..app.clone()
        })
        .is_err()
    );
    assert!(
        render(Route {
            tcp: true,
            host: "*".into(),
            ..app.clone()
        })
        .is_err()
    );
    assert!(
        render(Route {
            target: "127.0.0.1:80/api".into(),
            ..app.clone()
        })
        .is_err()
    );
    let primary = Route {
        instance: "other:prod".into(),
        ..route("other.example.org", "127.0.0.1:8000")
    };
    let alias = Route {
        redirect_to: Some(primary.host.clone()),
        ..app.clone()
    };
    assert!(Config::render(&table(&[alias, primary]), &Certificates::new(), &params).is_err());
    let certs = tls(dir.path(), &[&app.host])?;
    fs::write(
        dir.path().join("key.pem"),
        rcgen::KeyPair::generate()?.serialize_pem(),
    )?;
    assert!(Config::render(&table(&[app]), &certs, &params).is_err());
    Ok(())
}

#[test]
fn preview_is_loopback_only_and_does_not_issue_certificates() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut params = profile(dir.path());
    params.preview = true;
    let all = table(&[
        route("site.example.org", "127.0.0.1:8000"),
        route("local.test", "127.0.0.1:8010"),
        route(":18080", "127.0.0.1:8020"),
    ]);
    let certs = tls(dir.path(), &["local.test"])?;
    let config = Config::render(&all, &certs, &params)?;
    assert!(!config.startup.to_string().contains("acme"));
    assert!(!config.rules.to_string().contains("certResolver"));
    assert!(!config.rules.to_string().contains("PRIVATE KEY"));
    fs::create_dir(dir.path().join("tls"))?;
    config.assets(dir.path())?;
    assert_eq!(
        fs::read(
            config.rules["tls"]["certificates"][0]["keyFile"]
                .as_str()
                .unwrap()
        )?,
        fs::read(dir.path().join("key.pem"))?
    );
    let mut ports = std::collections::BTreeSet::new();
    for name in ["control", "secure", "web", "port18080"] {
        let addr = config.address(name)?;
        assert!(addr.ip().is_loopback() && addr.port() >= 1024);
        assert!(ports.insert(addr.port()));
    }
    assert!(UdpSocket::bind(config.address("secure")?).is_ok());
    Ok(())
}

#[test]
fn interrupted_first_start_restores_only_the_reviewed_files() -> Result<()> {
    for existing in [false, true] {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let startup = root.join("startup");
        let rules = root.join("rules");
        let old = Snapshot {
            startup: existing.then(|| b"original startup".to_vec()),
            rules: existing.then(|| b"original rules".to_vec()),
        };
        let encoded = StartBackup::encode(
            &old,
            b"candidate startup",
            b"candidate rules",
            existing,
            !existing,
        )?;
        let parse = || serde_json::from_slice::<StartBackup>(&encoded);
        assert_eq!(parse()?.guarded, existing);
        assert_eq!(parse()?.autostart, !existing);
        old.restore(&startup, &rules)?;
        write_atomic(&startup, b"candidate startup", 0o444)?;
        // A crash between the two replacements still has a known state.
        parse()?.check(&startup, &rules)?;
        write_atomic(&rules, b"external edit", 0o444)?;
        assert!(parse()?.restore(&startup, &rules).is_err());
        assert_eq!(fs::read(&startup)?, b"candidate startup");
        assert_eq!(fs::read(&rules)?, b"external edit");
        write_atomic(&rules, b"candidate rules", 0o444)?;
        for _ in 0..2 {
            parse()?.restore(&startup, &rules)?;
            assert_eq!(prior(startup.to_str().unwrap())?, old.startup);
            assert_eq!(prior(rules.to_str().unwrap())?, old.rules);
        }
    }
    Ok(())
}

#[test]
fn partial_or_stale_raw_data_cannot_confirm_a_reload() -> Result<()> {
    let desired = json!({"http":{
        "routers":{"site":{"entryPoints":["secure"],"service":"site","rule":"Host(`site.test`)","tls":{},"middlewares":["cookies"]}},
        "services":{"site":{"loadBalancer":{"servers":[{"url":"http://127.0.0.1:8100"}]}}},
        "middlewares":{"cookies":{"forwardAuth":{"address":"http://127.0.0.1:28731/check","authResponseHeaders":["Cookie"]}}}
    }});
    let mut raw = json!({});
    for (section, key) in [
        ("routers", "site"),
        ("services", "site"),
        ("middlewares", "cookies"),
    ] {
        let id = format!("{key}@file");
        raw[section][&id] = desired["http"][section][key].clone();
        raw[section][&id]["status"] = json!("enabled");
    }
    raw["routers"]["site@file"]["middlewares"] = json!(["cookies@file"]);
    accepted(&desired, &raw)?;
    let mut viewed = raw.clone();
    viewed["routers"]["site@file"]["tls"] = json!({"options":"default"});
    accepted(&desired, &viewed)?;
    let mut issued = desired.clone();
    issued["http"]["routers"]["site"]["tls"] = json!({"certResolver":"arivo"});
    assert!(accepted(&issued, &viewed).is_err());
    viewed["routers"]["site@file"]["tls"]["certResolver"] = json!("arivo");
    accepted(&issued, &viewed)?;
    assert!(accepted(&desired, &viewed).is_err());
    issued["http"]["routers"]["site"]["tls"]["options"] = json!("origin");
    assert!(accepted(&issued, &viewed).is_err());
    issued["http"]["routers"]["site"]["tls"] = Value::Null;
    assert!(accepted(&issued, &viewed).is_err());
    for (path, value) in [
        (
            "/services/site@file/loadBalancer/servers/0/url",
            json!("http://127.0.0.1:8101"),
        ),
        ("/routers/site@file/status", json!("disabled")),
        ("/routers/site@file/tls", Value::Null),
        ("/routers/site@file/tls", json!({"options":"foreign"})),
        (
            "/routers/site@file/tls",
            json!({"options":"default","domains":[]}),
        ),
        ("/routers/site@file/middlewares", json!([])),
        ("/routers/site@file/rule", json!("Host(`stale.test`)")),
        (
            "/middlewares/cookies@file/forwardAuth/authResponseHeaders",
            json!([]),
        ),
    ] {
        let mut bad = raw.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(accepted(&desired, &bad).is_err(), "{path}");
    }
    raw["tcpRouters"]["stale@file"] = json!({"status":"enabled"});
    assert!(accepted(&desired, &raw).is_err());
    Ok(())
}

async fn start(router: Router) -> Result<SocketAddr> {
    let socket = Listener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = socket.local_addr()?;
    tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    Ok(address)
}

fn backend(label: &'static str) -> Router {
    Router::new().fallback(move |req: Request| async move {
        if req.headers().contains_key("x-arivo-bridge")
            || req.headers().contains_key("x-arivo-action")
        {
            return "private header leaked".to_owned();
        }
        let cookies = req
            .headers()
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        format!("{label} {} {cookies}", req.uri())
    })
}

#[tokio::test]
async fn bridge_rejects_spoofed_headers_and_keeps_app_cookie_values() -> Result<()> {
    assert!(bridge::serve().await.is_err());
    let token = random_token(32);
    let addr = start(bridge::router(token.clone())).await?;
    let client = client()?;
    let url = format!("http://{addr}/cookies");
    assert_eq!(client.get(&url).send().await?.status(), 404);
    let res = client
        .get(url)
        .header("x-arivo-bridge", &token)
        .header("Cookie", "arivo_bada55=bad; own=123==")
        .header("Cookie", "  arivo_0f = hidden ; arivo_locale=ru; lang=en")
        .header("x-forwarded-uri", "/other")
        .send()
        .await?;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        res.headers()["cookie"],
        "own=123==; arivo_locale=ru; lang=en"
    );
    let url = format!("http://{addr}/home?q=1");
    assert_eq!(
        client
            .get(&url)
            .header("x-arivo-action", "redirect:demo.test")
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        client
            .get(&url)
            .header("x-arivo-bridge", &token)
            .header("x-arivo-action", "redirect:bad.test/x")
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    for (method, status) in [(Method::POST, 405), (Method::GET, 307), (Method::HEAD, 307)] {
        let res = client
            .request(method, &url)
            .header("x-arivo-bridge", &token)
            .header("x-arivo-action", "navigation:panel.test")
            .header("x-forwarded-method", "GET")
            .header("x-forwarded-host", "evil.test")
            .header("x-forwarded-uri", "//evil.test")
            .send()
            .await?;
        assert_eq!(res.status(), status);
        if status == 307 {
            assert_eq!(res.headers()["location"], "https://panel.test/home?q=1");
        }
    }
    Ok(())
}

// Construct the exact redirect-only records written by rc.2, independently
// of the new renderer. These fixtures contain only @panel and its Dashboard.
fn legacy_dashboard(all: &Routes, current: &Value) -> Result<Value> {
    let mut old = current.clone();
    let http = &mut old["http"];
    for route in all.values() {
        let Some(editor) = route.editor.as_deref() else {
            continue;
        };
        assert_eq!(editor.spec.kind, crate::node_routes::Kind::Dashboard);
        let name = format!("route-{}", editor.id);
        http["middlewares"][&name] = json!({"redirectRegex":{
            "regex":"^https?://.*$","replacement":format!("https://{}/#traefik-dashboard/local",editor.panel)}});
        for entry in ["web", "secure"] {
            http["routers"][router_name(route, entry, "")]
                .as_object_mut()
                .unwrap()
                .remove("priority");
        }
        for path in ["traefik-view", "traefik-frame", "traefik-read"] {
            http["routers"]
                .as_object_mut()
                .unwrap()
                .remove(&format!("panel-{name}-{path}"));
        }
        http["services"]
            .as_object_mut()
            .unwrap()
            .remove(&format!("panel-{name}"));
    }
    for key in [
        "authenticate",
        "cookies",
        "dashboard-public",
        "dashboard-read",
    ] {
        http["middlewares"].as_object_mut().unwrap().remove(key);
    }
    advance_generation(&mut old)?;
    Ok(old)
}

#[tokio::test]
async fn dashboard_generation_preserves_other_records_and_requires_confirmed_publication()
-> Result<()> {
    use crate::node_routes::{Kind, tests::example};
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut params = profile(root);
    params.dashboard = true;
    let token = root.join("bridge.token");
    let file = root.join("routes.yml");
    write_atomic(&token, &params.secret, 0o600)?;
    let mut panel = route("panel.example.org", "127.0.0.1:8731");
    panel.instance = "@panel".into();
    let mut all = table(&[panel]);
    for host in ["dash.example.org", "second.example.org"] {
        let alias = example(Kind::Dashboard, host, "", 0, 0);
        all.insert(alias.instance.clone(), alias);
    }
    let current = Config::render(&all, &Certificates::new(), &params)?.rules;
    let mut legacy = legacy_dashboard(&all, &current)?;
    legacy["http"]["middlewares"]["other"] = json!({"custom":"untouched"});
    let before = serde_json::to_vec(&legacy)?;
    let patch = |bytes: &[u8]| dashboard_patch(&all, bytes, &token, params.bridge);
    let candidate = patch(&before)?.unwrap();
    let upgraded: Value = serde_json::from_slice(&candidate)?;
    assert_eq!(
        upgraded["http"]["middlewares"]["other"],
        legacy["http"]["middlewares"]["other"]
    );
    for host in ["dash.example.org", "second.example.org"] {
        let route = all.values().find(|r| r.host == host).unwrap();
        let name = format!("route-{}", route.editor.as_deref().unwrap().id);
        assert_eq!(
            upgraded["http"]["middlewares"][&name],
            current["http"]["middlewares"][&name]
        );
        let read = format!("panel-{name}-traefik-read");
        assert_eq!(
            upgraded["http"]["routers"][&read],
            current["http"]["routers"][&read]
        );
    }
    assert!(patch(&candidate)?.is_none());
    for altered in ["foreign", "missing", "target", "collision"] {
        let mut bad = legacy.clone();
        let alias = all.values().find(|r| r.editor.is_some()).unwrap();
        let panel_id = router_name(&all["panel.example.org"], "secure", "");
        let key = router_name(alias, "secure", "");
        match altered {
            "foreign" => bad["http"]["routers"][&key]["rule"] = json!("unmanaged"),
            "missing" => {
                bad["http"]["routers"].as_object_mut().unwrap().remove(&key);
            }
            "target" => {
                bad["http"]["services"][panel_id]["loadBalancer"]["servers"][0]["url"] =
                    json!("http://127.0.0.1:9090")
            }
            _ => bad["http"]["middlewares"]["dashboard-read"] = json!({"unexpected":true}),
        }
        assert!(patch(&serde_json::to_vec(&bad)?).is_err(), "{altered}");
    }
    write_atomic(&file, &before, 0o444)?;
    let fail = async || {
        ensure!(dashboard_file(&file)? == before, DASHBOARD_REFRESH);
        Ok(())
    };
    assert!(
        publish_dashboard(&file, &before, &candidate, fail)
            .await
            .is_err()
    );
    assert_eq!(dashboard_file(&file)?, before);
    let edited = async || {
        if dashboard_file(&file)? == candidate {
            write_atomic(&file, b"admin", 0o444)?;
            bail!(DASHBOARD_REFRESH);
        }
        Ok(())
    };
    assert!(
        publish_dashboard(&file, &before, &candidate, edited)
            .await
            .is_err()
    );
    assert_eq!(dashboard_file(&file)?, b"admin");
    assert!(
        publish_dashboard(&file, &before, &candidate, async || Ok(()))
            .await
            .is_err()
    );
    assert_eq!(dashboard_file(&file)?, b"admin");
    write_atomic(&file, &before, 0o444)?;
    publish_dashboard(&file, &before, &candidate, async || Ok(())).await?;
    assert_eq!(dashboard_file(&file)?, candidate);
    Ok(())
}

// The black-box path needs the actual pinned executable, never systemd or root.
// ARIVO_TEST_TRAEFIK=/absolute/path/to/traefik cargo test traefik_live -- --ignored
#[tokio::test]
#[ignore = "requires local Traefik 3.8.3"]
async fn traefik_live_dashboard_alias() -> Result<()> {
    use crate::node_routes::{Kind, tests::example};
    let exe = std::env::var("ARIVO_TEST_TRAEFIK")?;
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    fs::create_dir(dir.join("rules"))?;
    fs::create_dir(dir.join("tls"))?;
    let mut params = profile(dir);
    params.preview = true;
    params.dashboard = true;
    params.bridge = start(bridge::router(params.secret.clone())).await?;
    let echo = Router::new().fallback(|req: Request| async move {
        let value = |field: &str| req.headers().get(field)
            .and_then(|v| v.to_str().ok()).unwrap_or_default();
        axum::Json(json!({
            "method":req.method().as_str(),"path":req.uri().path(),"host":value("host"),
            "forwarded":value("x-forwarded-host"),"scheme":value("x-forwarded-proto"),
            "cookie":value("cookie"),"authorization":value("authorization"),
            "bridge":value("x-arivo-bridge"),"action":value("x-arivo-action"),"probe":value("x-arivo-probe"),
            "origin":value("origin"),"source":value("sec-fetch-site"),"view":value("x-arivo-view")
        }))
    });
    let mut panel = route("panel.test", &start(echo).await?.to_string());
    panel.instance = "@panel".into();
    let mut alias = example(Kind::Dashboard, "dash.test", "", 0, 0);
    alias.editor.as_mut().unwrap().panel.clone_from(&panel.host);
    let destination = format!(
        "https://panel.test/#traefik-dashboard/local/{}",
        alias.editor.as_ref().unwrap().id
    );
    let mut all = table(&[panel]);
    all.insert(alias.instance.clone(), alias);
    let certs = tls(dir, &["panel.test", "dash.test"])?;
    let config = Config::render(&all, &certs, &params)?;
    let secure = config.address("secure")?;
    let web = config.address("web")?;
    config.assets(dir)?;
    let startup = dir.join("traefik.yml");
    let file = dir.join("rules/routes.yml");
    let before = serde_json::to_vec(&legacy_dashboard(&all, &config.rules)?)?;
    let token = dir.join("bridge.token");
    write_atomic(&token, &params.secret, 0o600)?;
    write_atomic(&startup, serde_json::to_vec(&config.startup)?, 0o600)?;
    write_atomic(&file, &before, 0o444)?;
    let mut process = program(&exe)
        .arg(format!("--configFile={}", startup.display()))
        .spawn()?;
    let pid = process.id();
    let check = async || {
        let expected = serde_json::from_slice(&dashboard_file(&file)?)?;
        wait_for(&expected, config.address("control")?, &params.probe).await
    };
    check().await?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .resolve("dash.test", secure)
        .redirect(reqwest::redirect::Policy::none())
        .add_root_certificate(reqwest::Certificate::from_pem(&fs::read(
            dir.join("cert.pem"),
        )?)?)
        .build()?;
    let request = |encrypted: bool, method: Method, path: &str| {
        let url = if encrypted {
            format!("https://dash.test:{}{path}", secure.port())
        } else {
            format!("http://{web}{path}")
        };
        http.request(method, url)
            .header("Host", "dash.test")
            .header("Origin", "https://dash.test")
            .header("Sec-Fetch-Site", "same-origin")
            .header("X-Arivo-View", "viewer")
            .header("Cookie", "arivo_ab=ignore; __Host-arivo-view-test=keep")
            .header("Authorization", "discard")
            .header("X-Arivo-Bridge", "discard")
            .header("X-Arivo-Probe", "discard")
            .header("X-Arivo-Action", "discard")
    };
    let old_destination = "https://panel.test/#traefik-dashboard/local";
    let original = request(true, Method::GET, "/").send().await?;
    assert_eq!(original.headers()["location"], old_destination);
    assert_eq!(
        request(true, Method::POST, "/traefik-read")
            .send()
            .await?
            .status(),
        404
    );
    // Visiting the router list changes the representation of implicit
    // TLS defaults in /api/rawdata, even before a new provider is loaded.
    let visit = async || -> Result<()> {
        let private = config.address("control")?;
        let rows: Value = http
            .get(format!(
                "http://{private}/api/http/routers?page=1&per_page=100"
            ))
            .header("X-Arivo-Probe", &params.probe)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert!(rows.as_array().unwrap().iter().any(|r| {
            r["tls"]["options"] == "default" && r["entryPoints"] == json!(["secure"])
        }));
        Ok(())
    };
    visit().await?;
    let next = dashboard_patch(&all, &before, &token, params.bridge)?.unwrap();
    publish_dashboard(&file, &before, &next, &check).await?;
    assert_eq!(pid, process.id());
    for encrypted in [false, true] {
        // Traefik preserves HEAD with a temporary method-preserving redirect.
        for (method, path, status) in [
            (Method::GET, "/", 302),
            (Method::HEAD, "/traefik-frame", 307),
            (Method::GET, "/api/rawdata?original=discard", 302),
        ] {
            let reply = request(encrypted, method, path).send().await?;
            assert_eq!(reply.status(), status);
            assert_eq!(reply.headers()["location"], destination);
        }
        for path in [
            "/api/rawdata",
            "/api/v1/auth/status",
            "/traefik-frame",
            "/traefik-read/other",
            "/traefik-view/",
        ] {
            assert_eq!(
                request(encrypted, Method::POST, path)
                    .send()
                    .await?
                    .status(),
                404
            );
        }
    }
    for path in ["/traefik-view", "/traefik-read"] {
        assert_eq!(
            request(false, Method::POST, path).send().await?.status(),
            404
        );
    }
    for (method, path) in [
        (Method::GET, "/traefik-frame"),
        (Method::POST, "/traefik-view"),
        (Method::POST, "/traefik-read"),
    ] {
        let response = request(true, method.clone(), path).send().await?;
        assert_eq!(response.status(), 200);
        let cookie = if path == "/traefik-read" {
            "__Host-arivo-view-test=keep"
        } else {
            ""
        };
        assert_eq!(
            response.json::<Value>().await?,
            json!({
                "method":method.as_str(),"path":path,"host":"dash.test","cookie":cookie,
                "forwarded":"dash.test","scheme":"https",
                "authorization":"","bridge":"","action":"","probe":"",
                "origin":"https://dash.test","source":"same-origin","view":"viewer"
            })
        );
    }
    // A previous-generation worker republishes the durable redirect-only
    // table on rollback. Confirm the live provider dropped all hosted reads.
    visit().await?;
    publish_dashboard(&file, &next, &before, &check).await?;
    assert_eq!(
        request(true, Method::GET, "/").send().await?.headers()["location"],
        old_destination
    );
    assert_eq!(
        request(true, Method::POST, "/traefik-read")
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(pid, process.id());
    process.kill().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires local Traefik 3.8.3"]
async fn traefik_live() -> Result<()> {
    let exe = std::env::var("ARIVO_TEST_TRAEFIK")?;
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let dynamic = dir.join("rules");
    fs::create_dir(&dynamic)?;
    fs::create_dir(dir.join("tls"))?;
    let mut params = profile(dir);
    params.preview = true;
    params.bridge = start(bridge::router(params.secret.clone())).await?;
    let mut app = route("app.test", &start(backend("app")).await?.to_string());
    app.paths
        .insert("/api".into(), start(backend("api")).await?.to_string());
    app.paths
        .insert("/api/v2".into(), start(backend("v2")).await?.to_string());
    let panel = Route {
        instance: "@panel".into(),
        ..route("panel.test", &start(backend("panel")).await?.to_string())
    };
    let alias = Route {
        host: "alias.test".into(),
        redirect_to: Some(panel.host.clone()),
        ..panel.clone()
    };
    let alias_app = Route {
        host: "web.test".into(),
        redirect_to: Some(app.host.clone()),
        ..app.clone()
    };
    let peer = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    peer.set_nonblocking(true)?;
    let tcp = Route {
        tcp: true,
        ..route("tcp.test", &peer.local_addr()?.to_string())
    };
    let peer_cert = rcgen::generate_simple_self_signed(vec!["tcp.test".into()])?;
    let peer_tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        peer_cert.cert.pem().into_bytes(),
        peer_cert.signing_key.serialize_pem().into_bytes(),
    )
    .await?;
    let tcp_server = tokio::spawn(
        axum_server::from_tcp_rustls(peer, peer_tls)?.serve(backend("opaque").into_make_service()),
    );
    let mut all = table(&[
        panel,
        alias,
        alias_app,
        tcp,
        Route {
            instance: "second:prod".into(),
            ..route(":18080", &app.target)
        },
        app,
    ]);
    let hosts = ["panel.test", "alias.test", "web.test", "app.test"];
    let certs = tls(dir, &hosts)?;
    let mut config = Config::render(&all, &certs, &params)?;
    let requests = dir.join("access.jsonl");
    crate::requests::proxy::traefik(&mut config.startup, true);
    config.startup["accessLog"]["filePath"] = json!(requests);
    let secure = config.address("secure")?;
    let private = config.address("control")?;
    config.assets(dir)?;
    let startup = dir.join("traefik.yml");
    let file = dynamic.join("routes.yml");
    write_atomic(&startup, serde_json::to_vec(&config.startup)?, 0o600)?;
    write_atomic(&file, serde_json::to_vec(&config.rules)?, 0o600)?;
    let log = dir.join("traefik.log");
    let capture = fs::File::create(&log)?;
    let mut process = program(&exe)
        .stdout(capture.try_clone()?)
        .stderr(capture)
        .arg(format!("--configFile={}", startup.display()))
        .spawn()?;
    let pid = process.id();
    config.confirm(&params.probe).await?;
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .add_root_certificate(reqwest::Certificate::from_pem(&fs::read(
            dir.join("cert.pem"),
        )?)?)
        .add_root_certificate(reqwest::Certificate::from_pem(
            peer_cert.cert.pem().as_bytes(),
        )?);
    for name in hosts.into_iter().chain(["tcp.test"]) {
        builder = builder.resolve(name, secure);
    }
    let http = builder.build()?;
    let url = |host: &str, path: &str| format!("https://{host}:{}{path}", secure.port());
    assert_eq!(
        http.get(format!("http://{private}/api/rawdata"))
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        http.get(format!("http://{private}/dashboard/"))
            .header("X-Arivo-Probe", &params.probe)
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        http.get(format!("http://{}/api/rawdata", config.address("web")?))
            .header("X-Arivo-Probe", &params.probe)
            .send()
            .await?
            .status(),
        404
    );

    for (path, name) in [
        ("/api", "api"),
        ("/apix", "app"),
        ("/api/v2?a=b&c=d", "v2"),
        ("/api/v2x", "api"),
    ] {
        let response = http
            .get(url("app.test", path))
            .header("User-Agent", "TelegramBot/1.3")
            .header("Cookie", "arivo_aabb=private; app=preserved")
            .header("X-Forwarded-Uri", "/apix")
            .header("X-Arivo-Bridge", "caller-value")
            .header("X-Arivo-Action", "redirect:bad.test")
            .send()
            .await?;
        assert!(response.headers().get("alt-svc").is_some());
        assert_eq!(
            response.text().await?,
            format!("{name} {path} app=preserved")
        );
    }
    let log_rows = fs::read_to_string(&requests)?;
    assert!(log_rows.contains("DownstreamStatus") && log_rows.contains("ClientAddr"));
    assert!(log_rows.contains("request_User-Agent") && log_rows.contains("TelegramBot/1.3"));
    for field in [
        "RequestPath",
        "Cookie",
        "Authorization",
        "a=b&c=d",
        "app=preserved",
    ] {
        assert!(!log_rows.contains(field), "{field}");
    }
    let direct = format!("http://{}/", config.address("port18080")?);
    assert_eq!(
        http.get(&direct)
            .header("Host", "panel.test:18080")
            .header("Cookie", "own=keep; arivo_ab=hidden")
            .send()
            .await?
            .text()
            .await?,
        "app / own=keep"
    );
    let access = fs::read_to_string(&requests)?;
    let event = access
        .lines()
        .filter_map(|row| crate::requests::proxy::parse(row, &all, false, &config.startup))
        .find(|e| e.port == Some(18080) && e.host == "panel.test")
        .context("Missing Traefik port request")?;
    assert_eq!(event.instance, "second:prod");
    // Reach the rollover boundary without generating thousands of requests.
    // The pinned Traefik process must release the original inode.
    use std::io::Write;
    let remaining = 1024 * 1024 - requests.metadata()?.len() as usize;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&requests)?
        .write_all(&vec![b'\n'; remaining])?;
    let stream = crate::requests::proxy::spool::Source {
        root: dir,
        all: &all,
        filter: None,
        config: &config.startup,
    };
    let rotated = stream
        .traefik(&requests, async |signal: bool| {
            let id = pid.unwrap();
            if !signal {
                return Ok(id);
            }
            assert!(
                std::process::Command::new("/usr/bin/kill")
                    .args(["-USR1", &id.to_string()])
                    .status()?
                    .success()
            );
            Ok(id)
        })
        .await?;
    assert_eq!(rotated["missing"], 0);
    assert!(
        rotated["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["instance"] == "second:prod")
    );
    assert!(!dir.join("access.previous").exists());
    assert!(requests.is_file());
    assert_eq!(process.id(), pid);
    assert_eq!(
        http.get(&direct)
            .header("Cookie", "arivo_ab=hidden")
            .send()
            .await?
            .text()
            .await?,
        "app / "
    );
    assert_eq!(
        http.get(url("panel.test", "/"))
            .header("X-Arivo-Bridge", "caller-value")
            .header("Cookie", "arivo_ab=keep")
            .send()
            .await?
            .text()
            .await?,
        "panel / arivo_ab=keep"
    );
    for (method, host, status, target) in [
        (Method::GET, "alias.test", 307, "panel.test"),
        (Method::HEAD, "alias.test", 307, "panel.test"),
        (Method::POST, "alias.test", 405, "panel.test"),
        (Method::POST, "web.test", 307, "app.test"),
    ] {
        let path = "/orig%20a?x=b%2Fc&z=2";
        let res = http
            .request(method, url(host, path))
            .header("X-Arivo-Action", "redirect:other.test")
            .header("X-Forwarded-Host", "other.test")
            .header("X-Forwarded-Method", "GET")
            .header("X-Forwarded-Uri", "//other.test")
            .send()
            .await?;
        assert_eq!(res.status(), status);
        if status == 307 {
            assert_eq!(res.headers()["location"], format!("https://{target}{path}"));
        }
    }
    assert_eq!(
        http.get(url("tcp.test", "/"))
            .header("Host", "panel.test")
            .send()
            .await?
            .text()
            .await?,
        "opaque / "
    );
    let old = config.rules;
    let saved = Snapshot {
        startup: Some(fs::read(&startup)?),
        rules: Some(fs::read(&file)?),
    };
    all.get_mut("app.test").unwrap().target = start(backend("moved")).await?.to_string();
    let changed = Config::render(&all, &certs, &params)?.rules;
    write_atomic(&file, serde_json::to_vec(&changed)?, 0o600)?;
    wait_for(&changed, private, &params.probe).await?;
    assert_eq!(
        http.get(url("app.test", "/")).send().await?.text().await?,
        "moved / "
    );
    assert_eq!(process.id(), pid);
    let mut bad = changed.clone();
    let invalid = router_name(&all["app.test"], "secure", "");
    bad["http"]["routers"][&invalid]["rule"] = json!("Host(");
    write_atomic(&file, serde_json::to_vec(&bad)?, 0o600)?;
    let mut rejected = false;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let raw: Value = http
            .get(format!("http://{private}/api/rawdata"))
            .header("X-Arivo-Probe", &params.probe)
            .send()
            .await?
            .json()
            .await?;
        if raw["routers"][format!("{invalid}@file")]["status"] == "disabled" {
            assert!(accepted(&bad, &raw).is_err());
            rejected = true;
            break;
        }
    }
    assert!(rejected);
    saved.restore(&startup, &file)?;
    wait_for(&old, private, &params.probe).await?;
    assert_eq!(
        http.get(url("app.test", "/")).send().await?.text().await?,
        "app / "
    );
    assert_eq!(process.id(), pid);
    // Removing the final panel domain must not invalidate the TCP rules.
    params.ip = None;
    all.retain(|_, r| r.tcp);
    let tcp_only = Config::render(&all, &certs, &params)?.rules;
    write_atomic(&file, serde_json::to_vec(&tcp_only)?, 0o600)?;
    wait_for(&tcp_only, private, &params.probe).await?;
    assert_eq!(
        http.get(url("tcp.test", "/")).send().await?.text().await?,
        "opaque / "
    );
    assert!(http.get(url("panel.test", "/")).send().await.is_err());
    assert_eq!(process.id(), pid);
    saved.restore(&startup, &file)?;
    wait_for(&old, private, &params.probe).await?;
    tcp_server.abort();
    let _ = tcp_server.await;
    assert!(
        http.get(url("tcp.test", "/"))
            .header("Host", "panel.test")
            .send()
            .await
            .is_err()
    );
    assert_eq!(
        http.get(url("app.test", "/")).send().await?.text().await?,
        "app / "
    );
    process.kill().await?;
    let text = fs::read_to_string(log)?;
    assert!(!text.contains(&params.secret) && !text.contains(&params.probe));
    assert!(!text.to_ascii_lowercase().contains("x-arivo-bridge"));
    Ok(())
}
