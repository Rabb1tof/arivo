use super::*;

fn site(name: &str) -> Route {
    Route {
        host: name.into(),
        target: "127.0.0.1:8100".into(),
        instance: "site:prod".into(),
        enabled: true,
        external: false,
        tcp: false,
        binding_port: None,
        editor: None,
        redirect_to: None,
        paths: BTreeMap::new(),
    }
}

#[tokio::test]
async fn empty_routes_and_incompatible_tcp_do_not_start_caddy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tcp = Route {
        tcp: true,
        ..site("tcp.test")
    };
    let mut all = BTreeMap::from([(tcp.host.clone(), tcp)]);
    assert!(candidate(dir.path(), &all).await.is_err());
    assert!(verify(&all).await.is_err());
    all.get_mut("tcp.test").unwrap().enabled = false;
    candidate(dir.path(), &all).await?;
    verify(&all).await?;
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn rejects_partial_stale_or_extra_routes_and_ignores_only_ip_challenge() -> Result<()> {
    let expected = json!({"servers":{"srv0":{"listen":[":19443"],"routes":[{
        "match":[{"host":["panel.test"]}],
        "handle":[{"handler":"reverse_proxy","upstreams":[{"dial":"127.0.0.1:8733"}]}]
    }]}}});
    let mut actual = expected.clone();
    actual["http_port"] = json!(19080);
    actual["servers"]["ip"] = json!({"listen":[":19080"],"routes":[{
        "match":[{"host":["192.0.2.1"]}],
        "handle":[{"handler":"subroute","routes":[{"match":[{"path":["/.well-known/acme-challenge/*"]}]}]}]
    }]});
    accepted(&expected, &actual)?;
    for (field, data) in [
        ("/servers/srv0/listen/0", json!(":443")),
        (
            "/servers/srv0/routes/0/handle/0/upstreams/0/dial",
            json!("127.0.0.1:8100"),
        ),
        (
            "/servers/srv0/routes/0/match/0/host/0",
            json!("another.test"),
        ),
        ("/servers/ip/routes/0/match/0/host/0", json!("foreign.test")),
        (
            "/servers/ip/routes/0/match/0/host/0",
            json!("foreign.example.org"),
        ),
        ("/servers/srv0/routes", json!([])),
    ] {
        let mut bad = actual.clone();
        *bad.pointer_mut(field).unwrap() = data;
        assert!(accepted(&expected, &bad).is_err(), "{field}");
    }
    Ok(())
}

#[test]
fn isolated_caddy_has_no_issuers_live_storage_or_public_listener() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let http = json!({"http_port":80,"https_port":443,"servers":{
        "site":{"listen":[":443"],"tls_connection_policies":[{}],"routes":[{"handle":[]}]},
        "port":{"listen":[":18080"],"routes":[{"handle":[]}]}
    }});
    let config = isolate(http, dir.path())?;
    assert!(config["apps"].get("tls").is_none());
    assert_eq!(config["storage"]["root"], json!(dir.path().join("data")));
    assert_eq!(config["admin"]["config"]["persist"], false);
    let mut addresses = std::collections::BTreeSet::new();
    for server in config["apps"]["http"]["servers"]
        .as_object()
        .unwrap()
        .values()
    {
        let addr = server["listen"][0]
            .as_str()
            .unwrap()
            .parse::<std::net::SocketAddr>()?;
        assert!(addr.ip().is_loopback() && addr.port() >= 1024);
        assert!(addresses.insert(addr));
        assert_eq!(server["automatic_https"]["disable"], true);
        assert!(server.get("tls_connection_policies").is_none());
    }
    Ok(())
}

// ARIVO_TEST_CADDY=/absolute/path/to/caddy cargo test caddy_live -- --ignored
#[tokio::test]
#[ignore = "requires local Caddy 2.11.9"]
async fn caddy_live() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::timeout;

    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let exe = std::env::var("ARIVO_TEST_CADDY")?;
    let mut all = Routes::new();
    for n in 0..128 {
        let route = site(&format!("site-{n}.test"));
        all.insert(route.host.clone(), route);
    }
    all.get_mut("site-0.test").unwrap().paths = BTreeMap::from([
        ("/api".into(), "172.20.0.10:8111".into()),
        ("/api/v2".into(), "172.20.0.11:8112".into()),
    ]);
    all.get_mut("site-1.test").unwrap().redirect_to = Some("site-0.test".into());
    let backend = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    all.get_mut("site-2.test").unwrap().target = backend.local_addr()?.to_string();
    all.insert(":18080".into(), site(":18080"));
    let expected = adapt(&exe, home, &all).await?;
    let source = routes::render(&all)?.replace(
        "tls internal",
        "tls /run/arivo-shared-tls/sample.crt /run/arivo-shared-tls/sample.key",
    );
    let modified = format!(
        "{source}\nhttp://127.0.0.1 {{\n  handle_path /.well-known/acme-challenge/* {{\n    root * /run/arivo-challenges\n    file_server\n  }}\n  respond 404\n}}\n"
    );
    fs::write(home.join("Manual"), modified)?;
    let manual: Value = serde_json::from_slice(
        &output(
            program(&exe).env("HOME", home).current_dir(home).args([
                "adapt",
                "--adapter",
                "caddyfile",
                "--config",
                "Manual",
            ]),
            15,
            MAX,
        )
        .await?,
    )?;
    accepted(&expected, &manual["apps"]["http"])?;
    let config = isolate(expected.clone(), home)?;
    let path = home.join("candidate.json");
    write_atomic(&path, serde_json::to_vec(&config)?, 0o600)?;
    let mut process = program(&exe)
        .env("HOME", home)
        .current_dir(home)
        .args(["run", "--config"])
        .arg(&path)
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let socket = home.join("admin.sock");
    let http = &config["apps"]["http"];
    confirm(&socket, http, Duration::from_secs(8)).await?;
    let before = Instant::now();
    confirm(&socket, http, Duration::ZERO).await?;
    println!(
        "Confirmed 128 domains, an alias, nested paths and :18080 via one Caddy admin call in {:?}",
        before.elapsed()
    );
    let listeners = listeners(http)?;
    for address in listeners.keys() {
        tokio::net::TcpStream::connect(*address).await?;
    }
    for (old, new) in [
        ("172.20.0.11:8112", "172.20.0.200:8999"),
        ("site-3.test", "extra.test"),
        ("/api/v2", "/apix"),
        ("https://site-0.test", "https://stale.test"),
    ] {
        let stale = serde_json::from_str(&http.to_string().replace(old, new))?;
        assert!(
            confirm(&socket, &stale, Duration::ZERO).await.is_err(),
            "{old}"
        );
    }
    assert!(confirm(&socket, &expected, Duration::ZERO).await.is_err());
    let admin = admin_client(&socket)?;
    let marker = home.join("caddy-grace");
    // A manually set duration belongs to the operator.
    admin
        .post(GRACE)
        .json("2s")
        .send()
        .await?
        .error_for_status()?;
    set_grace(&socket, &marker, false).await?;
    assert!(!marker.exists());
    assert_eq!(admin.get(GRACE).send().await?.json::<Value>().await?, "2s");
    admin.delete(GRACE).send().await?.error_for_status()?;

    // Keep an application SSE response alive *before* installing the limit,
    // as on an older gateway whose Caddyfile has no grace_period.
    let address = listeners
        .iter()
        .find(|(_, routes)| {
            routes
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["match"][0]["host"][0] == "site-2.test")
        })
        .unwrap()
        .0;
    let mut caller = tokio::net::TcpStream::connect(*address).await?;
    caller
        .write_all(b"GET /held HTTP/1.1\r\nHost: site-2.test\r\n\r\n")
        .await?;
    let (mut upstream, _) = timeout(Duration::from_secs(3), backend.accept()).await??;
    let mut lines = BufReader::new(&mut upstream).lines();
    timeout(Duration::from_secs(3), async {
        while let Some(line) = lines.next_line().await? {
            if line.is_empty() {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    })
    .await??;
    upstream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: open\n\n").await?;
    let mut lines = BufReader::new(caller).lines();
    timeout(Duration::from_secs(10), async {
        for event in ["data: open", "data: continued"] {
            if event == "data: continued" {
                set_grace(&socket, &marker, false).await?;
                assert!(marker.is_file());
                set_grace(&socket, &marker, true).await?;
                assert!(
                    admin
                        .get(GRACE)
                        .send()
                        .await?
                        .json::<Value>()
                        .await?
                        .is_null()
                );
                set_grace(&socket, &marker, false).await?;
                confirm(&socket, http, Duration::ZERO).await?;
                assert_eq!(fs::read(&path)?, serde_json::to_vec(&config)?);
                upstream.write_all(b"data: continued\n\n").await?;
            }
            while lines
                .next_line()
                .await?
                .context("SSE stream closed during reload")?
                != event
            {}
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    let started = Instant::now();
    admin
        .post("http://localhost/stop")
        .timeout(Duration::from_secs(12))
        .send()
        .await?
        .error_for_status()?;
    let exit = timeout(Duration::from_secs(3), process.wait()).await??;
    let elapsed = started.elapsed();
    assert!(
        exit.success() && (4.0..12.0).contains(&elapsed.as_secs_f64()),
        "{exit}, {elapsed:?}"
    );
    println!("Caddy exited normally with a pre-existing SSE response in {elapsed:?}");
    Ok(())
}
