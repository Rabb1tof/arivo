use super::*;
use axum::{Router, extract::Request, response::IntoResponse, routing::get};

#[test]
fn dashboard_is_private_and_never_relaxes_the_rawdata_probe() -> Result<()> {
    let startup = json!({"api":{"insecure":false,"dashboard":false}});
    let rules = json!({"http":{"routers":{"control-probe":{"service":"api@internal"}}}});
    let probe = "s".repeat(43);
    let (mut conf, mut table) = (startup.clone(), rules.clone());
    configure(&mut conf, &mut table, &probe, false)?;
    assert_eq!((conf.clone(), table.clone()), (startup, rules.clone()));
    assert!(configure(&mut conf, &mut table, "bad", true).is_err());
    configure(&mut conf, &mut table, &probe, true)?;
    assert_eq!(conf["api"]["dashboard"], true);
    assert_eq!(conf["api"]["insecure"], false);
    assert_eq!(conf["api"]["debug"], false);
    assert_eq!(
        table["http"]["routers"]["control-probe"],
        rules["http"]["routers"]["control-probe"]
    );
    let router = &table["http"]["routers"]["arivo-dashboard"];
    assert_eq!(router["entryPoints"], json!(["control"]));
    assert_eq!(router["service"], "api@internal");
    let rule = field(router, "rule");
    assert!(rule.contains(&probe) && rule.contains(ASSET));
    assert!(!rule.contains("rawdata") && !rule.contains("support-dump"));
    Ok(())
}

#[tokio::test]
async fn choice_is_local_compare_and_set_and_never_starts_an_idle_gateway() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let root = a.path();
    let set = "traefik-dashboard-set";
    let read = "traefik-dashboard";
    let enable =
        json!({"request_id":uuid::Uuid::new_v4(),"enabled":true,"expected":false,"confirm":true});
    assert!(!enabled(root)?);
    for mode in ["caddy", "none"] {
        fs::write(root.join("gateway"), mode)?;
        assert!(dispatch(root, set, &enable).await.is_err());
    }
    fs::write(root.join("gateway"), "traefik")?;
    for key in ["request_id", "confirm", "enabled", "expected"] {
        let mut bad = enable.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(dispatch(root, set, &bad).await.is_err());
    }
    assert!(
        dispatch(root, read, &json!({"resource":"status"}))
            .await
            .is_err()
    );
    let mut additional = enable.clone();
    additional["token"] = json!("not-dispatched");
    assert!(
        write(additional, |_| async { panic!("unexpected write") })
            .await
            .is_err()
    );
    assert!(
        write(enable.clone(), |_| async {
            Ok(json!({"applied":true,"dashboard":false}))
        })
        .await
        .is_err()
    );
    let result = write(enable.clone(), |data| async move {
        dispatch(root, set, &data).await
    })
    .await?;
    assert_eq!(result["dashboard"], true);
    assert!(enabled(root)? && !enabled(b.path())?);
    assert!(dispatch(root, set, &enable).await.is_err());
    assert!(!root.join("routes.json").exists());
    assert!(!root.join(routes::REFRESH).exists());
    let disable =
        json!({"request_id":uuid::Uuid::new_v4(),"enabled":false,"expected":true,"confirm":true});
    assert_eq!(dispatch(root, set, &disable).await?["dashboard"], false);
    assert!(!enabled(root)?);
    fs::write(root.join(FLAG), "X")?;
    assert!(enabled(root).is_err());
    Ok(())
}

#[test]
fn dashboard_only_allows_the_pinned_webui_read_contract() -> Result<()> {
    for path in [
        "/api/overview",
        "/api/http/routers",
        "/api/tcp/middlewares/test@file",
        "/api/udp/services/test@file",
        "/api/entrypoints/secure",
        "/api/certificates",
        "/api/certificates/abc",
        "/api/version",
        "/api/http/routers?direction=asc&page=1&per_page=10&sortBy=entryPoints&status=enabled&search=app",
    ] {
        assert_eq!(view::endpoint(path)?, path);
    }
    assert_eq!(
        view::endpoint("/api/tcp/routers/example%40file")?,
        "/api/tcp/routers/example@file"
    );
    for path in [
        "http://localhost:8731",
        "//evil.test",
        "/api/http/routers/..",
        "/api/udp/middlewares",
        "/api/entrypoints/control",
        "/api/http/routers/control-xx@file",
        "/api/http/routers/challenge@file",
        "/api/http/services/bridge@file",
        "/api/rawdata",
        "/api/support-dump",
        "/debug/pprof",
        "/api/http/routers/%2f..",
        "/api/version?x=1",
        "/api/overview#secret",
        "/api/http/services?page=1&page=2",
        "/api/http/routers?per_page=1000000",
        "/api/http/routers?search=%0Asecret",
        "/api/http/routers?url=evil",
    ] {
        assert!(view::endpoint(path).is_err(), "{path}");
    }
    Ok(())
}

#[tokio::test]
async fn executor_binds_the_dashboard_to_one_live_local_rule_before_and_after_each_read()
-> Result<()> {
    use crate::node_routes::{Kind, tests::example};
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("gateway"), "traefik")?;
    fs::write(root.join(FLAG), "1")?;
    let panel = "panel.example.org";
    let host = "dash.example.org";
    let mut origin = example(Kind::Http, panel, "/", 8731, 0);
    origin.editor = None;
    origin.instance = "@panel".into();
    origin.target = "127.0.0.1:8731".into();
    let alias = example(Kind::Dashboard, host, "", 0, 0);
    let id = alias.editor.as_ref().unwrap().id.clone();
    let table = Table::from([
        (panel.to_string(), origin),
        (alias.instance.clone(), alias.clone()),
    ]);
    let save =
        |all: &Table| write_atomic(&root.join("routes.json"), serde_json::to_vec(all)?, 0o600);
    save(&table)?;
    let lookup = json!({"resource":"site","panel":panel,"id":id});
    let site = json!({"id":id,"panel":panel,"host":host});
    let status = json!({"resource":"status","site":site});
    let success = async |query: Query| {
        Ok(match query {
            Query::Status {} => json!({"dashboard":true}),
            Query::Chunk { part } => json!({"part":part}),
            Query::Api { path } => json!({"path":path}),
            Query::Script {} => panic!("only bounded reads are permitted"),
        })
    };
    assert_eq!(relay(root, &lookup, success).await?, json!({"host":host}));
    assert_eq!(
        relay(root, &status, success).await?,
        json!({"dashboard":true})
    );
    let chunk = json!({"resource":"chunk","part":1,"site":site});
    let api = json!({"resource":"api","path":"/api/version","site":site});
    assert_eq!(
        relay(root, &api, success).await?,
        json!({"path":"/api/version"})
    );
    assert_eq!(relay(root, &chunk, success).await?, json!({"part":1}));
    for marker in [b"1".as_slice(), b"dashboard"] {
        fs::write(root.join(routes::REFRESH), marker)?;
        let blocked = relay(root, &status, success).await.unwrap_err();
        assert_eq!(crate::problem::detail(&blocked).key, REFRESHING.0);
        let mut moved = status.clone();
        moved["site"]["host"] = json!("another.example.org");
        let denied = relay(root, &moved, success).await.unwrap_err();
        assert_eq!(crate::problem::detail(&denied).key, DISABLED.0);
        fs::remove_file(root.join(routes::REFRESH))?;
    }
    for private in [&lookup, &status, &api, &chunk] {
        assert!(
            read(private, |_| async {
                panic!("a browser cannot supply executor metadata")
            })
            .await
            .is_err()
        );
    }
    let refused = async |data: &Value| {
        assert!(
            relay(root, data, async |_| panic!("unexpected Traefik read"))
                .await
                .is_err()
        );
    };
    for (field, value) in [
        ("host", json!(panel)),
        ("host", json!("dash.example.org:443")),
        ("panel", json!("old.example.org")),
        ("id", json!(uuid::Uuid::new_v4())),
        ("id", json!(id.replace('-', ""))),
        ("extra", json!(true)),
    ] {
        let mut bad = status.clone();
        bad["site"][field] = value;
        refused(&bad).await;
    }
    for bad in [
        json!({"resource":"site","id":id,"panel":panel,"host":host}),
        json!({"resource":"site","id":id,"panel":panel,"site":site}),
        json!({"resource":"script","site":site}),
        json!({"resource":"status","site":null}),
        json!({"resource":"status","site":site,"headers":{}}),
    ] {
        refused(&bad).await;
    }
    for query in [&lookup, &status, &api, &chunk] {
        for case in [
            "deleted",
            "disabled",
            "moved",
            "retired",
            "external",
            "port",
            "stopped",
            "credential",
            "uncommitted",
        ] {
            let mut changed = table.clone();
            let mut mark = None;
            match case {
                "deleted" => {
                    changed.remove(&alias.instance);
                }
                "disabled" => changed.get_mut(&alias.instance).unwrap().enabled = false,
                "moved" => {
                    let r = changed.get_mut(&alias.instance).unwrap();
                    r.host = "other.example.org".into();
                    r.editor.as_mut().unwrap().spec.host.clone_from(&r.host);
                }
                "retired" => {
                    changed.remove(panel);
                }
                "external" => changed.get_mut(panel).unwrap().external = true,
                "port" => changed.get_mut(panel).unwrap().target = "127.0.0.1:9001".into(),
                "stopped" => mark = Some(FLAG),
                "credential" => mark = Some("kept-apps"),
                _ => mark = Some(routes::REFRESH),
            }
            let reply = relay(root, query, async |_| {
                if let Some(marker) = mark {
                    fs::write(root.join(marker), "0")?;
                }
                save(&changed)?;
                Ok(json!({"dashboard":true}))
            })
            .await;
            assert!(reply.is_err(), "{case}");
            if case != "port" && !(case == "moved" && query == &lookup) {
                refused(query).await;
            }
            if let Some(marker) = mark {
                fs::remove_file(root.join(marker))?;
            }
            fs::write(root.join(FLAG), "1")?;
            save(&table)?;
        }
    }
    Ok(())
}

#[test]
fn projected_resources_keep_status_without_internal_headers_or_addresses() -> Result<()> {
    let key = "private-secret";
    let demo = json!([
        {"name":"control-x@file","rule":key},
        {"name":"arivo-dashboard@file","rule":key},
        {"name":"challenge@file","rule":"Host(`127.0.0.1`) && PathPrefix(`/.well-known/`)"},
        {"name":"transfer-site@file","rule":key},
        {"name":"private@file","entryPoints":["control"],"rule":key},
        {"name":"auth@file","rule":"Header(`X-Arivo-Probe`,`private-secret`)"},
        {"name":"auth2@file","rule":"header(`authorization`,`private-secret`)"},
        {"name":"site@file","rule":"Host(`site.test`)","using":["secure"],"error":[key],
         "middlewares":["auth@file"],"tls":{"passthrough":true,"key":key},"status":"warning",
         "headers":{"customRequestHeaders":{"X-Arivo-Bridge":key}},"forwardAuth":{"address":key},
         "plugin":{"url":key},"privateKey":key,"usedBy":["app@file","control-x@file"],
         "loadBalancer":{"servers":[{"url":"http://172.18.0.2:8181"},{"url":"http://user:private-secret@host:8181"}]},
         "serverStatus":{"http://172.18.0.2:8181":"UP"}}
    ]);
    let path = "/api/http/routers?page=1";
    let safe = view::response(path, &demo, 2)?;
    assert_eq!(safe["data"].as_array().unwrap().len(), 1);
    assert_eq!(safe["data"][0]["usedBy"], json!(["app@file"]));
    assert_eq!(safe["data"][0]["status"], "warning");
    assert_eq!(safe["data"][0]["error"].as_array().unwrap().len(), 1);
    assert_eq!(safe["next"], 2);
    let raw = safe.to_string();
    assert!(raw.contains("site.test") && raw.contains(":8181") && raw.contains("UP"));
    assert!(!raw.contains(key) && !raw.contains("172.18") && !raw.contains("X-Arivo"));
    assert_eq!(view::response(path, &safe["data"], 2)?, safe);
    let cert = view::response(
        "/api/certificates",
        &json!([{"name":"a","privateKey":key,
        "commonName":"site.test","sans":["site.test"]}]),
        1,
    )?;
    assert!(!cert.to_string().contains(key));
    let ep = view::response(
        "/api/entrypoints",
        &json!([{"name":"control","address":"127.0.0.1:28732"},
        {"name":"secure","address":":443","auth":key}]),
        1,
    )?;
    assert_eq!(ep["data"], json!([{"name":"secure","address":":443"}]));
    let private = view::response(
        "/api/entrypoints/origin",
        &json!({"name":"origin","address":"172.18.0.2:8181"}),
        1,
    )?;
    assert!(private.to_string().contains(":8181") && !private.to_string().contains("172.18."));
    assert_eq!(
        view::response("/api/entrypoints/origin", &private["data"], 1)?,
        private
    );
    let summary = view::response(
        "/api/overview",
        &json!({"http":{"routers":{"total":3,"errors":1,
        "warnings":0,"other":key}},"providers":["file"],"features":{"accessLog":true,"other":key},
        "certificates":{"total":2,"warnings":1,"errors":0,"privateKey":key}}),
        1,
    )?;
    assert!(!summary.to_string().contains(key));
    assert_eq!(summary["data"]["http"]["routers"]["errors"], 1);
    assert_eq!(summary["data"]["certificates"]["total"], 2);
    assert!(view::response("/api/http/routers", &json!({"name":"wrong"}), 1).is_err());
    assert!(view::response("/api/version", &json!([]), 1).is_err());
    Ok(())
}

#[tokio::test]
async fn private_get_requests_are_bounded_and_never_relay_cookies_or_redirects() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let upstream = Router::new().fallback(get(|req: Request| async move {
        assert_eq!(req.headers()["x-arivo-probe"], "example-probe");
        assert!(
            req.headers().get("cookie").is_none() && req.headers().get("authorization").is_none()
        );
        match req.uri().path() {
            ASSET => {
                assert_eq!(req.headers()["range"], format!("bytes=0-{}", PART - 1));
                (
                    axum::http::StatusCode::PARTIAL_CONTENT,
                    [("content-range", format!("bytes 0-{}/{SIZE}", PART - 1))],
                    vec![1u8; PART],
                )
                    .into_response()
            }
            "/api/version" => {
                axum::Json(json!({"Version":"3.8.3","secret":"example-probe"})).into_response()
            }
            "/api/overview" => (
                [("content-type", "application/json")],
                vec![0u8; JSON_LIMIT + 1],
            )
                .into_response(),
            _ => axum::response::Redirect::temporary("/api/version").into_response(),
        }
    }));
    let job = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let client = traefik::client()?;
    let get = async |query| fetch(&client, port, "example-probe", query).await;
    let result = async {
        let version = get(Query::Api {
            path: "/api/version".into(),
        })
        .await?;
        assert_eq!(version["data"]["Version"], "3.8.3");
        assert!(!version.to_string().contains("example-probe"));
        let part = get(Query::Chunk { part: 0 }).await?;
        assert_eq!(STANDARD.decode(field(&part, "bytes"))?.len(), PART);
        assert!(get(Query::Chunk { part: PARTS }).await.is_err());
        for path in ["/api/overview", "/api/entrypoints", "/api/rawdata"] {
            assert!(get(Query::Api { path: path.into() }).await.is_err());
        }
        Ok(())
    }
    .await;
    job.abort();
    let _ = job.await;
    result
}

#[tokio::test]
async fn hub_rechecks_agent_responses_and_never_delivers_a_modified_script() -> Result<()> {
    let send = |query: Value| async move {
        match field(&query, "resource") {
            "chunk" => Ok(json!({"bytes":STANDARD.encode(vec![0u8;PART])})),
            "api" => Ok(json!({"data":{"Version":"3.8.3","privateKey":"hidden"},"next":1})),
            "status" => Ok(json!({"dashboard":true,"token":"hidden"})),
            _ => panic!("only bounded requests may be dispatched"),
        }
    };
    for bad in [
        json!({"resource":"chunk","part":1}),
        json!({"resource":"status","path":"/api/rawdata"}),
        json!({"resource":"api","path":"/debug/pprof"}),
        json!({"resource":"script"}),
    ] {
        assert!(read(&bad, send).await.is_err());
    }
    for valid in [
        json!({"resource":"status"}),
        json!({"resource":"api","path":"/api/version"}),
    ] {
        assert!(!read(&valid, send).await?.to_string().contains("hidden"));
    }
    Ok(())
}
