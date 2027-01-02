use super::*;
use crate::{auth::Auth, broker, node::Node, store::Store};
use anyhow::Result;
use axum::body::Body;
use tokio::{net::UnixListener, sync::watch};

const PANEL: &str = "panel.example.test";
const HOST: &str = "dashboard.example.test";
const ID: &str = "4c6ec123-0324-447c-9a9e-c75d7a93ec41";
const PEER: Option<IpAddr> = Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));

fn binding() -> (Binding, watch::Sender<bool>) {
    let (tx, rx) = watch::channel(false);
    (
        Binding {
            panel: PANEL.into(),
            host: HOST.into(),
            id: ID.into(),
            language: crate::language::resolve("panel", "de"),
            grant: Grant {
                member: None,
                owner: "owner".into(),
                key: "parent-secret".into(),
                origin: format!("https://{PANEL}"),
                expires: crate::now() + 3600,
                revoked: rx,
            },
        },
        tx,
    )
}

#[test]
fn codes_are_short_lived_single_use_and_scoped_to_the_parent() {
    let (original, tx) = binding();
    let sessions = Views::default();
    let code = sessions.issue(original.clone(), Step::Panel).unwrap();
    assert!(sessions.take(PANEL, HOST, &code, true).is_none());
    assert!(sessions.take(PANEL, PANEL, &code, false).is_none());
    assert!(sessions.take(PANEL, PANEL, &code, true).is_some());
    assert!(sessions.take(PANEL, PANEL, &code, true).is_none());
    let expiring = sessions.issue(original.clone(), Step::Domain).unwrap();
    sessions
        .0
        .lock()
        .unwrap()
        .get_mut(&digest(&expiring))
        .unwrap()
        .expiry = Instant::now();
    assert!(sessions.take(PANEL, HOST, &expiring, false).is_none());
    let stale = sessions.issue(original.clone(), Step::Domain).unwrap();
    assert!(
        sessions
            .take("other.example.test", HOST, &stale, false)
            .is_none()
    );
    let mut other = original.clone();
    other.grant.origin = "https://other.example.test".into();
    assert!(sessions.issue(other, Step::Domain).is_none());
    let mut expired = original.clone();
    expired.grant.expires = crate::now();
    assert!(sessions.issue(expired, Step::Domain).is_none());
    for _ in 0..MAX_PER_ACCOUNT {
        assert!(sessions.issue(original.clone(), Step::Domain).is_some());
    }
    assert!(sessions.issue(original.clone(), Step::Domain).is_none());
    for _ in MAX_PER_ACCOUNT..MAX_VIEWS {
        let mut other = original.clone();
        other.grant.member = Some(uuid::Uuid::new_v4());
        assert!(sessions.issue(other, Step::Domain).is_some());
    }
    let mut additional = original.clone();
    additional.grant.member = Some(uuid::Uuid::new_v4());
    assert!(sessions.issue(additional, Step::Domain).is_none());
    tx.send_replace(true);
    assert!(sessions.entries(PANEL).unwrap().is_empty());
    assert!(!original.valid(PANEL));
}

async fn panel(root: &std::path::Path) -> Result<(Web, UnixListener)> {
    let db = Store::open(&root.join("panel.sqlite"))?;
    db.save(
        "access",
        &json!({"mode":"domain","domain":PANEL,"pending":""}),
    )
    .await?;
    let path = root.join("broker.sock");
    let listener = UnixListener::bind(&path)?;
    let node = Node::new(db.clone(), root.to_owned(), Some(path));
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listen = "127.0.0.1:8731".parse()?;
    Ok((
        Web {
            listen,
            access: crate::access::Access::new(&node, listen, None, false, None, None).await?,
            rollout: crate::rollout::Rollout::new(node.clone(), fleet.clone()),
            auth: Auth::new(db),
            node,
            fleet,
            placements: Default::default(),
            notify: Default::default(),
            connections: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            assets: Default::default(),
            dashboards: Default::default(),
            streams: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            transition: watch::channel(None).0,
            control: Default::default(),
            maintenance: Default::default(),
        },
        listener,
    ))
}

async fn respond(listener: &UnixListener, expected: Value, data: Value) -> Result<()> {
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept()).await??;
    let message: Value = serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
    assert_eq!(message["action"], "traefik-dashboard");
    assert_eq!(message["data"], expected);
    broker::write_packet(&mut socket, &serde_json::to_vec(&json!({"data":data}))?).await
}

fn form_request(path: &str, origin: &str, body: &str) -> Request {
    Request::post(path)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("origin", origin)
        .header("sec-fetch-dest", "document")
        .header(
            "sec-fetch-site",
            if origin == "null" {
                "same-origin"
            } else {
                "cross-site"
            },
        )
        .header("x-forwarded-host", HOST)
        .header("x-forwarded-proto", "https")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

fn read_request(key: &str, cookie: &str, payload: Value) -> Request {
    Request::post("/traefik-read")
        .header("content-type", "application/json")
        .header("origin", format!("https://{HOST}"))
        .header("x-forwarded-host", HOST)
        .header("x-forwarded-proto", "https")
        .header("sec-fetch-site", "same-origin")
        .header("x-arivo-view", key)
        .header("cookie", cookie)
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn text(res: Response) -> String {
    String::from_utf8(
        to_bytes(res.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

#[tokio::test]
async fn dashboard_sign_in_is_bound_to_the_local_site_and_real_parent_permission() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (s, listener) = panel(dir.path()).await?;
    let (b, revoke) = binding();
    let input = json!({"resource":"authorize","id":ID});
    for (node, data) in [
        ("edge", input.clone()),
        (
            "local",
            json!({"resource":"authorize","id":ID,"host":"other.example.test"}),
        ),
    ] {
        assert_eq!(
            authorize(&s, &b.grant, node, &data).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    let (auth, served) = tokio::join!(
        super::super::dashboard_request(&s, &b.grant, "local", "traefik-dashboard", input),
        respond(
            &listener,
            json!({"resource":"site","id":ID,"panel":PANEL}),
            json!({"host":HOST})
        )
    );
    served?;
    assert!(auth.status().is_success());
    let key = serde_json::from_str::<Value>(&text(auth).await)?["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let submit = |value: &str| form_request("/traefik-launch", "null", &format!("code={value}"));
    assert_eq!(
        relay(&s, PANEL, submit(&format!("{key}&code={key}")))
            .await
            .status(),
        403
    );
    let status = json!({"resource":"status","site":b.scope()});
    let outdated = s.dashboards.issue(b.clone(), Step::Panel).unwrap();
    let (stale, served) = tokio::join!(
        relay(&s, PANEL, submit(&outdated)),
        respond(&listener, status.clone(), json!({"dashboard":false}))
    );
    served?;
    assert_eq!(stale.status(), 403);
    assert!(!text(stale).await.contains(HOST));
    let (response, served) = tokio::join!(
        relay(&s, PANEL, submit(&key)),
        respond(&listener, status.clone(), json!({"dashboard":true}))
    );
    served?;
    assert_eq!(response.status(), 200);
    assert!(
        response.headers()["content-security-policy"]
            .to_str()?
            .contains(&format!("form-action https://{HOST}/traefik-view"))
    );
    let html = text(response).await;
    assert!(!html.contains(&key) && !html.contains("parent-secret"));
    assert_eq!(relay(&s, PANEL, submit(&key)).await.status(), 403);
    let handoff = html
        .split_once("value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let req = |origin: &str| form_request("/traefik-view", origin, &format!("code={handoff}"));
    let origin = format!("https://{PANEL}");
    assert_eq!(
        hosted(&s, HOST, PEER, req("https://unrelated.test"))
            .await
            .status(),
        403
    );
    assert_eq!(hosted(&s, HOST, None, req(&origin)).await.status(), 403);
    let (response, served) = tokio::join!(
        hosted(&s, HOST, PEER, req(&origin)),
        respond(&listener, status.clone(), json!({"dashboard":true}))
    );
    served?;
    assert_eq!(response.status(), 200);
    let cookie = response.headers()["set-cookie"].to_str()?.to_owned();
    assert!(
        cookie.starts_with("__Host-arivo-view-")
            && cookie.contains("Path=/")
            && cookie.contains("Secure; HttpOnly; SameSite=Strict")
            && !cookie.contains("Domain=")
    );
    let pair = cookie.split(';').next().unwrap();
    let body = text(response).await;
    assert!(!body.contains("parent-secret") && !body.contains(handoff) && !body.contains(pair));
    let view = body
        .rsplit_once("hostedDashboard(\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert!(token(view));
    assert_eq!(hosted(&s, HOST, PEER, req(&origin)).await.status(), 403);
    let read = |k: &str, v: &str| read_request(k, v, json!({"resource":"status"}));
    assert_eq!(hosted(&s, HOST, PEER, read(view, "")).await.status(), 403);
    assert_eq!(
        hosted(&s, HOST, PEER, read(&"X".repeat(43), pair))
            .await
            .status(),
        403
    );
    assert_eq!(
        hosted(&s, HOST, PEER, read(view, &format!("{pair}; {pair}")))
            .await
            .status(),
        403
    );
    let mut forged = read(view, pair);
    forged
        .headers_mut()
        .insert(header::ORIGIN, "https://other.test".parse()?);
    assert_eq!(hosted(&s, HOST, PEER, forged).await.status(), 403);
    for data in [
        json!({"resource":"site","id":ID,"panel":PANEL}),
        json!({"resource":"status","site":b.scope()}),
        json!({"resource":"api","path":"/api/rawdata"}),
    ] {
        assert_eq!(
            hosted(&s, HOST, PEER, read_request(view, pair, data))
                .await
                .status(),
            403
        );
    }
    // A provider refresh is temporary. Keep the existing document authorized
    // but do not return data before the next successful scope check.
    let (busy, served) = tokio::join!(hosted(&s, HOST, PEER, read(view, pair)), async {
        let (mut socket, _) =
            tokio::time::timeout(Duration::from_secs(3), listener.accept()).await??;
        let message: Value = serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
        assert_eq!(message["data"], status);
        let reply = crate::problem::executor_reply(&crate::dashboard::REFRESHING.into());
        broker::write_packet(&mut socket, &serde_json::to_vec(&reply)?).await?;
        Ok::<(), anyhow::Error>(())
    });
    served?;
    assert_eq!(busy.status(), 429);
    let (ok, served) = tokio::join!(
        hosted(&s, HOST, PEER, read(view, pair)),
        respond(
            &listener,
            status.clone(),
            json!({"dashboard":true,"secret":"omit"})
        )
    );
    served?;
    assert_eq!(ok.status(), 200);
    assert_eq!(
        serde_json::from_str::<Value>(&text(ok).await)?,
        json!({"dashboard":true})
    );
    let shell = || {
        Request::get("/traefik-frame")
            .header("x-forwarded-proto", "https")
            .header("x-forwarded-host", HOST)
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(hosted(&s, HOST, PEER, shell()).await.status(), 200);
    // Reloading the domain must not leak the previous document's slot,
    // invalidate a sibling tab, or accept a close from another tab.
    for _ in 0..=MAX_VIEWS {
        let secret = random_token(32);
        let key = s
            .dashboards
            .issue(b.clone(), Step::Open(digest(&secret)))
            .unwrap();
        let cookie = format!("{}={secret}", cookie_name(&key));
        let close = |value: &str| read_request(&key, value, json!({"resource":"close"}));
        assert_eq!(hosted(&s, HOST, PEER, close(pair)).await.status(), 403);
        let response = hosted(&s, HOST, PEER, close(&cookie)).await;
        assert_eq!(response.status(), 204);
        assert!(
            response.headers()["set-cookie"]
                .to_str()?
                .contains("Max-Age=0")
        );
        assert_eq!(
            hosted(&s, HOST, PEER, read(&key, &cookie)).await.status(),
            403
        );
    }
    assert_eq!(s.dashboards.entries(PANEL).unwrap().len(), 1);
    let (late, served) = tokio::join!(hosted(&s, HOST, PEER, read(view, pair)), async {
        let result = respond(&listener, status, json!({"dashboard":true})).await;
        revoke.send_replace(true);
        result
    });
    served?;
    assert_eq!(late.status(), 403);
    assert_eq!(hosted(&s, HOST, PEER, read(view, pair)).await.status(), 403);
    assert_eq!(hosted(&s, HOST, PEER, shell()).await.status(), 403);
    Ok(())
}
