use crate::{
    auth::{Auth, Grant},
    language::Msg,
    node::Node,
    util::digest,
};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, FromRequest, Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::{Semaphore, SemaphorePermit, watch};

#[path = "control.rs"]
mod control;
#[path = "dashboard/session.rs"]
mod dashboard_session;
#[path = "maintenance.rs"]
mod maintenance;

#[derive(Clone)]
struct Web {
    listen: SocketAddr,
    node: Node,
    auth: Auth,
    notify: crate::notify::Notifications,
    placements: crate::placement::Placements,
    fleet: crate::fleet::Fleet,
    rollout: crate::rollout::Rollout,
    access: crate::access::Access,
    connections: Arc<Semaphore>,
    assets: Arc<AssetQueue>,
    dashboards: Arc<dashboard_session::Views>,
    streams: Arc<Semaphore>,
    transition: watch::Sender<Option<ProxyTransition>>,
    control: control::Control,
    maintenance: maintenance::Maintenance,
}
#[derive(Clone, Copy)]
pub struct TlsListener;
#[derive(Clone)]
pub struct HttpIpListener(pub String);

pub async fn router(
    node: Node,
    listen: SocketAddr,
    external: Option<String>,
    tls: bool,
    internal: Option<u16>,
    lan: Option<crate::lan::Endpoint>,
) -> Result<Router> {
    let access = crate::access::Access::new(
        &node,
        listen,
        external,
        tls,
        internal,
        lan.as_ref().map(|e| e.info.clone()),
    )
    .await?;
    let notify = crate::notify::Notifications::default();
    let fleet = crate::fleet::Fleet::new(node.db.clone());
    tokio::spawn(notify.clone().run(node.clone(), fleet.clone()));
    let transport = fleet.clone();
    tokio::spawn(async move {
        if let Err(e) = transport.resume().await {
            eprintln!("Arivo: agents · {e}")
        }
    });
    let rollout = crate::rollout::Rollout::new(node.clone(), fleet.clone());
    tokio::spawn(rollout.clone().run());
    node.requests
        .start(node.db.clone(), node.broker.clone())
        .await?;
    let state = Web {
        listen,
        placements: crate::placement::Placements::default(),
        rollout,
        fleet,
        notify,
        auth: Auth::new(node.db.clone()),
        node,
        access,
        connections: Arc::new(Semaphore::new(32)),
        assets: Default::default(),
        dashboards: Default::default(),
        streams: Arc::new(Semaphore::new(20)),
        transition: watch::channel(None).0,
        control: control::Control::default(),
        maintenance: maintenance::Maintenance::default(),
    };
    tokio::spawn(maintenance::run(state.clone()));
    let monitor = state.clone();
    tokio::spawn(async move {
        crate::ssh_protection::monitor(&monitor.node, &monitor.fleet, &monitor.notify).await;
    });
    let app = routes(state.clone());
    if lan.is_some() {
        state.access.start_lan(lan, app.clone())?;
    }
    Ok(app)
}
#[derive(serde::Deserialize)]
struct Operation {
    action: String,
}
#[derive(serde::Deserialize)]
struct NodeOperation {
    node: String,
    action: String,
}
#[derive(serde::Deserialize)]
struct Server {
    node: String,
}
#[derive(serde::Deserialize)]
struct Log {
    node: String,
    target: String,
}

fn routes(state: Web) -> Router {
    let mut router = Router::new()
        .route(
            "/hooks/{node}/{key}",
            post(webhook).layer(DefaultBodyLimit::max(512 * 1024)),
        )
        .route("/healthz", get(|| async { "ok" }))
        .route("/lan.txt", get(lan_info))
        .route("/lan.crt", get(lan_cert))
        .route("/lan-ca.crt", get(lan_cert));
    // Browser tabs scope cookies to their own API directory. CLI clients
    // and older tabs retain the original endpoints and authentication.
    for prefix in ["/api/v1", "/api/v1/tab/{scope}"] {
        router = router
            .route(&format!("{prefix}/auth/{{action}}"), post(auth_handler))
            .route(&format!("{prefix}/nodes/{{node}}/{{action}}"), post(call))
            .route(&format!("{prefix}/nodes/{{node}}/stream"), get(stream))
            .route(
                &format!("{prefix}/nodes/{{node}}/logs/{{target}}"),
                get(logs),
            )
            .route(&format!("{prefix}/panel/{{action}}"), post(panel));
    }
    control::routes(router)
        .fallback(get(static_file))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), secure))
        .with_state(state)
}
async fn lan_info(State(s): State<Web>) -> String {
    if let Some(info) = s.access.lan_info()
        && s.access
            .permits(&info.address.to_string(), true, Some(info.address.ip()))
    {
        info.links()
    } else {
        Msg("server.cli.lan_off").to_string()
    }
}
async fn lan_cert(State(s): State<Web>, uri: axum::http::Uri) -> Response {
    let Some(info) = s.access.lan_info() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (filename, pem) = if uri.path() == "/lan-ca.crt" {
        ("attachment; filename=arivo-lan-ca.crt", info.authority)
    } else {
        ("attachment; filename=arivo-lan.crt", info.certificate)
    };
    if pem.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "application/x-pem-file"),
            (header::CONTENT_DISPOSITION, filename),
            (header::CACHE_CONTROL, "no-store"),
        ],
        pem,
    )
        .into_response()
}
fn origin(s: &Web, h: &HeaderMap) -> Option<String> {
    let host = h.get(header::HOST)?.to_str().ok()?;
    let origin = s.access.origin(host)?;
    if let Some(client) = h.get(header::ORIGIN)
        && client.to_str().ok() != Some(origin.as_str())
    {
        return None;
    }
    if let Some(source) = h.get("sec-fetch-site")
        && source != "same-origin"
        && source != "none"
    {
        return None;
    }
    Some(origin)
}
// HTTP/2 clients usually send :authority without a Host header. Resolve the
// authority once for the access check and every subsequent session check.
fn normalize_host(req: &mut Request) -> Option<String> {
    let mut hosts = req.headers().get_all(header::HOST).iter();
    let host = hosts.next().map(|h| h.to_str()).transpose().ok()?;
    if hosts.next().is_some() {
        return None;
    }
    let authority = req.uri().authority().map(|v| v.as_str());
    let name = match (host, authority) {
        (Some(a), Some(b)) if !a.eq_ignore_ascii_case(b) => return None,
        (Some(v), _) | (_, Some(v)) => v.to_ascii_lowercase(),
        _ => return None,
    };
    req.headers_mut().insert(header::HOST, name.parse().ok()?);
    Some(name)
}
fn collect_access(s: &Web) -> bool {
    s.node.requests.panel()
        && (!s.node.broker.enabled()
            || s.node
                .metrics
                .latest
                .borrow()
                .privileges
                .as_ref()
                .is_some_and(|p| {
                    crate::local_policy::allowed(p, crate::local_policy::Feature::Requests)
                }))
}
const LANGUAGE: &str = "x-arivo-language";

async fn secure(State(s): State<Web>, req: Request, next: Next) -> Response {
    let lan = req.uri().path() == "/lan.txt";
    if !lan && !req.uri().path().starts_with("/api/") {
        return logged(s, req, next).await;
    }
    // Accept one explicit tag. Browser preferences, paths, and operation
    // payloads cannot select a language for another reader.
    let mut values = req.headers().get_all(LANGUAGE).iter();
    let preference = match (values.next(), values.next()) {
        (Some(tag), None) => tag.to_str().unwrap_or_default(),
        _ => "",
    };
    let language = crate::language::resolve(if lan { "cli" } else { "panel" }, preference);
    language.scope(logged(s, req, next)).await
}

async fn logged(s: Web, req: Request, next: Next) -> Response {
    if !collect_access(&s) || req.uri().path().contains("/access-log") {
        return secure_inner(s, req, next).await;
    }
    let address = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|r| r.0)
        .or_else(|| {
            req.extensions()
                .get::<axum::extract::ConnectInfo<crate::peer::Connection>>()
                .map(|r| r.0.socket)
        });
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mut event = crate::requests::panel_event(
        host,
        address,
        s.listen,
        req.method().as_str(),
        req.uri().path(),
        req.extensions().get::<TlsListener>().is_some(),
    );
    // A single page loads many static files. Only name assets that are
    // actually in this build. Never expose an arbitrary URI or query string.
    if event.path == "/…"
        && matches!(event.method.as_str(), "GET" | "HEAD")
        && let Some(file) = req.uri().path().strip_prefix('/')
        && asset(file).is_some()
    {
        event.asset = file.to_owned();
    }
    s.node.requests.describe_agent(
        &mut event,
        req.headers()
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
    );
    let log = s.node.requests.clone();
    crate::requests::capture(&log, event, secure_inner(s, req, next)).await
}
// A cold page imports over 100 files. A proxy can forward many at once,
// while each new upstream connection still needs its audit peer verified.
// Only known page files can wait. They use at most half the request slots.
struct AssetQueue {
    pending: Semaphore,
    active: Semaphore,
}
impl Default for AssetQueue {
    fn default() -> Self {
        Self {
            pending: Semaphore::new(256),
            active: Semaphore::new(16),
        }
    }
}
impl Web {
    async fn admit(
        &self,
        method: &axum::http::Method,
        path: &str,
    ) -> Option<(SemaphorePermit<'_>, Option<SemaphorePermit<'_>>)> {
        if !matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD)
            || !(path == "/" || path.strip_prefix('/').and_then(asset).is_some())
        {
            return Some((self.connections.try_acquire().ok()?, None));
        }
        let _waiting = self.assets.pending.try_acquire().ok()?;
        tokio::time::timeout(Duration::from_secs(5), async {
            let file = self.assets.active.acquire().await.ok()?;
            let request = self.connections.acquire().await.ok()?;
            Some((request, Some(file)))
        })
        .await
        .ok()?
    }
}

async fn secure_inner(s: Web, mut req: Request, next: Next) -> Response {
    let Some(_permits) = s.admit(req.method(), req.uri().path()).await else {
        return crate::requests::reject(
            StatusCode::TOO_MANY_REQUESTS.into_response(),
            Msg("server.request.connections"),
        );
    };
    let api = req.uri().path().starts_with("/api/");
    let req_version_probe = req.uri().path() == "/healthz";
    let identify = req_version_probe
        && req.method() == axum::http::Method::HEAD
        && req.headers().get("x-arivo-probe").is_some_and(|v| v == "1");
    let connection = req
        .extensions()
        .get::<axum::extract::ConnectInfo<crate::peer::Connection>>();
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|e| e.0.ip())
        .or_else(|| connection.map(|c| c.0.socket.ip()));
    let connection = connection.cloned();
    let Some(host) = normalize_host(&mut req) else {
        return error(StatusCode::FORBIDDEN, Msg("server.api.host"));
    };
    // The Dashboard origin is never a panel origin. Isolate its two POSTs
    // and the unprivileged frame before the application router sees them.
    if matches!(req.uri().path(), "/traefik-view" | "/traefik-read")
        || req.uri().path() == "/traefik-frame"
            && !s
                .access
                .permits(&host, req.extensions().get::<TlsListener>().is_some(), peer)
    {
        return tokio::time::timeout(
            Duration::from_secs(20),
            dashboard_session::hosted(&s, &host, peer, req),
        )
        .await
        .unwrap_or_else(|_| StatusCode::GATEWAY_TIMEOUT.into_response());
    }
    if let Some(listener) = req.extensions().get::<HttpIpListener>() {
        if host != listener.0 || !s.access.http_permits(&host) {
            return error(StatusCode::FORBIDDEN, Msg("server.api.http_off"));
        }
    } else if req.uri().path() != "/healthz"
        && !s
            .access
            .permits(&host, req.extensions().get::<TlsListener>().is_some(), peer)
    {
        return error(StatusCode::FORBIDDEN, Msg("server.api.address_off"));
    }
    if matches!(req.uri().path(), "/lan.txt" | "/lan.crt" | "/lan-ca.crt")
        && (!peer.is_some_and(|p| p.is_loopback())
            || req.extensions().get::<TlsListener>().is_some()
            || !s.access.local_port.is_some_and(|p| {
                host == format!("127.0.0.1:{p}") || host == format!("localhost:{p}")
            }))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let agent = req
        .headers()
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let audit_ip = if (api || collect_access(&s))
        && let Some(connection) = connection
        && let Some(port) = s.access.local_port
        && s.access.panel_domain(&host)
    {
        Some(
            connection
                .0
                .client_ip(req.headers(), &host, port, &s.node.broker)
                .await,
        )
    } else {
        peer
    };
    if let Some(ip) = audit_ip {
        crate::requests::trusted(ip);
    }
    if api
        && (origin(&s, req.headers()).is_none()
            || (!control::machine_path(req.uri().path())
                && req.headers().get("x-arivo").and_then(|v| v.to_str().ok()) != Some("1")))
    {
        return error(StatusCode::FORBIDDEN, Msg("server.api.origin"));
    }
    if let Some(path) = req.uri().path().strip_prefix("/api/v1/tab/") {
        let expected = bearer(req.headers()).map(Auth::cookie_name);
        if expected
            .as_deref()
            .is_none_or(|name| path.split_once('/').is_none_or(|(scope, _)| scope != name))
        {
            return unauthorized();
        }
    }
    if req.uri().path() == "/traefik-launch" {
        return tokio::time::timeout(
            Duration::from_secs(20),
            dashboard_session::relay(&s, &host, req),
        )
        .await
        .unwrap_or_else(|_| StatusCode::GATEWAY_TIMEOUT.into_response());
    }
    if req.uri().path() == "/traefik-frame" && req.method() == axum::http::Method::GET {
        return dashboard_session::frame();
    }
    let trace = crate::trace::Trace::from_peer(audit_ip, agent);
    let mut res = trace.scope(next.run(req)).await;
    let h = res.headers_mut();
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("x-frame-options", "DENY".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    h.insert(
        "cross-origin-resource-policy",
        "same-origin".parse().unwrap(),
    );
    h.insert("content-security-policy","default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'".parse().unwrap());
    if api || req_version_probe {
        if identify {
            h.insert(
                "x-arivo-instance",
                header::HeaderValue::from_str(&crate::routes::PROBE).unwrap(),
            );
        }
        h.insert(
            "x-arivo-version",
            header::HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
        );
        h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    res
}
pub(crate) fn asset(path: &str) -> Option<(&'static str, bool, &'static [u8])> {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"))
}
async fn static_file(uri: axum::http::Uri, h: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let Some((mime, gz, bytes)) = asset(if path.is_empty() { "index.html" } else { path }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::VARY, "Accept-Encoding")
        .header(header::CACHE_CONTROL, "no-cache");
    let body = if gz
        && h.get(header::ACCEPT_ENCODING)
            .and_then(|s| s.to_str().ok())
            .is_some_and(|v| v.split(',').any(|w| w.trim() == "gzip"))
    {
        res = res.header(header::CONTENT_ENCODING, "gzip");
        Body::from(bytes)
    } else if gz {
        use std::io::Read;
        let mut data = Vec::new();
        if flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut data)
            .is_err()
        {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Body::from(data)
    } else {
        Body::from(bytes)
    };
    res.body(body).unwrap()
}

fn error(status: StatusCode, message: Msg) -> Response {
    let response = (
        status,
        Json(json!({
            "error":message.to_string(), "presentation":message.presentation()
        })),
    )
        .into_response();
    if status == StatusCode::FORBIDDEN {
        // Only fixed reasons for the request log. Do not copy returned
        // validation errors, credentials, origins or other caller input.
        let reason = match message.0 {
            "server.api.host" => Msg("server.request.host"),
            "server.api.http_off" => Msg("server.request.http_off"),
            "server.api.address_off" => Msg("server.request.address"),
            "server.api.origin" => Msg("server.request.origin"),
            "server.api.denied" => Msg("server.request.permission"),
            "server.api.metrics" => Msg("server.request.metrics"),
            "server.api.logs" => Msg("server.request.logs"),
            _ => Msg("server.request.denied"),
        };
        return crate::requests::reject(response, reason);
    }
    response
}
fn json_result(result: Result<Value>) -> Response {
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            let mut body = crate::problem::payload(&e, 400);
            if e.is::<crate::broker::MissingMutationReply>() {
                body.as_object_mut().unwrap().remove("presentation");
                body["state"] = json!("unknown");
                body["error"] = json!(crate::broker::MissingMutationReply.to_string());
            }
            (StatusCode::BAD_REQUEST, Json(body)).into_response()
        }
    }
}
fn unauthorized() -> Response {
    error(StatusCode::UNAUTHORIZED, Msg("server.api.unauthorized"))
}
fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|v| v.len() == 43)
}
async fn grant(s: &Web, h: &HeaderMap) -> Option<Grant> {
    let token = bearer(h)?;
    let cookies = h
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect::<Vec<_>>()
        .join("; ");
    let grant = s.auth.check(token, &origin(s, h)?, &cookies).await?;
    if !h.contains_key(LANGUAGE) {
        let tag = s.auth.display_language(grant.member).await;
        if *grant.revoked.borrow() || grant.expires <= crate::now() {
            return None;
        }
        crate::language::use_profile(tag);
    }
    crate::trace::Trace::user(&grant.owner);
    crate::requests::identity(&grant.owner);
    Some(grant)
}
fn session_cookie(response: &mut Response, token: &str, value: &str, origin: &str, scoped: bool) {
    let secure = if origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let age = if value.is_empty() { "; Max-Age=0" } else { "" };
    let name = Auth::cookie_name(token);
    // Cookie paths are not a security boundary. This only prevents ordinary
    // API requests to sibling ports from carrying the cookie. The unrelated
    // tab bearer and exact origin are still mandatory, including on SSE.
    let scope = if scoped {
        format!("tab/{name}/")
    } else {
        String::new()
    };
    let cookie =
        format!("{name}={value}; HttpOnly; SameSite=Strict; Path=/api/v1/{scope}{secure}{age}");
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie.parse().expect("ASCII cookie"));
}
async fn auth_handler(
    State(s): State<Web>,
    Path(Operation { action }): Path<Operation>,
    h: HeaderMap,
    Json(data): Json<Value>,
) -> Response {
    let Some(origin) = origin(&s, &h) else {
        return unauthorized();
    };
    if action == "ssh-offer" {
        if !origin.starts_with("https://") {
            return error(StatusCode::FORBIDDEN, Msg("server.api.ssh_invitation"));
        }
        return json_result(crate::ssh_identity::offer(&s.node.db, data).await);
    }
    let g = grant(&s, &h).await;
    if action == "language" {
        let Some(g) = g else { return unauthorized() };
        return json_result(s.auth.save_language(&g, &data).await);
    }
    if action == "status" {
        let language = match &g {
            Some(_) if !h.contains_key(LANGUAGE) => Some(crate::language::current().tag()),
            Some(grant) => Some(s.auth.display_language(grant.member).await),
            None => None,
        };
        return json_result(s.auth.status(&origin).await.map(|mut info| {
            info["access_version"] = json!(8);
            info["server_tools"] = json!(true);
            if let Some(g) = g
                && !*g.revoked.borrow()
                && g.expires > crate::now()
            {
                info["session"] = json!({"owner":g.owner,"expires":g.expires,"language":language});
                if let Some(id) = g.member {
                    info["session"]["member"] = json!(id);
                }
            }
            info
        }));
    }
    let browser = h.get("x-arivo-browser").is_some_and(|v| v == "1");
    let scoped = h.get("x-arivo-scoped").is_some_and(|v| v == "1");
    // The pre-0.1.1 browser keeps its token only in memory. An open tab
    // can survive an upgrade. Reject that form before consuming a TOTP,
    // a setup code or a WebAuthn challenge. Non-browser API clients still
    // use their existing bearer contract.
    if !browser
        && h.get("sec-fetch-site").is_some_and(|v| v == "same-origin")
        && h.get("sec-fetch-mode")
            .is_some_and(|v| v == "cors" || v == "same-origin")
        && matches!(
            action.as_str(),
            "login"
                | "join"
                | "member-login"
                | "activate"
                | "begin"
                | "handoff"
                | "key-start"
                | "key-login"
        )
    {
        return error(StatusCode::CONFLICT, Msg("server.api.reload"));
    }
    if action.starts_with("account") && g.is_none() {
        return unauthorized();
    }
    if action == "logout" {
        let Some(g) = g else { return unauthorized() };
        s.auth.logout(&g, data["all"] == true).await;
        let _ = s
            .node
            .db
            .record_text(
                "security",
                None,
                if data["all"] == true {
                    Msg("server.audit.logout_all")
                } else {
                    Msg("server.audit.logout")
                },
            )
            .await;
        let mut response = Json(json!({"ok":true})).into_response();
        if browser && let Some(token) = bearer(&h) {
            session_cookie(&mut response, token, "", &origin, scoped);
        }
        return response;
    }
    let result = s.auth.handle(&action, &origin, &data, g).await;
    if let Ok(v) = &result
        && v["token"].is_string()
        && let Some(name) = v["owner"].as_str()
    {
        crate::requests::identity(name);
    }
    if browser
        && let Ok(info) = &result
        && let Some(token) = info["token"].as_str()
    {
        let Ok(value) = s.auth.bind_browser(token).await else {
            return unauthorized();
        };
        let mut payload = info.clone();
        if scoped {
            payload["scope"] = json!(Auth::cookie_name(token));
        }
        let mut response = Json(payload).into_response();
        session_cookie(&mut response, token, &value, &origin, scoped);
        return response;
    }
    json_result(result)
}
// The request can arrive through the very listener that it will retire.
// Only keep public progress here. Node::call owns durable idempotency, audit
// and the executor's preview, confirmation and rollback checks.
#[derive(Clone, serde::Serialize)]
struct ProxyTransition {
    request_id: String,
    action: String,
    engine: Option<String>,
    state: &'static str,
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    presentation: Option<crate::language::Text>,
    #[serde(skip)]
    fingerprint: String,
}

impl ProxyTransition {
    fn new(action: &str, data: &Value) -> Result<Self> {
        let id = crate::util::text(data, "request_id")?;
        ensure!(
            uuid::Uuid::try_parse(id).is_ok(),
            Msg("server.operation.id")
        );
        let engine = match action {
            "proxy-apply" => {
                let engine = crate::util::text(data, "engine")?;
                let key = crate::util::text(data, "key")?;
                ensure!(
                    data["acknowledged"] == true
                        && matches!(engine, "caddy" | "traefik" | "none")
                        && key.len() == 64
                        && key.bytes().all(|b| b.is_ascii_hexdigit()),
                    Msg("server.operation.apply")
                );
                Some(engine.to_owned())
            }
            "proxy-cancel" => {
                let ticket = crate::util::text(data, "ticket")?;
                ensure!(
                    ticket.len() == 32 && uuid::Uuid::try_parse(ticket).is_ok(),
                    Msg("server.operation.cancel")
                );
                None
            }
            _ => anyhow::bail!(Msg("server.operation.unknown")),
        };
        Ok(Self {
            request_id: id.to_owned(),
            action: action.to_owned(),
            engine,
            state: "running",
            error: None,
            presentation: None,
            fingerprint: digest(serde_json::to_vec(&(action, data))?),
        })
    }

    fn running(&self) -> bool {
        self.state == "running"
    }

    fn reserve(self, tx: &watch::Sender<Option<Self>>) -> Result<bool> {
        let mut rejection = None;
        let accepted = tx.send_if_modified(|current| {
            if let Some(old) = current {
                if old.request_id == self.request_id {
                    if old.fingerprint != self.fingerprint {
                        rejection = Some(Msg("server.operation.conflict"));
                    }
                    return false;
                }
                if old.running() {
                    rejection = Some(Msg("server.operation.wait"));
                    return false;
                }
            }
            *current = Some(self);
            true
        });
        if let Some(message) = rejection {
            anyhow::bail!(message);
        }
        Ok(accepted)
    }
}

fn queue_transition(s: Web, action: String, data: Value) -> Result<Value> {
    let task = ProxyTransition::new(&action, &data)?;
    let accepted = json!({"accepted":true,"request_id":task.request_id});
    if task.reserve(&s.transition)? {
        tokio::spawn(crate::trace::Trace::current().scope(async move {
            let result = s.node.call(&action, data).await;
            s.transition.send_modify(|current| {
                if let Some(task) = current {
                    task.state = if result.is_ok() { "done" } else { "failed" };
                    task.presentation =
                        result.as_ref().err().and_then(crate::problem::presentation);
                    task.error = result
                        .err()
                        .map(|e| e.to_string().chars().take(400).collect());
                }
            });
        }));
    }
    Ok(accepted)
}

// A 256 KiB Compose file plus JSON escaping must fit both the local request
// and the agent packet. Keep the 64 KiB cap for all unrelated operations.
struct OperationInput(Value);
impl FromRequest<Web> for OperationInput {
    type Rejection = axum::extract::rejection::JsonRejection;
    async fn from_request(mut req: Request, state: &Web) -> Result<Self, Self::Rejection> {
        if matches!(
            req.uri().path().rsplit('/').next(),
            Some(
                "preview"
                    | "deploy"
                    | "placement-review"
                    | "placement-start"
                    | "source-access"
                    | "catalog-check"
                    | "dependency-attach"
                    | "cleanup-preview"
                    | "cleanup-run"
                    | "mcp"
            )
        ) {
            DefaultBodyLimit::max(crate::broker::MAX_PACKET - 4096).apply(&mut req);
        }
        Json::<Value>::from_request(req, state)
            .await
            .map(|Json(v)| Self(v))
    }
}

static DASHBOARD_SLOTS: Semaphore = Semaphore::const_new(6);

async fn dashboard_request(s: &Web, g: &Grant, node: &str, action: &str, data: Value) -> Response {
    let write = action == "traefik-dashboard-set";
    let allowed = || async move {
        let granted = if write {
            control::routes_owner(s, g).await
        } else {
            control::routes_read(s, g, node).await
        };
        granted && !*g.revoked.borrow() && g.expires > crate::now()
    };
    if !allowed().await {
        return error(StatusCode::FORBIDDEN, Msg("server.dashboard.denied"));
    }
    let send = |query: Value| async move {
        if node == "local" {
            s.node.call(action, query).await
        } else {
            s.fleet.call(node, action, &query).await
        }
    };
    let reply = if write {
        if data.get("request_id").is_none() {
            return error(StatusCode::BAD_REQUEST, Msg("server.operation.id"));
        }
        crate::dashboard::write(data, send).await
    } else {
        let Ok(_slot) = DASHBOARD_SLOTS.try_acquire() else {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                Msg("server.request.connections"),
            );
        };
        if data.get("resource").and_then(Value::as_str) == Some("authorize") {
            return tokio::time::timeout(
                Duration::from_secs(20),
                dashboard_session::authorize(s, g, node, &data),
            )
            .await
            .unwrap_or_else(|_| StatusCode::GATEWAY_TIMEOUT.into_response());
        }
        let Ok(result) =
            tokio::time::timeout(Duration::from_secs(20), crate::dashboard::read(&data, send))
                .await
        else {
            return StatusCode::GATEWAY_TIMEOUT.into_response();
        };
        result
    };
    // Logouts, grant revocations and group changes during a remote read
    // must take effect before returning even the last chunk to the browser.
    if !allowed().await {
        return error(StatusCode::FORBIDDEN, Msg("server.dashboard.denied"));
    }
    json_result(reply)
}

async fn call(
    State(s): State<Web>,
    Path(NodeOperation { node, action }): Path<NodeOperation>,
    h: HeaderMap,
    OperationInput(mut data): OperationInput,
) -> Response {
    let Some(g) = grant(&s, &h).await else {
        return unauthorized();
    };
    if matches!(
        action.as_str(),
        "traefik-routes" | "traefik-plan" | "traefik-apply" | "traefik-result"
    ) {
        return control::routes_request(&s, &g, &node, &action, data).await;
    }
    if matches!(
        action.as_str(),
        "traefik-dashboard" | "traefik-dashboard-set"
    ) {
        return dashboard_request(&s, &g, &node, &action, data).await;
    }
    if g.member.is_some() {
        let Ok(member) = s.auth.current_member(&g).await else {
            return unauthorized();
        };
        if member.role != "owner" {
            return control::member_call(&s, member, "node", &node, &action, data).await;
        }
    }
    // Only the owner's interactive list can display saved configuration
    // during a write. Internal inventory and grant checks need current data.
    if action == "projects" {
        data = json!({"display_pending":true});
    }
    if matches!(action.as_str(), "template-plan" | "template-apply")
        && data.get("review_expires").is_some()
    {
        return error(StatusCode::BAD_REQUEST, Msg("server.apps.plan_changed"));
    }
    if crate::ssh_admin::requires_tls(&action) && !g.origin.starts_with("https://") {
        return error(StatusCode::FORBIDDEN, Msg("server.api.ssh_access"));
    }
    if action.starts_with("ssh-terminal-") {
        let response =
            crate::ssh_terminal::request(&s.node, &s.fleet, &g, &node, &action, data).await;
        if *g.revoked.borrow() || g.expires <= crate::now() {
            return unauthorized();
        }
        return json_result(response);
    }
    if matches!(
        action.as_str(),
        "ssh-protection-plan" | "ssh-protection-apply"
    ) {
        let Some(fields) = data.as_object_mut() else {
            return error(StatusCode::BAD_REQUEST, Msg("server.api.ssh_rule"));
        };
        fields.insert("caller_ip".into(), json!(crate::trace::Trace::current().ip));
    }
    // Only the hub may dispatch an already validated managed destination.
    if action == "transfer-data" {
        return error(StatusCode::FORBIDDEN, Msg("server.api.placement"));
    }
    if action.starts_with("monitor-") || action == "app-update-check" {
        return error(StatusCode::FORBIDDEN, Msg("server.api.monitor"));
    }
    if node == "local" && action == "history" && g.member.is_none() {
        let history = s
            .node
            .metrics
            .encoded(
                data["series"].as_str().unwrap_or("host"),
                data["range"].as_i64().unwrap_or(3600),
            )
            .await;
        if *g.revoked.borrow() || g.expires <= crate::now() {
            return unauthorized();
        }
        return match history {
            Ok(encoded) => history_response(&h, encoded.tag, encoded.body),
            Err(error) => json_result(Err(error)),
        };
    }
    let assignment = if matches!(action.as_str(), "ssh-key-plan" | "ssh-key-apply") {
        match crate::ssh_identity::prepare(&s.node.db, &node, &action, &mut data).await {
            Ok(attempt) => attempt,
            Err(e) => return json_result(Err(e)),
        }
    } else {
        None
    };
    let mut response = if node != "local" {
        s.fleet.call(&node, &action, &data).await
    } else if action == "project-result" {
        s.node.project_result(&data).await
    } else if h.get("x-arivo-task").is_some_and(|v| v == "1")
        && matches!(
            action.as_str(),
            "deploy"
                | "dependency-apply"
                | "template-apply"
                | "bind-domains"
                | "lifecycle"
                | "remove-instance"
        )
    {
        s.node.write_operation(&action, data, true).await
    } else if matches!(action.as_str(), "proxy-apply" | "proxy-cancel")
        && data["background"] == true
    {
        return json_result(queue_transition(s, action, data));
    } else if action == "proxy" {
        // Never pair a completed transition with a pre-switch broker snapshot.
        let mut transition = s.transition.borrow().clone();
        if let Some(task) = &mut transition
            && let Some(message) = &task.presentation
        {
            task.error = Some(message.to_string());
        }
        s.node.call(&action, data).await.map(|mut info| {
            info["transition"] = json!(transition);
            info
        })
    } else {
        s.node.call(&action, data).await
    };
    if action == "ssh-config"
        && let Ok(view) = &mut response
        && let Some(fields) = view.as_object_mut()
    {
        // Only the hub sees the authenticated browser. Ignore any address
        // offered by a remote agent or supplied in the request payload.
        let ip = crate::trace::Trace::current()
            .ip
            .map(|ip| ip.to_canonical())
            .filter(|ip| !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast());
        fields.insert("client_ip".into(), json!(ip));
    }
    if assignment.is_some()
        && let Err(e) =
            crate::ssh_identity::finish(&s.node.db, assignment, response.as_ref().ok()).await
    {
        return json_result(Err(e));
    }
    if (action == "client-issue" || crate::ssh_admin::is_extended(&action))
        && (*g.revoked.borrow() || g.expires <= crate::now())
    {
        return unauthorized();
    }
    if action == "history"
        && let Ok(v) = &response
    {
        let encoded = serde_json::to_vec(v).unwrap_or_default();
        let etag = format!("\"{}\"", digest(&encoded));
        return history_response(&h, etag, encoded.into());
    }
    if matches!(action.as_str(), "templates" | "installed-recipe")
        && let Ok(rows) = &mut response
    {
        crate::templates::present(rows, crate::language::current());
    }
    if let Ok(rows) = &mut response {
        crate::store::present(&action, rows);
        crate::requests::present(&action, rows);
        crate::backups::present(&action, rows);
        crate::code_profiles::present(&action, rows);
        crate::services::present(&action, rows);
        crate::packages::present(&action, rows);
        crate::netchange::present(&action, rows);
        crate::ssh_admin::present(&action, rows);
        crate::dependencies::present(&action, rows);
        crate::recipes::present(&action, rows);
        crate::disks::present(&action, rows);
        crate::client_access::present(&action, rows);
        crate::personal::present(&action, rows);
        crate::runtime::deploy_review::present(&action, rows);
    }
    json_result(response)
}
fn history_response(h: &HeaderMap, etag: String, encoded: axum::body::Bytes) -> Response {
    if h.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(&etag) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
    }
    (
        [
            (header::ETAG, etag),
            (header::CONTENT_TYPE, "application/json".to_owned()),
        ],
        encoded,
    )
        .into_response()
}
async fn panel(
    State(s): State<Web>,
    Path(Operation { action }): Path<Operation>,
    h: HeaderMap,
    OperationInput(data): OperationInput,
) -> Response {
    let Some(g) = grant(&s, &h).await else {
        return unauthorized();
    };
    if action == "ssh-identities" {
        if !g.origin.starts_with("https://") {
            return error(StatusCode::FORBIDDEN, Msg("server.api.ssh_keys"));
        }
        let owner = if g.member.is_some() {
            let Ok(member) = s.auth.current_member(&g).await else {
                return unauthorized();
            };
            member.role == "owner"
        } else {
            true
        };
        let result = crate::ssh_identity::panel(&s.node.db, &g, owner, data).await;
        if *g.revoked.borrow() || g.expires <= crate::now() {
            return unauthorized();
        }
        return json_result(result);
    }
    if matches!(
        action.as_str(),
        "team" | "api-keys" | "my-access" | "inbox" | "decision" | "operations"
    ) {
        return control::manage(&s, &g, &action, data).await;
    }
    if g.member.is_some() {
        let Ok(member) = s.auth.current_member(&g).await else {
            return unauthorized();
        };
        if member.role != "owner" {
            return control::member_call(&s, member, "panel", "local", &action, data).await;
        }
    }
    // Detached instances stay local. These owner-only operations are never
    // advertised through delegated roles, API keys, MCP or fleet requests.
    if action == "ssh-identity-review" {
        if !g.origin.starts_with("https://") {
            return error(StatusCode::FORBIDDEN, Msg("server.api.ssh_review"));
        }
        let result = crate::ssh_identity::review(&s.node, &s.fleet, &g, data).await;
        if *g.revoked.borrow() || g.expires <= crate::now() {
            return unauthorized();
        }
        return json_result(result);
    }
    if matches!(action.as_str(), "ssh-alerts" | "ssh-alerts-save") {
        if action == "ssh-alerts-save" && !g.origin.starts_with("https://") {
            return error(StatusCode::FORBIDDEN, Msg("server.api.ssh_alerts"));
        }
        return json_result(crate::ssh_protection::alerts(&s.node, &s.fleet, &action, &data).await);
    }
    if action == "fleet-status" {
        return json_result(s.fleet.status().await);
    }
    if action == "removal-pending" {
        if !s.node.broker.enabled() {
            return json_result(Ok(json!({"items":[]})));
        }
        return json_result(
            s.node
                .broker
                .run(crate::broker::Task::PendingRemovals)
                .await,
        );
    }
    if action == "finish-removal" {
        return json_result(s.node.write_operation("finish-removal", data, false).await);
    }
    if maintenance::automation::handles(&action) {
        return json_result(maintenance::automation::owner(&s, &g, &action, data).await);
    }
    let mut result = panel_call(&s, Some(&g), &action, data).await;
    if let Ok(value) = &mut result {
        crate::personal::present(&action, value);
    }
    json_result(result)
}
async fn panel_call(s: &Web, grant: Option<&Grant>, action: &str, data: Value) -> Result<Value> {
    let db = &s.node.db;
    let human = || grant.ok_or_else(|| anyhow::anyhow!(Msg("server.account.owner")));
    match action {
        "software" | "scan-software" | "scan-updates" | "update-center" | "version-source"
        | "version-reminder" | "jobs" | "job-preview" | "job-save" | "job-pause" | "job-delete"
        | "job-run" | "app-update-options" | "app-update-status" | "app-update-plan"
        | "app-update-start" | "app-update-resume" | "app-update-stop" | "probe-list"
        | "probe-options" | "probe-save" | "probe-run" | "probe-delete" | "probe-pause"
        | "diagnose" => maintenance::call(s, action, data).await,
        "personal-save" | "personal-delete" | "personal-template" | "personal-templates" => {
            crate::personal::panel(&s.node, &s.fleet, action, &data).await
        }
        "infrastructure" | "infrastructure-link" => {
            crate::topology::call(&s.node, &s.fleet, action, &data, None).await
        }
        "access" => Ok(s.access.describe(&s.node)),
        "access-check" => {
            let domain = crate::util::hostname(crate::util::text(&data, "domain")?)?;
            ensure!(
                !domain.ends_with(".test") && s.access.panel_domain(domain),
                Msg("server.account.domain")
            );
            crate::routes::diagnose(domain, true).await
        }
        "access-lan" => {
            s.access
                .change_lan(&s.node, &s.auth, human()?, &data, routes(s.clone()))
                .await
        }
        "access-stage" | "access-confirm" | "access-mode" | "access-domain" | "access-ip" => {
            s.access
                .change(&s.node, &s.auth, human()?, action, &data)
                .await
        }
        "channels" | "channel-set" | "rules-set" | "test-channel" | "deliveries"
        | "retry-delivery" => s.notify.call(&s.node, action, data).await,
        "placement-review" | "placement-start" | "placement-stop" | "placements"
        | "migration-review" | "migration-start" | "migration-status" => {
            s.placements.call(&s.node, &s.fleet, action, data).await
        }
        "rollback-panel" => {
            s.node
                .broker
                .run(crate::broker::Task::Update {
                    action: crate::update::Op::Rollback,
                    track: crate::update::Track::Installed,
                    expected: data["expected"].as_str().map(str::to_owned),
                    request_id: None,
                })
                .await
        }
        "release" | "release-track" | "check-release" | "start-release" | "retry-release" => {
            s.rollout.call(action, data).await
        }
        "update-checks" => {
            if let Some(mode) = data["enabled"].as_bool() {
                db.save("check-updates", &mode).await?;
            }
            Ok(json!(
                db.load::<bool>("check-updates").await?.unwrap_or(true)
            ))
        }
        "domain-catalog" => {
            ensure!(
                data.get("node").is_none_or(|v| v.is_string()),
                Msg("server.account.server")
            );
            let node = data["node"].as_str().unwrap_or("local").to_owned();
            if node != "local" {
                let servers = s.fleet.nodes(&s.node).await?;
                ensure!(
                    servers
                        .as_array()
                        .is_some_and(|items| items.iter().any(|d| d["id"] == node)),
                    Msg("server.account.no_server")
                );
            }
            crate::catalog::call(db, &node, data).await
        }
        "settings" => Ok(db
            .load::<Value>("settings")
            .await?
            .unwrap_or_else(|| json!({}))),
        "save-settings" => {
            ensure!(
                data.is_object() && data.to_string().len() < 8192,
                Msg("server.account.settings_size")
            );
            db.save("settings", &data).await?;
            Ok(data)
        }
        "nodes" => s.fleet.nodes(&s.node).await,
        "invite" => {
            let mut result = s.fleet.manage(action, data).await?;
            let status = s.rollout.status().await.unwrap_or_default();
            result["installer"] = crate::update::installer_info(&status).await;
            Ok(result)
        }
        "revoke" | "disable-fleet" => s.fleet.manage(action, data).await,
        _ => anyhow::bail!(Msg("server.account.section")),
    }
}
async fn stream(
    State(s): State<Web>,
    Path(Server { node }): Path<Server>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let Some(g) = grant(&s, &h).await else {
        return unauthorized();
    };
    if !control::stream_allowed(&s, &g, &node, None).await {
        return error(StatusCode::FORBIDDEN, Msg("server.api.metrics"));
    }
    let mut transition = s.transition.subscribe();
    if transition
        .borrow()
        .as_ref()
        .is_some_and(ProxyTransition::running)
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(permit) = s.streams.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let member = if g.member.is_some() {
        match s.auth.current_member(&g).await {
            Ok(m) if m.role != "owner" => Some(m),
            Ok(_) => None,
            Err(_) => return unauthorized(),
        }
    } else {
        None
    };
    let all = query.get("services").is_some_and(|v| v == "1");
    let (mut rx, service_interest) = if node == "local" {
        s.node.metrics.subscribe(all)
    } else {
        match s.fleet.subscribe(&node, all).await {
            Ok(rx) => rx,
            Err(e) => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(crate::problem::payload(&e, 400)),
                )
                    .into_response();
            }
        }
    };
    let output = async_stream::stream! {
        let _hold=permit;
        let _visible=service_interest;
        loop {
            let mut item=rx.borrow_and_update().clone();
            if let Some(member)=&member {
                Arc::make_mut(&mut item).discovery=None;
                Arc::make_mut(&mut item).services.retain(|id,_|member.assignments().any(|(_,p)|p.metric_visible(&node,id)));
            }
            if item.ts>0{
                yield Ok::<_,Infallible>(Event::default().event("snapshot").json_data(item.as_ref()).unwrap());
            }
            tokio::select!{
                _=g.ended()=>break,
                _=transition.changed()=>break,
                changed=rx.changed()=>if changed.is_err(){break}
            }
        }
    };
    Sse::new(output)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(12)))
        .into_response()
}
async fn logs(
    State(s): State<Web>,
    Path(Log { node, target }): Path<Log>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    h: HeaderMap,
) -> Response {
    let Some(g) = grant(&s, &h).await else {
        return unauthorized();
    };
    if !control::stream_allowed(&s, &g, &node, Some(&target)).await {
        return error(StatusCode::FORBIDDEN, Msg("server.api.logs"));
    }
    let mut transition = s.transition.subscribe();
    if transition
        .borrow()
        .as_ref()
        .is_some_and(ProxyTransition::running)
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(permit) = s.streams.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    enum Journal {
        Here(crate::logs::Reader),
        Remote(crate::fleet::RemoteLog),
    }
    impl Journal {
        async fn next(&mut self) -> Option<Arc<crate::logs::Frame>> {
            match self {
                Self::Here(v) => v.next().await,
                Self::Remote(v) => v.next().await,
            }
        }
    }
    let selected = if let Some(hash) = query.get("container") {
        if !target.starts_with("docker:") || !crate::docker_inventory::valid_id(hash) {
            return error(StatusCode::BAD_REQUEST, Msg("server.api.container"));
        }
        format!("{target}@{hash}")
    } else {
        target.clone()
    };
    let selected = if let Some(at) = query.get("at") {
        if !query.contains_key("container")
            || at
                .parse::<i64>()
                .ok()
                .is_none_or(|t| !(1..=crate::now() + 3600).contains(&t))
        {
            return error(StatusCode::BAD_REQUEST, Msg("server.api.container_time"));
        }
        format!("{selected}~{at}")
    } else {
        selected
    };
    let source = if node == "local" {
        let reader = if matches!(target.as_str(), "server:journal" | "panel:arivo") {
            selected
        } else {
            match s.node.log_target(&selected).await {
                Ok(value) => value,
                Err(e) => {
                    return (
                        StatusCode::NOT_FOUND,
                        Json(crate::problem::payload(&e, 400)),
                    )
                        .into_response();
                }
            }
        };
        s.node
            .logs
            .subscribe(&s.node.broker, &reader)
            .await
            .map(Journal::Here)
    } else {
        s.fleet.log(&node, &selected).await.map(Journal::Remote)
    };
    let mut reader = match source {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(crate::problem::payload(&e, 400)),
            )
                .into_response();
        }
    };
    let output = async_stream::stream! {
        let _hold=permit;
        let mut access=tokio::time::interval(Duration::from_secs(10));
        access.tick().await;
        loop {
            let item=tokio::select!{
                _=access.tick(), if g.member.is_some()=> {
                    if !control::stream_allowed(&s,&g,&node,Some(&target)).await {break;}
                    continue
                },
                _=g.ended()=>break,
                _=transition.changed()=>break,
                item=reader.next()=>item
            };
            let Some(frame)=item else{break};
            yield Ok::<_,Infallible>(Event::default().event("logs").json_data(frame.as_ref()).unwrap());
            if frame.end{break}
        }
    };
    Sse::new(output)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(8)))
        .into_response()
}
async fn webhook(
    State(s): State<Web>,
    Path((node, key)): Path<(String, String)>,
    h: HeaderMap,
    bytes: axum::body::Bytes,
) -> Response {
    // Authenticate the original, unmodified bytes on the machine that owns
    // this hook. Only the provider's signature headers cross the mTLS link.
    let result = if node == "local" {
        s.node.webhook(&key, &h, &bytes).await
    } else {
        let forwarded = crate::deploy::forward_push(&key, &h, &bytes);
        s.fleet.call(&node, "git-push", &forwarded).await
    };
    match result {
        Ok(v) if v["queued"] == true => (StatusCode::ACCEPTED, Json(v)).into_response(),
        Ok(v) if v["failed"] == true => StatusCode::CONFLICT.into_response(),
        Ok(v) => Json(v).into_response(),
        Err(_) => StatusCode::FORBIDDEN.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_burst_of_page_imports_waits_for_capacity_without_queueing_api_calls() -> Result<()> {
        use tower::ServiceExt;
        let (_dir, web, _socket) = maintenance::web_fixture().await?;
        let router = routes(web.clone());
        let send = |method: &str, path: &str, host: &str| {
            router.clone().oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::HOST, host)
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let host = "127.0.0.1:0";
        // Hold the only worker, as when resolving the proxy peer for the access log.
        let worker = web.connections.try_acquire()?;
        let imports = futures_util::future::join_all((0..160).map(|i| {
            send(
                "GET",
                ["/", "/app.js", "/style.css", "/i18n/registry.json"][i % 4],
                host,
            )
        }));
        tokio::pin!(imports);
        assert!(futures_util::poll!(&mut imports).is_pending());
        for (method, path) in [
            ("POST", "/api/v1/auth/status"),
            ("GET", "/api/v1/nodes/local/stream"),
            ("GET", "/unknown.js"),
            ("POST", "/app.js"),
        ] {
            assert_eq!(
                send(method, path, host).await?.status(),
                StatusCode::TOO_MANY_REQUESTS
            );
        }
        drop(worker);
        for result in tokio::time::timeout(Duration::from_secs(3), imports).await? {
            let response = result?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                "nosniff"
            );
        }
        assert_eq!(
            send("HEAD", "/app.js", "wrong.test").await?.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send("HEAD", "/app.js", host).await?.status(),
            StatusCode::OK
        );
        Ok(())
    }

    #[tokio::test]
    async fn recovery_codes_do_not_replace_unknown_outcomes_or_leak_internal_causes() -> Result<()>
    {
        let response = json_result(Err(
            anyhow::anyhow!("internal-only").context(crate::backups::reconfirm())
        ));
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 4096).await?;
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?,
            json!({"error":crate::backups::RECONFIRM,"code":"backup_reconfirm"})
        );
        let unknown = anyhow::Error::new(crate::broker::MissingMutationReply)
            .context(crate::problem::TASK_PENDING.describe("internal-only"));
        let response = json_result(Err(unknown));
        let body = axum::body::to_bytes(response.into_body(), 4096).await?;
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?,
            json!({"state":"unknown","code":"task_pending","error":crate::broker::MissingMutationReply.to_string()})
        );
        Ok(())
    }

    #[test]
    fn proxy_transition_is_single_flight_and_progress_contains_no_plan_or_ticket() -> Result<()> {
        let id = uuid::Uuid::new_v4().to_string();
        let apply = json!({
            "request_id": id, "key": "a".repeat(64), "engine": "traefik",
            "acknowledged": true, "background": true,
        });
        let cancel = json!({
            "request_id": uuid::Uuid::new_v4().to_string(),
            "ticket": uuid::Uuid::new_v4().simple().to_string(), "background": true,
        });
        let (tx, mut observer) = watch::channel(None);
        assert!(ProxyTransition::new("proxy-apply", &apply)?.reserve(&tx)?);
        assert!(observer.borrow_and_update().as_ref().unwrap().running());
        assert!(!ProxyTransition::new("proxy-apply", &apply)?.reserve(&tx)?);
        let mut changed = apply.clone();
        changed["engine"] = json!("caddy");
        assert!(
            ProxyTransition::new("proxy-apply", &changed)?
                .reserve(&tx)
                .is_err()
        );
        assert!(
            ProxyTransition::new("proxy-cancel", &cancel)?
                .reserve(&tx)
                .is_err()
        );
        assert!(!observer.has_changed()?);
        assert_eq!(
            json!(*tx.borrow()),
            json!({
                "request_id":id, "action":"proxy-apply", "engine":"traefik",
                "state":"running", "error":null,
            })
        );
        tx.send_modify(|current| current.as_mut().unwrap().state = "done");
        assert!(!ProxyTransition::new("proxy-apply", &apply)?.reserve(&tx)?);
        assert!(!tx.borrow().as_ref().unwrap().running());
        assert!(ProxyTransition::new("proxy-cancel", &cancel)?.reserve(&tx)?);
        assert_eq!(
            json!(*tx.borrow()),
            json!({
                "request_id":cancel["request_id"], "action":"proxy-cancel",
                "engine":null, "state":"running", "error":null,
            })
        );
        Ok(())
    }

    #[test]
    fn http2_authority_is_canonical_but_ambiguous_hosts_are_rejected() -> Result<()> {
        let mut h2 = axum::http::Request::builder()
            .uri("https://192.168.10.8:8731/api/v1/auth/status")
            .version(axum::http::Version::HTTP_2)
            .body(Body::empty())?;
        assert_eq!(
            normalize_host(&mut h2).as_deref(),
            Some("192.168.10.8:8731")
        );
        assert_eq!(h2.headers()[header::HOST], "192.168.10.8:8731");
        h2.headers_mut()
            .insert(header::HOST, "other.example.test".parse()?);
        assert!(normalize_host(&mut h2).is_none());
        let mut legacy = axum::http::Request::builder()
            .uri("/")
            .header(header::HOST, "LOCALHOST:8731")
            .body(Body::empty())?;
        assert_eq!(
            normalize_host(&mut legacy).as_deref(),
            Some("localhost:8731")
        );
        legacy
            .headers_mut()
            .append(header::HOST, "localhost:8731".parse()?);
        assert!(normalize_host(&mut legacy).is_none());
        Ok(())
    }
}
