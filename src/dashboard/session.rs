//! An Arivo tab may hand a read-only view to one active local Dashboard
//! domain. The parent session never leaves the panel origin. Each navigation
//! consumes a short-lived POST code. Reads need both the document key and a
//! host-only cookie, and are checked against the parent grant and live rule.
use super::{DASHBOARD_SLOTS, Grant, Web, control, json_result};
use crate::{
    language::{Language, Msg},
    util::{digest, field, hostname, random_token, secure_eq},
};
use axum::{
    body::to_bytes,
    extract::Request,
    http::{HeaderMap, Method, StatusCode, header},
    response::{Html, IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

const DENIED: Msg = Msg("server.dashboard.denied");
const CODE_LIFE: Duration = Duration::from_secs(30);
const VIEW_LIFE: Duration = Duration::from_secs(1800);
const MAX_VIEWS: usize = 128;
const MAX_PER_ACCOUNT: usize = 16;

#[derive(Clone)]
struct Binding {
    grant: Grant,
    panel: String,
    host: String,
    id: String,
    language: Language,
}

impl Binding {
    fn valid(&self, panel: &str) -> bool {
        self.panel == panel
            && self.grant.origin == format!("https://{panel}")
            && self.grant.expires > crate::now()
            && !*self.grant.revoked.borrow()
            && self.grant.revoked.has_changed().is_ok()
    }
    async fn allowed(&self, web: &Web) -> bool {
        self.valid(&web.access.canonical_domain())
            && control::routes_read(web, &self.grant, "local").await
            && self.valid(&web.access.canonical_domain())
    }
    // Both sides of the navigation check the actual binding. A route may
    // have been removed or given a different host since the previous POST.
    async fn verified(&self, web: &Web) -> bool {
        self.allowed(web).await
            && web
                .node
                .call(
                    "traefik-dashboard",
                    json!({"resource":"status","site":self.scope()}),
                )
                .await
                .is_ok_and(|v| v["dashboard"] == true)
            && self.allowed(web).await
    }
    fn scope(&self) -> Value {
        json!({"host":self.host,"id":self.id,"panel":self.panel})
    }
}

enum Step {
    Panel,
    Domain,
    Open(String),
}

struct Entry {
    binding: Binding,
    expiry: Instant,
    step: Step,
}
#[derive(Default)]
pub(super) struct Views(Mutex<HashMap<String, Entry>>);

fn token(v: &str) -> bool {
    v.len() == 43
        && v.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

fn once<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn cookie_name(key: &str) -> String {
    format!("__Host-arivo-view-{}", &digest(key)[..24])
}

impl Views {
    fn entries(&self, panel: &str) -> Option<std::sync::MutexGuard<'_, HashMap<String, Entry>>> {
        let mut entries = self.0.lock().ok()?;
        let now = Instant::now();
        entries.retain(|_, entry| entry.expiry > now && entry.binding.valid(panel));
        Some(entries)
    }

    fn issue(&self, binding: Binding, step: Step) -> Option<String> {
        let mut entries = self.entries(&binding.panel)?;
        if entries.len() >= MAX_VIEWS
            || !binding.valid(&binding.panel)
            || entries
                .values()
                .filter(|e| e.binding.grant.member == binding.grant.member)
                .count()
                >= MAX_PER_ACCOUNT
        {
            return None;
        }
        let key = random_token(32);
        let life = if matches!(step, Step::Open(_)) {
            VIEW_LIFE
        } else {
            CODE_LIFE
        };
        entries.insert(
            digest(&key),
            Entry {
                binding,
                step,
                expiry: Instant::now() + life,
            },
        );
        Some(key)
    }

    fn take(&self, panel: &str, host: &str, code: &str, relay: bool) -> Option<Binding> {
        if !token(code) {
            return None;
        }
        let mut entries = self.entries(panel)?;
        let hash = digest(code);
        let e = entries.get(&hash)?;
        match (&e.step, relay) {
            (Step::Panel, true) if host == e.binding.panel => (),
            (Step::Domain, false) if host == e.binding.host => (),
            _ => return None,
        }
        entries.remove(&hash).map(|e| e.binding)
    }

    fn find(&self, panel: &str, host: &str, headers: &HeaderMap) -> Option<Binding> {
        let key = once(headers, "x-arivo-view").filter(|v| token(v))?;
        let entries = self.entries(panel)?;
        let entry = entries.get(&digest(key))?;
        let Step::Open(expected) = &entry.step else {
            return None;
        };
        if entry.binding.host != host {
            return None;
        }
        let name = cookie_name(key);
        let mut values = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|v| v.trim().split_once('='))
            .filter_map(|(n, v)| (n == name).then_some(v));
        let cookie = values.next()?;
        (values.next().is_none() && token(cookie) && secure_eq(&digest(cookie), expected))
            .then(|| entry.binding.clone())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    resource: String,
    id: uuid::Uuid,
}

pub(super) async fn authorize(s: &Web, g: &Grant, node: &str, data: &Value) -> Response {
    let Ok(input) = serde_json::from_value::<Launch>(data.clone()) else {
        return denied();
    };
    let panel = s.access.canonical_domain();
    if node != "local"
        || input.resource != "authorize"
        || input.id.is_nil()
        || hostname(&panel).is_err()
        || g.origin != format!("https://{panel}")
    {
        return denied();
    }
    let id = input.id.to_string();
    let Ok(site) = s
        .node
        .call(
            "traefik-dashboard",
            json!({"resource":"site","id":id,"panel":panel}),
        )
        .await
    else {
        return denied();
    };
    let Ok(name) = hostname(field(&site, "host")) else {
        return denied();
    };
    let bound = Binding {
        host: name.to_owned(),
        panel,
        id,
        grant: g.clone(),
        language: crate::language::current(),
    };
    if s.access.panel_domain(&bound.host) || !bound.allowed(s).await {
        return denied();
    }
    let Some(code) = s.dashboards.issue(bound, Step::Panel) else {
        return super::error(StatusCode::TOO_MANY_REQUESTS, Msg("server.dashboard.busy"));
    };
    json_result(Ok(json!({"code":code})))
}

fn denied() -> Response {
    (
        StatusCode::FORBIDDEN,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        DENIED.to_string(),
    )
        .into_response()
}

// The form has only a single base64url field, so no optional parameters,
// encoded names, duplicate codes or arbitrary navigation targets are accepted.
async fn code(req: Request) -> Option<String> {
    if req.uri().query().is_some()
        || req.method() != Method::POST
        || once(req.headers(), "content-type")? != "application/x-www-form-urlencoded"
    {
        return None;
    }
    let body = tokio::time::timeout(Duration::from_secs(5), to_bytes(req.into_body(), 64))
        .await
        .ok()?
        .ok()?;
    let value = std::str::from_utf8(&body).ok()?.strip_prefix("code=")?;
    token(value).then(|| value.to_owned())
}

fn document(body: String, csp: String, policy: &'static str) -> Response {
    (
        [
            ("content-security-policy", csp.as_str()),
            ("x-frame-options", "DENY"),
            ("referrer-policy", policy),
            ("x-content-type-options", "nosniff"),
            ("cache-control", "no-store"),
            ("cross-origin-resource-policy", "same-origin"),
            ("cross-origin-opener-policy", "same-origin"),
        ],
        Html(body),
    )
        .into_response()
}

pub(super) async fn relay(s: &Web, host: &str, req: Request) -> Response {
    let panel = s.access.canonical_domain();
    // With no-referrer, the browser may serialize the form Origin as null.
    // The top-level request must still be a same-origin browser navigation.
    if panel.is_empty()
        || host != panel
        || once(req.headers(), "sec-fetch-site") != Some("same-origin")
        || once(req.headers(), "sec-fetch-dest") != Some("document")
        || !once(req.headers(), "origin")
            .is_some_and(|o| o == "null" || o == format!("https://{panel}"))
    {
        return denied();
    }
    let Some(token) = code(req).await else {
        return denied();
    };
    let Some(binding) = s.dashboards.take(&panel, host, &token, true) else {
        return denied();
    };
    let Ok(_slot) = DASHBOARD_SLOTS.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    if !binding.verified(s).await {
        return denied();
    }
    let target = format!("https://{}", binding.host);
    let Some(next) = s.dashboards.issue(binding, Step::Domain) else {
        return denied();
    };
    let nonce = random_token(24);
    document(
        format!(
            r#"<!doctype html><meta charset="utf-8"><title>Traefik Dashboard</title><form method="post" action="{target}/traefik-view"><input type="hidden" name="code" value="{next}"></form><script nonce="{nonce}">document.forms[0].submit()</script>"#
        ),
        format!(
            "default-src 'none'; script-src 'nonce-{nonce}'; frame-ancestors 'none'; base-uri 'none'; form-action {target}/traefik-view"
        ),
        "strict-origin",
    )
}

// The official bundle runs with an opaque origin and no access to the
// viewer's memory, cookies, panel data or network.
pub(super) fn frame() -> Response {
    let nonce = random_token(24);
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}' blob:; style-src 'unsafe-inline'; img-src data: blob:; font-src data: blob:; connect-src 'none'; frame-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'; sandbox allow-scripts"
    );
    let script = include_str!("frame.js");
    ([
        ("content-security-policy",policy.as_str()),("x-frame-options","SAMEORIGIN"),
        ("referrer-policy","no-referrer"),("x-content-type-options","nosniff"),("cache-control","no-store"),
    ],Html(format!(r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Traefik Dashboard</title><body><div id="root"></div><script nonce="{nonce}">{script}</script></body></html>"#))).into_response()
}

fn open(s: &Views, binding: Binding) -> Response {
    let language = binding.language;
    let cookie = random_token(32);
    let remaining = (binding.grant.expires - crate::now()).clamp(0, VIEW_LIFE.as_secs() as i64);
    let Some(key) = s.issue(binding, Step::Open(digest(&cookie))) else {
        return denied();
    };
    let nonce = random_token(24);
    let labels = json!({
        "title":language.format("dashboard.title",&json!({})),
        "loading":language.format("dashboard.loading",&json!({})),
        "denied":language.format("dashboard.denied",&json!({})),
        "retry":language.format("action.retry",&json!({})),
    })
    .to_string()
    .replace('<', "\\u003c");
    let script = include_str!("../../web/traefik-view.js");
    let entry = include_str!("hosted.js");
    let style = include_str!("../../web/traefik.css");
    let tag = language.tag();
    let mut res = document(
        format!(
            r#"<!doctype html><html lang="{tag}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Traefik Dashboard</title><style nonce="{nonce}">{style}</style><body><main id="dashboard-host"></main><script type="module" nonce="{nonce}">{script}
{entry}
hostedDashboard("{key}",{labels});
</script></body></html>"#
        ),
        format!(
            "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; frame-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        ),
        "no-referrer",
    );
    let value = format!(
        "{}={cookie}; Path=/; Max-Age={remaining}; Secure; HttpOnly; SameSite=Strict",
        cookie_name(&key)
    );
    res.headers_mut()
        .insert(header::SET_COOKIE, value.parse().expect("base64url cookie"));
    res
}

pub(super) async fn hosted(s: &Web, host: &str, peer: Option<IpAddr>, req: Request) -> Response {
    // Managed Traefik connects to the private IPv4 listener. A loopback
    // peer alone is never authorization: verify the exact host, grant,
    // rule and read-only route as well, even after an upstream change.
    let panel = s.access.canonical_domain();
    if hostname(&panel).is_err()
        || hostname(host).is_err()
        || s.access.panel_domain(host)
        || peer != Some(std::net::Ipv4Addr::LOCALHOST.into())
        || req.extensions().get::<super::TlsListener>().is_some()
        || req.extensions().get::<super::HttpIpListener>().is_some()
        || req.uri().query().is_some()
        || once(req.headers(), "x-forwarded-proto") != Some("https")
        || once(req.headers(), "x-forwarded-host") != Some(host)
    {
        return denied();
    }
    if req.uri().path() == "/traefik-frame" {
        return if req.method() == Method::GET
            && s.dashboards.entries(&panel).is_some_and(|entries| {
                entries
                    .values()
                    .any(|e| matches!(e.step, Step::Open(_)) && e.binding.host == host)
            }) {
            frame()
        } else {
            denied()
        };
    }
    let Ok(_slot) = DASHBOARD_SLOTS.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    if req.uri().path() == "/traefik-view" {
        if once(req.headers(), "origin") != Some(format!("https://{panel}").as_str())
            || once(req.headers(), "sec-fetch-dest") != Some("document")
        {
            return denied();
        }
        let Some(token) = code(req).await else {
            return denied();
        };
        let Some(binding) = s.dashboards.take(&panel, host, &token, false) else {
            return denied();
        };
        if !binding.verified(s).await {
            return denied();
        }
        return open(&s.dashboards, binding);
    }
    if req.method() != Method::POST
        || req.uri().path() != "/traefik-read"
        || once(req.headers(), "origin") != Some(format!("https://{host}").as_str())
        || once(req.headers(), "sec-fetch-site") != Some("same-origin")
        || once(req.headers(), "content-type") != Some("application/json")
    {
        return denied();
    }
    let (parts, body) = req.into_parts();
    let Some(bound) = s.dashboards.find(&panel, host, &parts.headers) else {
        return denied();
    };
    if !bound.allowed(s).await {
        return denied();
    }
    let Ok(Ok(bytes)) = tokio::time::timeout(Duration::from_secs(5), to_bytes(body, 4096)).await
    else {
        return denied();
    };
    let Ok(input) = serde_json::from_slice::<Value>(&bytes) else {
        return denied();
    };
    if input == json!({"resource":"close"}) {
        let Some(key) = once(&parts.headers, "x-arivo-view") else {
            return denied();
        };
        if s.dashboards
            .entries(&panel)
            .and_then(|mut entries| entries.remove(&digest(key)))
            .is_none()
        {
            return denied();
        }
        let cookie = format!(
            "{}=; Path=/; Max-Age=0; Secure; HttpOnly; SameSite=Strict",
            cookie_name(key)
        );
        return (
            StatusCode::NO_CONTENT,
            [
                (header::SET_COOKIE, cookie.as_str()),
                (header::CACHE_CONTROL, "no-store"),
            ],
        )
            .into_response();
    }
    let send = |mut query: Value| {
        query["site"] = bound.scope();
        s.node.call("traefik-dashboard", query)
    };
    let reply = crate::dashboard::read(&input, send).await;
    // A close, a view expiry or a parent change can race an upstream read.
    if !bound.allowed(s).await || s.dashboards.find(&panel, host, &parts.headers).is_none() {
        return denied();
    }
    if let Err(error) = &reply {
        return if crate::problem::detail(error).key == crate::dashboard::REFRESHING.0 {
            StatusCode::TOO_MANY_REQUESTS.into_response()
        } else {
            denied()
        };
    }
    let mut res = json_result(reply);
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(
        "cross-origin-resource-policy",
        "same-origin".parse().unwrap(),
    );
    h.insert(
        "content-security-policy",
        "default-src 'none'; frame-ancestors 'none'"
            .parse()
            .unwrap(),
    );
    res
}

#[cfg(test)]
#[path = "session/tests.rs"]
mod tests;
