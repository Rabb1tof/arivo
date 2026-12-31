//! Optional incoming HTTP history. Keep query strings, cookies, arbitrary paths,
//! credentials and request bodies out of the structured store.
use crate::{
    broker::{Client, Task},
    language::Msg,
    now,
    store::Store,
    util::field,
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

#[path = "request_agent.rs"]
mod agent;
#[path = "proxy_requests.rs"]
pub mod proxy;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub panel: bool,
    pub proxy: bool,
    pub identify: bool,
    pub user_agent: bool,
    // Preserve the revision of policies from agents predating this switch.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub user_agent_raw: bool,
    pub network: bool,
    pub full_ip: bool,
    pub days: i64,
    pub mib: i64,
    pub projects: Vec<String>,
    pub domains: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            panel: true,
            proxy: false,
            identify: false,
            user_agent: false,
            user_agent_raw: false,
            network: false,
            full_ip: false,
            days: 7,
            mib: 100,
            projects: vec![],
            domains: vec![],
        }
    }
}
impl Settings {
    fn extends_retention(&self, previous: &Self) -> bool {
        self.days >= previous.days
            && self.mib >= previous.mib
            && *self
                == Self {
                    days: self.days,
                    mib: self.mib,
                    ..previous.clone()
                }
    }

    fn revision(&self) -> Result<String> {
        Ok(crate::util::digest(serde_json::to_vec(self)?))
    }
    pub(crate) fn check_save(&self, data: &Value, delegated: bool) -> Result<(Self, bool)> {
        let next: Self = serde_json::from_value(data["settings"].clone())
            .map_err(|error| crate::language::Msg("server.request.settings").because(error))?;
        next.validate()?;
        ensure!(
            data["confirm"] == true,
            crate::language::Msg("server.request.retention")
        );
        let reset = (self.full_ip && !next.full_ip)
            || (self.identify && !next.identify)
            || (self.network && !next.network)
            || (self.user_agent && !next.user_agent);
        let remove_headers = self.user_agent_raw && !next.user_agent_raw;
        ensure!(
            !delegated || (!self.user_agent_raw && !next.user_agent_raw),
            crate::language::Msg("server.request.raw_owner")
        );
        if reset
            || delegated
            || data.get("revision").is_some()
            || self.user_agent_raw != next.user_agent_raw
        {
            ensure!(
                data["revision"] == self.revision()?,
                crate::language::Msg("server.request.review")
            );
        }
        ensure!(
            !reset || data["clear_history"] == true,
            crate::language::Msg("server.request.confirm_reset")
        );
        ensure!(
            !remove_headers || reset || data["clear_agent_headers"] == true,
            crate::language::Msg("server.request.remove_headers")
        );
        Ok((next, reset))
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=90).contains(&self.days) && (1..=1024).contains(&self.mib),
            crate::language::Msg("server.request.limits")
        );
        ensure!(
            !self.enabled || self.panel || self.proxy,
            crate::language::Msg("server.request.sources")
        );
        ensure!(
            !self.user_agent_raw || self.enabled && self.user_agent,
            crate::language::Msg("server.request.raw_requirements")
        );
        ensure!(
            self.projects.len() <= 128 && self.projects.iter().all(|v| crate::deploy::slug(v)),
            crate::language::Msg("server.request.projects")
        );
        ensure!(
            self.domains.len() <= 128
                && self
                    .domains
                    .iter()
                    .all(|v| crate::util::hostname(v).is_ok()),
            crate::language::Msg("server.request.domains")
        );
        Ok(())
    }
    fn accepts(&self, event: &Event) -> bool {
        if !self.enabled {
            return false;
        }
        if event.origin == "panel" {
            return self.panel;
        }
        self.proxy && selected(event, &self.projects, &self.domains)
    }
}

fn selected(event: &Event, projects: &[String], domains: &[String]) -> bool {
    let project = event.instance.split(':').next().unwrap_or_default();
    (projects.is_empty() || projects.iter().any(|name| name == project))
        && (domains.is_empty() || !event.port_route && domains.contains(&event.host))
        && (event.instance != "@unknown" || projects.is_empty() && domains.is_empty())
}

// Bound the result after selection. Never send capture options, raw headers
// or access grants as part of the reader's project/domain predicate.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProxyFilter {
    projects: Vec<String>,
    domains: Vec<String>,
    through: i64,
}
impl ProxyFilter {
    fn accepts(&self, event: &Event) -> bool {
        event.ts > self.through && selected(event, &self.projects, &self.domains)
    }
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Event {
    pub ts: i64,
    pub origin: String,
    pub peer: String,
    pub client: String,
    pub peer_port: Option<u16>,
    pub trusted_proxy: bool,
    pub host: String,
    pub address: String,
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub port_route: bool,
    pub instance: String,
    pub backend: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub backend_observed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub log_target: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub log_container: String,
    pub protocol: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub upstream: Option<u16>,
    pub duration_ms: u64,
    pub actor: String,
    pub user_agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_details: Option<agent::Details>,
    #[serde(skip_serializing_if = "String::is_empty")]
    user_agent_raw: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    user_agent_hidden: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub asset: String,
    pub stage: String,
    pub reason: String,
    pub network: String,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    labels: std::collections::BTreeMap<String, String>,
}

impl Event {
    // Store bounded labels only for fields explicitly produced by Arivo.
    // These are display hints. Filtering always uses the source record.
    fn label(&mut self, field: &str, message: Msg) -> String {
        self.labels.insert(field.to_owned(), message.0.to_owned());
        message.english()
    }

    fn unknown_client(&mut self) {
        self.user_agent = self.label("user_agent", Msg("server.request.other"));
    }

    fn limit_labels(&mut self) {
        self.labels.retain(|field, key| {
            let present = match field.as_str() {
                "device" | "kind" => self.agent_details.is_some(),
                "network" => !self.network.is_empty(),
                "stage" => !self.stage.is_empty(),
                "reason" => !self.reason.is_empty(),
                "user_agent" => !self.user_agent.is_empty(),
                _ => false,
            };
            present
                && key.starts_with("server.request.")
                && key.len() <= 96
                && Msg::known(key).is_some()
        });
    }
}
pub(crate) fn present(action: &str, data: &mut Value) {
    if action == "access-log-settings" && data.is_object() {
        let notice = Warning::from_reply(data);
        if !notice.messages.is_empty() {
            *data = notice.attach(data.take());
        } else if let Some(fields) = data.as_object_mut() {
            fields.remove("warning_keys");
        }
        return;
    }
    if !matches!(action, "access-log" | "access-log-full") {
        return;
    }
    let Some(rows) = data.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    for row in rows {
        let mut display = Value::Null;
        for field in ["stage", "reason", "kind", "device", "network", "user_agent"] {
            if let Some(key) = row["labels"][field].as_str()
                && key.starts_with("server.request.")
                && let Some(message) = Msg::known(key)
            {
                display[field] = json!(message.to_string());
            }
        }
        if !display.is_null() {
            row["display"] = display;
        }
    }
}
// Basic recognition never stores arbitrary text, URLs or header values.
// The order matters: a crawler can also include browser compatibility tokens.
const CLIENTS: &[(&str, &str)] = &[
    ("googlebot", "Googlebot"),
    ("googleother", "GoogleOther"),
    ("adsbot-google", "AdsBot-Google"),
    ("bingbot", "Bingbot"),
    ("yandexbot", "YandexBot"),
    ("yandeximages", "YandexImages"),
    ("duckduckbot", "DuckDuckBot"),
    ("baiduspider", "Baiduspider"),
    ("petalbot", "PetalBot"),
    ("applebot", "Applebot"),
    ("bytespider", "Bytespider"),
    ("facebookexternalhit", "FacebookExternalHit"),
    ("meta-externalagent", "Meta-ExternalAgent"),
    ("telegrambot", "TelegramBot"),
    ("discordbot", "Discordbot"),
    ("twitterbot", "Twitterbot"),
    ("whatsapp", "WhatsApp"),
    ("slackbot", "Slackbot"),
    ("linkedinbot", "LinkedInBot"),
    ("ahrefsbot", "AhrefsBot"),
    ("semrushbot", "SemrushBot"),
    ("mj12bot", "MJ12bot"),
    ("gptbot", "GPTBot"),
    ("oai-searchbot", "OAI-SearchBot"),
    ("chatgpt-user", "ChatGPT-User"),
    ("claudebot", "ClaudeBot"),
    ("claude-user", "Claude-User"),
    ("perplexitybot", "PerplexityBot"),
    ("uptime-kuma", "Uptime-Kuma"),
    ("uptimerobot", "UptimeRobot"),
    ("go-http-client", "Go-HTTP-Client"),
    ("prometheus", "Prometheus"),
    ("kube-probe", "kube-probe"),
    ("python-requests", "python-requests"),
    ("python-urllib", "Python-urllib"),
    ("python-httpx", "python-httpx"),
    ("aiohttp", "aiohttp"),
    ("postmanruntime", "Postman"),
    ("curl", "curl"),
    ("wget", "Wget"),
    ("okhttp", "OkHttp"),
    ("headlesschrome", "HeadlessChrome"),
    ("firefox", "Firefox"),
    ("fxios", "Firefox"),
    ("edgios/", "Edge"),
    ("edga/", "Edge"),
    ("edg/", "Edge"),
    ("samsungbrowser/", "Samsung Internet"),
    ("yabrowser/", "Яндекс Браузер"),
    ("vivaldi/", "Vivaldi"),
    ("chromium/", "Chromium"),
    ("opr/", "Opera"),
    ("chrome", "Chrome"),
    ("crios", "Chrome"),
    ("safari", "Safari"),
    ("spider", "Spider"),
    ("crawler", "Crawler"),
    ("bot", "Bot"),
];
pub(super) fn claimed(raw: &str) -> Option<&'static str> {
    let value = raw
        .chars()
        .take(768)
        .collect::<String>()
        .to_ascii_lowercase();
    if value.trim().is_empty() {
        return Some("");
    }
    CLIENTS
        .iter()
        .find(|(marker, _)| value.contains(marker))
        .map(|(_, label)| *label)
}
#[derive(Clone, Copy)]
pub(crate) struct Denial(pub Msg);
pub(crate) fn reject(
    mut response: axum::response::Response,
    reason: Msg,
) -> axum::response::Response {
    response.extensions_mut().insert(Denial(reason));
    response
}
fn describe_result(event: &mut Event) {
    if event.status < 400 {
        return;
    }
    let application = event.origin != "panel" && event.upstream == Some(event.status);
    if event.stage.is_empty() {
        event.stage = match event.origin.as_str() {
            "panel" => event.label("stage", Msg("server.request.panel")),
            _ if application => event.label("stage", Msg("server.request.application")),
            "traefik" if event.upstream.is_none() => "Traefik".into(),
            "caddy" if event.upstream.is_none() => {
                event.label("stage", Msg("server.request.caddy"))
            }
            _ => event.label("stage", Msg("server.request.proxy")),
        };
    }
    if !event.reason.is_empty() {
        return;
    }
    let key = match event.status {
        401 if event.origin == "panel" => "server.request.session",
        401 => "server.request.auth",
        403 if application => "server.request.app_denied",
        403 => "server.request.forbidden",
        404 => "server.request.not_found",
        405 => "server.request.method",
        413 => "server.request.too_large",
        429 => "server.request.throttled",
        502..=504 => "server.request.failed",
        _ => "server.request.status",
    };
    event.reason = event.label("reason", Msg(key));
}

fn mask(ip: &str) -> String {
    match ip.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, c, _] = ip.octets();
            format!("{a}.{b}.{c}.×")
        }
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:…")
        }
        _ if ip.contains('×') || ip.ends_with('…') => ip.to_owned(),
        _ => String::new(),
    }
}
impl Event {
    // Resolve only the backend actually observed by the gateway. A later
    // route, a namesake, or an address reused after the request is not evidence.
    fn pin_source(&mut self, items: &[crate::services::Service]) {
        let Ok(socket) = self.backend.parse::<std::net::SocketAddr>() else {
            return;
        };
        if !self.backend_observed || self.instance == "@unknown" || self.instance.is_empty() {
            return;
        }
        let candidates = items.iter().filter(|s| {
            s.running
                && (s.managed_by.as_deref() == Some(&self.instance)
                    || self.instance.strip_prefix("@http:") == Some(&s.id))
        });
        let mut matched = candidates.filter_map(|s| {
            let d = s.docker.as_ref()?;
            let start = field(d, "started")
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_second();
            if start >= self.ts {
                return None;
            }
            let internal = d["addresses"]
                .as_array()
                .is_some_and(|ips| ips.iter().any(|ip| ip == &socket.ip().to_string()));
            let published = d["ports"].as_array().is_some_and(|ports| {
                ports.iter().any(|p| {
                    p["protocol"] == "tcp"
                        && p["host"] == socket.port()
                        && field(p, "address")
                            .parse::<std::net::IpAddr>()
                            .is_ok_and(|ip| {
                                ip == socket.ip()
                                    || (ip.is_unspecified()
                                        && socket.ip().is_loopback()
                                        && ip.is_ipv4() == socket.is_ipv4())
                            })
                })
            });
            let hash = field(d, "id");
            ((internal || published) && crate::docker_inventory::valid_id(hash))
                .then_some((s.id.as_str(), hash))
        });
        if let Some((id, hash)) = matched.next()
            && matched.next().is_none()
        {
            self.log_target = id.into();
            self.log_container = hash.into();
        }
    }

    fn clean(&mut self, options: &Settings) {
        self.limit_agent(options.user_agent, options.user_agent_raw);
        if !options.identify {
            self.actor.clear();
        }
        self.labels.remove("network");
        self.network = if options.network {
            match self.client.parse::<IpAddr>() {
                Ok(ip) if ip.is_loopback() => self.label("network", Msg("server.request.local")),
                Ok(IpAddr::V4(ip)) if ip.is_private() || ip.is_link_local() => {
                    self.label("network", Msg("server.request.private"))
                }
                Ok(IpAddr::V6(ip)) if ip.is_unique_local() || ip.is_unicast_link_local() => {
                    self.label("network", Msg("server.request.private"))
                }
                Ok(_) => self.label("network", Msg("server.request.public")),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        self.limit_labels();
        if !options.full_ip {
            self.peer = mask(&self.peer);
            self.client = mask(&self.client);
        }
    }
}

tokio::task_local! {static ATTRIBUTION:RefCell<(String,Option<IpAddr>)>;}
pub fn identity(value: &str) {
    let _ = ATTRIBUTION.try_with(|a| a.borrow_mut().0 = value.chars().take(80).collect());
}
pub fn trusted(ip: IpAddr) {
    let _ = ATTRIBUTION.try_with(|a| a.borrow_mut().1 = Some(ip));
}
pub async fn capture<F: Future<Output = axum::response::Response>>(
    log: &Journal,
    mut event: Event,
    f: F,
) -> axum::response::Response {
    // A long-running request carries metadata for the policy in force at
    // admission. Do not revive it after a purge or a change in permissions.
    let generation = log.active.read().unwrap().generation;
    let begin = std::time::Instant::now();
    ATTRIBUTION
        .scope(RefCell::new((String::new(), None)), async move {
            let result = f.await;
            event.duration_ms = begin.elapsed().as_millis() as u64;
            event.status = result.status().as_u16();
            if let Some(reason) = result.extensions().get::<Denial>() {
                event.reason = event.label("reason", reason.0);
            }
            describe_result(&mut event);
            let (actor, ip) = ATTRIBUTION.with(|a| a.borrow().clone());
            event.actor = actor;
            if let Some(ip) = ip {
                if event.client != ip.to_string() {
                    event.trusted_proxy = true;
                    if event.protocol == "HTTP" {
                        event.protocol = "HTTPS".into();
                        event.port = Some(443);
                    }
                }
                event.client = ip.to_string();
            }
            log.accept_since(event, Some(generation));
            result
        })
        .await
}

pub fn panel_event(
    host: &str,
    peer: Option<SocketAddr>,
    bound: SocketAddr,
    method: &str,
    path: &str,
    tls: bool,
) -> Event {
    let address = host.parse::<axum::http::uri::Authority>().ok();
    let host = address
        .as_ref()
        .map(|h| h.host().trim_matches(['[', ']']).to_ascii_lowercase())
        .unwrap_or_default();
    let client = peer
        .map(|p| p.ip().to_canonical().to_string())
        .unwrap_or_default();
    let path = if path.starts_with("/api/v1/") {
        // Retain operation vocabulary only. Tab and webhook secrets are never
        // meaningful components of a displayed route.
        let op = path.rsplit('/').next().unwrap_or_default();
        if path.contains("/auth/") {
            "/api/v1/auth/…".into()
        } else if crate::permission::OPS.iter().any(|o| o.name == op) {
            format!("/api/v1/…/{op}")
        } else {
            "/api/v1/…".into()
        }
    } else if matches!(
        path,
        "/" | "/healthz"
            | "/robots.txt"
            | "/favicon.ico"
            | "/login"
            | "/wp-login.php"
            | "/wp-admin"
            | "/.env"
            | "/.git/config"
            | "/xmlrpc.php"
            | "/sitemap.xml"
    ) {
        path.into()
    } else if path.starts_with("/hooks/") {
        "/hooks/…".into()
    } else {
        "/…".into()
    };
    Event {
        ts: now(),
        origin: "panel".into(),
        instance: "@panel".into(),
        peer: client.clone(),
        client,
        peer_port: peer.map(|p| p.port()),
        address: bound.ip().to_string(),
        host,
        port: address.and_then(|a| a.port_u16()).or(Some(bound.port())),
        method: method.chars().take(12).collect(),
        path,
        protocol: if tls { "HTTPS" } else { "HTTP" }.into(),
        ..Event::default()
    }
}

#[derive(Clone, Default)]
struct Active {
    settings: Settings,
    generation: u64,
    proxy_through: i64,
    header_since: i64,
}

#[derive(Clone, Default)]
struct Warning {
    messages: Vec<Msg>,
    original: String,
}
impl Warning {
    fn known(message: Msg) -> Self {
        Self {
            messages: vec![message],
            original: String::new(),
        }
    }

    fn from_reply(data: &Value) -> Self {
        // A legacy executor reports a single string. A new one may report
        // both an obsolete format and a problem with the current batch.
        if let Some(keys) = data["warning_keys"].as_array()
            && (1..=2).contains(&keys.len())
            && let Some(messages) = keys
                .iter()
                .map(|value| {
                    let key = value.as_str()?;
                    if !key.starts_with("server.request.") {
                        return None;
                    }
                    Msg::known(key)
                })
                .collect::<Option<Vec<_>>>()
        {
            return Self {
                messages,
                original: String::new(),
            };
        }
        Self {
            original: field(data, "warning").to_owned(),
            messages: vec![],
        }
    }

    fn attach(&self, mut body: Value) -> Value {
        if self.messages.is_empty() {
            body["warning"] = json!(self.original);
        } else {
            body["warning"] = json!(
                self.messages
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            body["warning_keys"] = json!(self.messages.iter().map(|m| m.0).collect::<Vec<_>>());
        }
        body
    }

    fn failure(error: &anyhow::Error, generic: Msg) -> Self {
        let message = crate::problem::presentation(error)
            .filter(|text| {
                text.key.starts_with("server.request.")
                    && text.args.as_object().is_some_and(|args| args.is_empty())
            })
            .map(|text| Msg(text.key))
            .unwrap_or(generic);
        Self::known(message)
    }
}

#[derive(Clone, Default)]
pub struct Journal {
    services: Arc<tokio::sync::RwLock<Vec<crate::services::Service>>>,
    active: Arc<RwLock<Active>>,
    buffer: Arc<Mutex<Vec<Event>>>,
    missing: Arc<AtomicU64>,
    write: Arc<tokio::sync::Mutex<()>>,
    warning: Arc<Mutex<Warning>>,
}
impl Journal {
    pub(crate) fn with_inventory(
        services: Arc<tokio::sync::RwLock<Vec<crate::services::Service>>>,
    ) -> Self {
        Self {
            services,
            ..Default::default()
        }
    }
    pub fn panel(&self) -> bool {
        let s = self.active.read().unwrap();
        s.settings.enabled && s.settings.panel
    }
    pub(crate) fn describe_agent(&self, event: &mut Event, raw: &str) {
        let active = self.active.read().unwrap();
        if active.settings.user_agent && active.settings.accepts(event) {
            event.read_agent(raw, active.settings.user_agent_raw);
        }
    }
    fn accept(&self, event: Event) {
        self.accept_since(event, None)
    }
    fn accept_since(&self, mut event: Event, generation: Option<u64>) {
        let active = self.active.read().unwrap();
        if generation.is_some_and(|g| g != active.generation)
            || !active.settings.accepts(&event)
            || (event.origin != "panel" && event.ts <= active.proxy_through)
        {
            return;
        }
        event.clean(&active.settings);
        if event.origin != "panel" && event.ts <= active.header_since {
            // A legacy proxy batch may predate the opt-in. Keep the
            // request and summary, never a header from that batch.
            event.clear_header();
        }
        let mut buffer = self.buffer.lock().unwrap();
        if buffer.len() >= 1024 {
            self.missing.fetch_add(1, Ordering::Relaxed);
            return;
        }
        buffer.push(event)
    }
    pub async fn start(&self, db: Store, broker: Client) -> Result<()> {
        let settings = db.load("request-policy").await?.unwrap_or_default();
        let proxy_through = db.load("request-proxy-through").await?.unwrap_or_default();
        let header_since = db.load("request-header-since").await?.unwrap_or_default();
        *self.active.write().unwrap() = Active {
            settings,
            proxy_through,
            header_since,
            ..Default::default()
        };
        let log = self.clone();
        tokio::spawn(async move {
            let mut tick = 0u32;
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                tick = tick.wrapping_add(1);
                let options = log.active.read().unwrap().settings.clone();
                if options.enabled
                    && broker.enabled()
                    && tick % 15 == 1
                    && let Ok(access) = broker.run(Task::Permissions).await
                    && matches!(access["schema"].as_u64(), Some(1..=4))
                    && (access["review"] == false || access["previous"].is_string())
                    && !crate::local_policy::allowed(
                        &access,
                        crate::local_policy::Feature::Requests,
                    )
                {
                    // Stop the underlying capture as well as future reads when
                    // a local administrator withdraws permission. An unavailable
                    // broker or an upgrade in progress must not erase the policy.
                    let mut disabled = options.clone();
                    disabled.enabled = false;
                    disabled.user_agent_raw = false;
                    let result = log
                        .call(
                            &db,
                            &broker,
                            "access-log-save",
                            json!({"settings":disabled,"confirm":true,"clear_agent_headers":true,"revision":options.revision().ok()}),
                        )
                        .await;
                    *log.warning.lock().unwrap() = match result {
                        Ok(_) => Warning::known(Msg("server.request.permission_off")),
                        Err(_) => Warning::known(Msg("server.request.check_disabled")),
                    };
                    continue;
                }
                if options.enabled
                    && options.proxy
                    && tick.is_multiple_of(3)
                    && let Err(e) = log.consume(&broker).await
                {
                    *log.warning.lock().unwrap() =
                        Warning::failure(&e, Msg("server.request.read_error"));
                }
                if (!log.buffer.lock().unwrap().is_empty() || tick.is_multiple_of(150))
                    && let Err(e) = log.flush(&db).await
                {
                    *log.warning.lock().unwrap() =
                        Warning::failure(&e, Msg("server.request.write_error"));
                }
            }
        });
        Ok(())
    }
    async fn consume(&self, broker: &Client) -> Result<()> {
        let _hold = self.write.lock().await;
        self.consume_locked(broker).await
    }
    async fn consume_locked(&self, broker: &Client) -> Result<()> {
        let filter = {
            let active = self.active.read().unwrap();
            let settings = &active.settings;
            (!settings.projects.is_empty()
                || !settings.domains.is_empty()
                || active.proxy_through != 0)
                .then(|| ProxyFilter {
                    projects: settings.projects.clone(),
                    domains: settings.domains.clone(),
                    through: active.proxy_through,
                })
        };
        let data = broker
            .run(Task::Observe {
                settings: None,
                user_agent: false,
                user_agent_raw: false,
                filter,
            })
            .await?;
        self.missing.fetch_add(
            data["missing"].as_u64().unwrap_or_default(),
            Ordering::Relaxed,
        );
        *self.warning.lock().unwrap() = Warning::from_reply(&data);
        let events: Vec<Event> = serde_json::from_value(data["events"].clone())?;
        let services = self.services.read().await;
        for mut entry in events {
            entry.pin_source(&services);
            self.accept(entry)
        }
        Ok(())
    }
    // Called with the journal write permit. No request waits behind SQLite
    // while holding the synchronous policy or buffer locks.
    fn persist(
        &self,
        c: &mut rusqlite::Connection,
        change: Option<&Settings>,
        reset: bool,
    ) -> Result<()> {
        let previous = self.active.read().unwrap().settings.clone();
        let next = change.unwrap_or(&previous);
        let tx = c.transaction()?;
        if change.is_some() || reset {
            ensure!(
                crate::store::get::<Settings>(&tx, "request-policy")?.unwrap_or_default()
                    == previous,
                crate::language::Msg("server.request.changed")
            );
        }
        let strip_headers = previous.user_agent_raw && !next.user_agent_raw;
        let header_since = (next.enabled
            && next.proxy
            && next.user_agent_raw
            && (!previous.user_agent_raw || !previous.proxy))
            .then(now);
        if let Some(at) = header_since {
            crate::store::put(&tx, "request-header-since", &at)?;
        }
        // A queued line must not be reinterpreted under a different capture
        // scope after a filter change, disablement, or process restart.
        let filter_boundary = (previous.enabled
            && previous.proxy
            && !reset
            && (previous.projects != next.projects
                || previous.domains != next.domains
                || !next.enabled
                || !next.proxy))
            .then(now);
        if let Some(at) = filter_boundary {
            crate::store::put(&tx, "request-proxy-through", &at)?;
        }
        if change.is_some() {
            crate::store::put(&tx, "request-policy", next)?;
        }
        if reset {
            // Leave all in-memory data intact until the whole change is
            // durable. A delayed proxy batch must also respect this boundary,
            // including after the next process start. Proxy times are seconds.
            tx.execute("DELETE FROM requests", [])?;
            let through = now();
            crate::store::put(&tx, "request-proxy-through", &through)?;
            tx.commit()?;
            let mut active = self.active.write().unwrap();
            active.settings = next.clone();
            active.generation = active.generation.wrapping_add(1);
            active.proxy_through = through;
            if let Some(at) = header_since {
                active.header_since = at;
            }
            self.buffer.lock().unwrap().clear();
            self.missing.store(0, Ordering::Relaxed);
            return Ok(());
        }
        let mut entries = std::mem::take(&mut *self.buffer.lock().unwrap());
        let result = (|| -> Result<()> {
            let mut offset = tx.query_row(
                "SELECT COALESCE((SELECT id+size FROM requests ORDER BY id DESC LIMIT 1),1)",
                [],
                |row| row.get::<_, i64>(0),
            )?;
            for row in &entries {
                let data = serde_json::to_string(row)?;
                let size = (data.len() + 128) as i64;
                tx.execute(
                    "INSERT INTO requests(id,ts,size,body) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![offset, row.ts, size, data],
                )?;
                offset += size;
            }
            if strip_headers {
                // Preserve stable, byte-based page cursors and every other
                // field. The reservation for an older row stays conservative.
                tx.execute(
                    "UPDATE requests SET body=json_remove(body,'$.user_agent_raw','$.user_agent_hidden')
                     WHERE json_type(body,'$.user_agent_raw') IS NOT NULL
                        OR json_type(body,'$.user_agent_hidden') IS NOT NULL", [])?;
            }
            tx.execute(
                "DELETE FROM requests WHERE id<?1",
                [offset - next.mib * 1024 * 1024],
            )?;
            tx.execute(
                "DELETE FROM requests WHERE ts<?1",
                [now() - next.days * 86400],
            )?;
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            // Preserve chronological order if other requests finished during
            // a failed flush. Only events beyond the normal bound are lost.
            let mut pending = self.buffer.lock().unwrap();
            entries.append(&mut pending);
            self.missing
                .fetch_add(entries.len().saturating_sub(1024) as u64, Ordering::Relaxed);
            entries.truncate(1024);
            *pending = entries;
            return Err(error);
        }
        if *next != previous {
            let mut active = self.active.write().unwrap();
            if strip_headers {
                for event in self.buffer.lock().unwrap().iter_mut() {
                    event.clear_header();
                }
            }
            if let Some(at) = header_since {
                active.header_since = at;
            }
            if let Some(at) = filter_boundary {
                active.proxy_through = at;
            }
            if !next.extends_retention(&previous) {
                active.generation = active.generation.wrapping_add(1);
            }
            active.settings = next.clone();
        }
        Ok(())
    }

    async fn flush(&self, db: &Store) -> Result<()> {
        let hold = self.write.clone().lock_owned().await;
        let journal = self.clone();
        // A cancelled reader can leave its SQLite closure queued. Keep its
        // permit until the closure finishes so deletion always comes last.
        db.finish_write(move |c| {
            let _hold = hold;
            journal.persist(c, None, false)
        })
        .await
    }

    async fn set_proxy(broker: &Client, policy: &Settings) -> Result<()> {
        let reply = broker
            .run(Task::Observe {
                settings: Some(policy.enabled && policy.proxy),
                user_agent: policy.user_agent,
                user_agent_raw: policy.enabled && policy.proxy && policy.user_agent_raw,
                filter: None,
            })
            .await?;
        ensure!(
            reply == true,
            crate::language::Msg("server.request.unconfirmed")
        );
        Ok(())
    }

    async fn change(
        &self,
        db: &Store,
        broker: &Client,
        previous: Settings,
        change: Option<Settings>,
        reset: bool,
    ) -> Result<Value> {
        let hold = self.write.clone().lock_owned().await;
        ensure!(
            self.active.read().unwrap().settings == previous,
            crate::language::Msg("server.request.changed")
        );
        let (log, db, broker) = (self.clone(), db.clone(), broker.clone());
        // Before acquiring the permit a cancelled client makes no changes.
        // After dispatch, finish the commit or compensation even without it.
        let worker = async move {
            let _hold = hold;
            let next = change.as_ref().unwrap_or(&previous);
            let proxy_change = (previous.enabled && previous.proxy) != (next.enabled && next.proxy)
                || next.enabled
                    && next.proxy
                    && (previous.user_agent != next.user_agent
                        || previous.user_agent_raw != next.user_agent_raw);
            if proxy_change {
                ensure!(
                    broker.enabled(),
                    crate::language::Msg("server.request.executor")
                );
            }
            if (reset || previous.user_agent_raw && !next.user_agent_raw)
                && previous.enabled
                && previous.proxy
                && (change.is_none() || next.enabled && next.proxy)
            {
                // Record the old batch in the old buffer. A failed reset
                // must not discard the events consumed from the proxy.
                log.consume_locked(&broker).await?;
            }
            let write = async {
                if proxy_change {
                    Self::set_proxy(&broker, next).await?;
                }
                let saved = change.clone();
                let journal = log.clone();
                db.finish_write(move |c| journal.persist(c, saved.as_ref(), reset))
                    .await
            }
            .await;
            if let Err(error) = write {
                if proxy_change && Self::set_proxy(&broker, &previous).await.is_err() {
                    let message = Msg("server.request.rollback");
                    *log.warning.lock().unwrap() = Warning::known(message);
                    bail!(message);
                }
                return Err(error);
            }
            let message = if change.is_none() {
                Msg("server.request.cleared")
            } else if next.enabled {
                Msg("server.request.enabled")
            } else {
                Msg("server.request.disabled")
            };
            // Once committed, an audit failure cannot undo the decision or
            // turn it into a retry of the proxy operation.
            let audit = db.record_text("security", None, message).await;
            *log.warning.lock().unwrap() = if audit.is_ok() {
                Warning::default()
            } else {
                Warning::known(Msg("server.request.audit_error"))
            };
            Ok(if change.is_some() {
                json!({"enabled":next.enabled})
            } else {
                json!(true)
            })
        };
        tokio::spawn(crate::trace::Trace::current().scope(worker)).await?
    }

    pub async fn call(
        &self,
        db: &Store,
        broker: &Client,
        action: &str,
        data: Value,
    ) -> Result<Value> {
        let prev = self.active.read().unwrap().settings.clone();
        match action {
            "access-log-settings" => {
                let warning = self.warning.lock().unwrap().clone();
                Ok(warning.attach(json!({"settings":prev,"supports_user_agent_raw":true,"revision":prev.revision()?,"missing":self.missing.load(Ordering::Relaxed)})))
            }
            "access-log-save" => {
                let (next, reset) = prev.check_save(&data, false)?;
                self.change(db, broker, prev, Some(next), reset).await
            }
            "access-log-clear" => {
                ensure!(
                    data["confirm"] == true,
                    crate::language::Msg("server.request.clear")
                );
                self.change(db, broker, prev, None, true).await
            }
            "access-log" | "access-log-full" => {
                let full = action == "access-log-full";
                ensure!(
                    !full || prev.full_ip,
                    crate::language::Msg("server.request.full_ip")
                );
                self.flush(db).await?;
                let _hold = self.write.lock().await;
                let active = self.active.read().unwrap().settings.clone();
                let result = query(db, data, full && active.full_ip, &active).await?;
                Ok(result)
            }
            _ => bail!(crate::language::Msg("server.request.unknown")),
        }
    }
}

async fn query(db: &Store, data: Value, full: bool, settings: &Settings) -> Result<Value> {
    let from = data["from"]
        .as_i64()
        .unwrap_or_default()
        .max(now() - settings.days * 86400);
    let to = data["to"].as_i64().unwrap_or(i64::MAX);
    let before = data["before"].as_i64().unwrap_or(i64::MAX);
    let limit = data["limit"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
    let identify = settings.identify;
    let show_agent = settings.user_agent;
    let include_header = settings.user_agent_raw && data["include_user_agent_raw"] == true;
    let network = settings.network;
    db.run(move|c|{
        let mut stmt=c.prepare_cached("SELECT id,body FROM requests WHERE id<? AND ts>=? AND ts<=? ORDER BY id DESC LIMIT 5000")?;
        let mut cursor=stmt.query(rusqlite::params![before,from,to])?;
        let mut rows=Vec::new();
        let mut next=None;
        let mut scanned=0;
        while let Some(record)=cursor.next()?{
            scanned+=1;
            let position=record.get::<_,i64>(0)?;
            next=Some(position);
            let mut item:Event=serde_json::from_str(&record.get::<_,String>(1)?)?;
            if !full{item.client=mask(&item.client);item.peer=mask(&item.peer);}
            if !identify{item.actor.clear()}
            item.limit_agent(show_agent, include_header);
            describe_result(&mut item);
            if !network{item.network.clear()}
            item.limit_labels();
            if let Some(allowed)=data["allowed_targets"].as_array() && !allowed.iter().any(|t|{
                let project=field(t,"project");
                let instance=field(t,"instance");
                item.instance.split_once(':').is_some_and(|(p,i)|p==project&&(instance.is_empty()||i==instance))
            }){continue}
            let ip=field(&data,"address");
            let host=field(&data,"host").to_lowercase();
            let project=field(&data,"instance");
            if !host.is_empty() && (item.port_route || item.instance=="@unknown" || !item.host.contains(&host))
                || !ip.is_empty()&& !item.peer.contains(ip)&&!item.client.contains(ip)
                || !project.is_empty()&&item.instance!=project
                || data["denied"]==true && !matches!(item.status,401|403|429)
                || !field(&data,"agent").is_empty()&&!item.user_agent.to_lowercase().contains(&field(&data,"agent").to_lowercase())
                || data["status"].as_u64().is_some_and(|n|n!=item.status as u64)
                || data["port"].as_u64().is_some_and(|n|item.port.map(u64::from)!=Some(n)&&item.peer_port.map(u64::from)!=Some(n))
                || !field(&data,"origin").is_empty()&&data["origin"]!=item.origin{continue}
            rows.push(item);
            if rows.len()==limit{break}
        }
        let more=rows.len()==limit||scanned==5000;
        Ok(json!({"items":rows,"before":if more{next}else{None},"full_ip":full}))
    }).await
}

#[cfg(test)]
#[path = "../tests/cases/request_journal.rs"]
mod transactions;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gateway_log_links_require_one_observed_endpoint_and_a_preexisting_container() {
        let mut event = Event {
            instance: "shop:prod".into(),
            ts: 1700000000,
            backend: "10.1.1.2:80".into(),
            ..Default::default()
        };
        let mut target = crate::services::Service {
            id: "docker:web".into(),
            kind: "docker".into(),
            name: "web".into(),
            description: String::new(),
            state: "running".into(),
            autostart: String::new(),
            stack: "shop".into(),
            running: true,
            managed_by: Some("shop:prod".into()),
            policy: Default::default(),
            group: Default::default(),
            docker: Some(
                json!({"id":"a".repeat(64),"started":"2023-01-01T10:00:00Z","addresses":["10.1.1.2"]}),
            ),
        };
        event.pin_source(&[target.clone()]);
        assert!(event.log_target.is_empty());
        event.backend_observed = true;
        event.pin_source(&[target.clone(), target.clone()]);
        assert!(event.log_target.is_empty());
        target.docker.as_mut().unwrap()["started"] = json!("2025-01-01T10:00:00Z");
        event.pin_source(&[target.clone()]);
        assert!(event.log_target.is_empty());
        target.docker.as_mut().unwrap()["started"] = json!("2023-01-01T10:00:00Z");
        event.pin_source(&[target]);
        assert_eq!(event.log_target, "docker:web");
        assert_eq!(event.log_container, "a".repeat(64));
    }

    #[tokio::test]
    async fn logs_are_opt_in_bounded_and_do_not_record_dynamic_paths() -> Result<()> {
        let log = Journal::default();
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let client = Client(None);
        assert!(log.consume(&client).await.is_err());
        let event = panel_event(
            "app.test:8443",
            Some("192.0.2.3:12345".parse()?),
            "127.0.0.1:8731".parse()?,
            "POST",
            "/hooks/id/private-value",
            true,
        );
        log.accept(event.clone());
        assert!(log.buffer.lock().unwrap().is_empty());
        log.call(
            &db,
            &client,
            "access-log-save",
            json!({"settings":{"enabled":true,"days":1,"mib":1},"confirm":true}),
        )
        .await?;
        let mut old = event.clone();
        old.ts -= 86401;
        log.accept(old);
        log.accept(event.clone());
        let reply = log
            .call(&db, &client, "access-log", json!({"port":8443}))
            .await?;
        assert_eq!(reply["items"].as_array().unwrap().len(), 1);
        assert_eq!(reply["items"][0]["client"], "192.0.2.×");
        assert!(!reply.to_string().contains("private-value"));
        assert!(
            log.call(&db, &client, "access-log-full", json!({}))
                .await
                .is_err()
        );
        for _ in 0..4 {
            for _ in 0..1000 {
                log.accept(event.clone())
            }
            log.flush(&db).await?;
        }
        db.run(|c| {
            let bytes: i64 = c.query_row("SELECT SUM(size) FROM requests", [], |r| r.get(0))?;
            assert!(bytes <= 1024 * 1024);
            Ok(())
        })
        .await?;
        log.call(&db, &client, "access-log-clear", json!({"confirm":true}))
            .await?;
        assert_eq!(
            log.call(&db, &client, "access-log", json!({})).await?["items"],
            json!([])
        );
        Ok(())
    }
}
