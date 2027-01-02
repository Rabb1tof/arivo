//! Changing the advertised address is a two-phase operation. Keep the old URL
//! viable until the owner has successfully signed in at the candidate origin.
use crate::{
    auth::{Auth, Grant},
    broker::Task,
    node::Node,
    util::{field, hostname, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};

#[derive(Clone, Default, Deserialize, Serialize)]
struct Policy {
    mode: String,
    domain: String,
    pending: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    redirect_aliases: bool,
    // Existing domain-only installations must never acquire LAN access on upgrade.
    #[serde(default)]
    keep_private: bool,
    // Absent on older domain-only installations. Never expose them on upgrade.
    #[serde(default)]
    keep_direct: bool,
}

// Links in durable notifications must come from the committed primary
// domain. A pending domain, request Host or node label is not an issuer.
pub(crate) fn notification_domain(db: &rusqlite::Connection) -> Option<String> {
    let policy = crate::store::get::<Policy>(db, "access").ok()??;
    (policy.mode == "domain" && policy.domain != policy.pending && hostname(&policy.domain).is_ok())
        .then_some(policy.domain)
}

impl Policy {
    fn direct(&self) -> bool {
        self.mode == "direct" || (self.mode == "domain" && self.keep_direct)
    }

    fn private(&self) -> bool {
        self.mode == "private" || (self.mode == "domain" && self.keep_private)
    }

    fn accepts(&self, host: &str) -> bool {
        !host.is_empty()
            && (host == self.domain
                || host == self.pending
                || !self.redirect_aliases && self.aliases.iter().any(|name| name == host))
    }

    fn domains(&self) -> Vec<String> {
        std::iter::once(&self.domain)
            .chain(&self.aliases)
            .filter(|s| !s.is_empty())
            .cloned()
            .collect()
    }

    fn routes(&self) -> Task {
        Task::PanelDomain {
            active: self.domains(),
            pending: self.pending.clone(),
            redirect_aliases: self.redirect_aliases,
        }
    }

    fn confirm(&mut self, public_listener: bool) {
        self.keep_direct = public_listener && self.direct();
        self.keep_private = self.private();
        self.mode = "domain".into();
        let name = std::mem::take(&mut self.pending);
        if self.domain.is_empty() {
            self.domain = name;
        } else {
            self.aliases.push(name);
        }
    }

    fn edit(&mut self, data: &Value, origin: &str) -> Result<crate::language::Msg> {
        ensure!(
            self.pending.is_empty(),
            crate::language::Msg("server.gateway.domain_pending")
        );
        let name = hostname(text(data, "domain")?)?;
        let index = self.aliases.iter().position(|v| v == name);
        match field(data, "action") {
            "primary" => {
                let index = index.ok_or_else(|| {
                    anyhow::anyhow!(crate::language::Msg("server.gateway.extra_domain"))
                })?;
                ensure!(
                    !self.redirect_aliases,
                    crate::language::Msg("server.gateway.stop_redirect")
                );
                std::mem::swap(&mut self.domain, &mut self.aliases[index]);
                Ok(crate::language::Msg("server.trace.panel_primary"))
            }
            "remove" => {
                ensure!(
                    origin != format!("https://{name}"),
                    crate::language::Msg("server.gateway.other_address")
                );
                if let Some(i) = index {
                    self.aliases.remove(i);
                    if self.aliases.is_empty() {
                        self.redirect_aliases = false;
                    }
                } else {
                    ensure!(
                        self.domain == name,
                        crate::language::Msg("server.gateway.not_connected")
                    );
                    ensure!(
                        self.aliases.is_empty(),
                        crate::language::Msg("server.gateway.other_primary")
                    );
                    self.mode = if self.direct() {
                        "direct"
                    } else if self.private() {
                        "private"
                    } else {
                        "local"
                    }
                    .into();
                    self.keep_private = false;
                    self.keep_direct = false;
                    self.domain.clear();
                }
                Ok(crate::language::Msg("server.trace.panel_removed"))
            }
            "redirect" => {
                ensure!(
                    self.domain == name && !self.aliases.is_empty(),
                    crate::language::Msg("server.gateway.check_domains")
                );
                let enabled = data["enabled"].as_bool().ok_or_else(|| {
                    anyhow::anyhow!(crate::language::Msg("server.gateway.redirect_mode"))
                })?;
                ensure!(
                    !enabled || origin == format!("https://{name}"),
                    crate::language::Msg("server.gateway.redirect_primary")
                );
                self.redirect_aliases = enabled;
                Ok(if enabled {
                    crate::language::Msg("server.trace.panel_redirect")
                } else {
                    crate::language::Msg("server.trace.panel_no_redirect")
                })
            }
            _ => bail!(crate::language::Msg("server.gateway.domain_action")),
        }
    }
}

#[derive(Clone)]
pub struct Access {
    primary: Arc<Vec<String>>,
    public_ip: Option<String>,
    pub tls: bool,
    lan: Arc<RwLock<Option<crate::lan::Info>>>,
    listener: Arc<std::sync::Mutex<Option<crate::lan::Running>>>,
    pub local_port: Option<u16>,
    current: Arc<RwLock<Policy>>,
    gate: Arc<tokio::sync::Mutex<()>>,
}
impl Access {
    pub async fn new(
        node: &Node,
        listen: SocketAddr,
        external: Option<String>,
        tls: bool,
        internal: Option<u16>,
        lan: Option<crate::lan::Info>,
    ) -> Result<Self> {
        let scheme = if tls { "https" } else { "http" };
        let mut origins = vec![];
        if !listen.ip().is_unspecified() {
            origins.push(format!("{scheme}://{listen}"))
        }
        let mut plain = None;
        if let Some(s) = external {
            let url = url::Url::parse(&s)?;
            if url.scheme() == "http"
                && !tls
                && lan.is_none()
                && listen.ip().is_loopback()
                && url.port() == Some(listen.port())
                && let Some(url::Host::Ipv4(ip)) = url.host()
            {
                crate::install::plain_address(ip)?;
                plain = Some(url.origin().ascii_serialization());
            }
            ensure!(
                (url.scheme() == "https" || plain.is_some())
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.username().is_empty()
                    && url.password().is_none(),
                crate::language::Msg("server.network.origin")
            );
            origins.push(url.origin().ascii_serialization());
        }
        ensure!(
            !origins.is_empty(),
            crate::language::Msg("server.gateway.external_origin")
        );
        let primary = plain.is_some() || origins.iter().any(|o| o.starts_with("https://"));
        let public_ip = origins
            .iter()
            .find(|origin| {
                tls && lan.is_none()
                    && url::Url::parse(origin)
                        .ok()
                        .and_then(|u| {
                            u.host_str()?
                                .trim_matches(['[', ']'])
                                .parse::<IpAddr>()
                                .ok()
                        })
                        .is_some_and(crate::install::candidate)
            })
            .cloned()
            .or(plain);
        let local_port = if tls { internal } else { Some(listen.port()) };
        if let Some(port) = local_port {
            origins.push(format!("http://localhost:{port}"));
            origins.push(format!("http://127.0.0.1:{port}"));
        }
        let mut policy = node
            .db
            .load::<Policy>("access")
            .await?
            .unwrap_or_else(|| Policy {
                mode: if lan.is_some() {
                    "private"
                } else if primary {
                    "direct"
                } else {
                    "local"
                }
                .into(),
                ..Policy::default()
            });
        if public_ip.is_none() {
            policy.keep_direct = false;
        }
        if !tls {
            if lan.is_none() {
                if policy.mode == "private" {
                    policy.mode = "local".into();
                }
                policy.keep_private = false;
            } else if policy.mode == "domain"
                && std::env::var("ARIVO_LAN_WITH_DOMAINS").as_deref() == Ok("1")
            {
                policy.keep_private = true;
            }
        }
        Ok(Self {
            lan: Arc::new(RwLock::new(lan)),
            listener: Default::default(),
            primary: Arc::new(origins),
            public_ip,
            tls,
            local_port,
            current: Arc::new(RwLock::new(policy)),
            gate: Default::default(),
        })
    }
    pub fn lan_info(&self) -> Option<crate::lan::Info> {
        self.lan.read().unwrap().clone()
    }
    pub fn start_lan(
        &self,
        endpoint: Option<crate::lan::Endpoint>,
        app: axum::Router,
    ) -> Result<()> {
        let info = endpoint.as_ref().map(|e| e.info.clone());
        crate::lan::replace(&mut self.listener.lock().unwrap(), endpoint, app)?;
        *self.lan.write().unwrap() = info;
        Ok(())
    }
    pub async fn change_lan(
        &self,
        node: &Node,
        auth: &Auth,
        grant: &Grant,
        data: &Value,
        app: axum::Router,
    ) -> Result<Value> {
        let _lock = self.gate.lock().await;
        let port = self
            .local_port
            .ok_or_else(|| anyhow::anyhow!(crate::language::Msg("server.gateway.local_login")))?;
        ensure!(
            node.broker.enabled()
                && !self.tls
                && self.public_ip.is_none()
                && !self.primary.iter().any(|o| o.starts_with("https://")),
            crate::language::Msg("server.gateway.localhost_https")
        );
        ensure!(
            grant.origin == format!("http://localhost:{port}")
                || grant.origin == format!("http://127.0.0.1:{port}"),
            crate::language::Msg("server.gateway.edit_from_local")
        );
        let mut policy = self.current.read().unwrap().clone();
        ensure!(
            policy.pending.is_empty()
                && matches!(policy.mode.as_str(), "private" | "local" | "domain"),
            crate::language::Msg("server.gateway.address_switch")
        );
        let enabled = data["enabled"]
            .as_bool()
            .ok_or_else(|| anyhow::anyhow!(crate::language::Msg("server.gateway.access_mode")))?;
        let host = match data.get("host") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            Some(Value::String(s)) => Some(s.parse::<std::net::Ipv4Addr>().map_err(|_| {
                anyhow::anyhow!(crate::language::Msg("server.gateway.private_ipv4"))
            })?),
            _ => bail!(crate::language::Msg("server.gateway.private_ipv4")),
        };
        let next = if enabled {
            ensure!(
                auth.status(&grant.origin).await?["password"] == true,
                crate::language::Msg("server.gateway.ip_password")
            );
            let alias = host.map(|ip| ip.to_string()).unwrap_or("auto".into());
            let current = self.lan_info().map(|s| s.address);
            Some(crate::lan::prepare(&node.db, port, &alias, current).await?)
        } else {
            None
        };
        // Bind and validate before persisting anything. The local listener and
        // its session stay active even if the secondary port is occupied.
        node.broker
            .run(Task::PrivateAccess { enabled, host })
            .await?;
        if policy.mode == "domain" {
            policy.keep_private = enabled;
        } else {
            policy.mode = if enabled { "private" } else { "local" }.into();
        }
        node.db.save("access", &policy).await?;
        self.start_lan(next, app)?;
        *self.current.write().unwrap() = policy;
        auth.restrict_sessions(|origin| self.active_origin(origin))
            .await;
        crate::trace::Trace::known_reason(crate::language::Msg("server.trace.panel_local"));
        node.db
            .record_text(
                "security",
                None,
                if enabled {
                    crate::language::Msg("server.network.lan")
                } else {
                    crate::language::Msg("server.network.ip_disabled")
                },
            )
            .await?;
        Ok(json!({"lan":self.lan_info()}))
    }
    fn active_origin(&self, origin: &str) -> bool {
        let Some((scheme, host)) = origin.split_once("://") else {
            return false;
        };
        if scheme == "http" {
            return self.permits(host, false, None) || self.http_permits(host);
        }
        let p = self.current.read().unwrap();
        p.accepts(host)
            || (p.direct() || self.tls && p.private()) && self.origin_unlocked(host)
            || p.private()
                && self
                    .lan
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|lan| lan.matches(host))
    }
    // Only a confirmed primary domain may be used for a cross-node link.
    // Do not copy the browser's Host header or an unconfirmed alias.
    pub(crate) fn canonical_domain(&self) -> String {
        self.current
            .read()
            .ok()
            .filter(|p| p.mode == "domain")
            .map(|p| p.domain.clone())
            .unwrap_or_default()
    }
    pub fn panel_domain(&self, host: &str) -> bool {
        self.current.read().is_ok_and(|p| p.accepts(host))
    }
    pub fn http_permits(&self, host: &str) -> bool {
        self.public_ip
            .as_deref()
            .and_then(|v| v.strip_prefix("http://"))
            == Some(host)
            && self.current.read().is_ok_and(|p| p.direct())
    }
    pub fn origin(&self, host: &str) -> Option<String> {
        let policy = self.current.read().ok()?;
        if policy.private()
            && self
                .lan
                .read()
                .unwrap()
                .as_ref()
                .is_some_and(|lan| lan.matches(host))
        {
            return Some(format!("https://{host}"));
        }
        if policy.accepts(host) {
            return Some(format!("https://{host}"));
        }
        self.primary
            .iter()
            .find(|o| {
                o.split_once("://")
                    .is_some_and(|(_, v)| v.eq_ignore_ascii_case(host))
            })
            .cloned()
    }
    pub fn permits(&self, host: &str, tls_listener: bool, peer: Option<IpAddr>) -> bool {
        let Ok(p) = self.current.read() else {
            return false;
        };
        if tls_listener {
            if let Some(lan) = self.lan.read().unwrap().as_ref() {
                return p.private()
                    && lan.matches(host)
                    && matches!(peer,Some(IpAddr::V4(ip)) if ip.is_private());
            }
            return self.origin_unlocked(host)
                && (p.direct()
                    || p.private()
                        && peer.is_some_and(|ip| match ip {
                            IpAddr::V4(v) => v.is_private() || v.is_loopback(),
                            IpAddr::V6(v) => v.is_unique_local() || v.is_loopback(),
                        }));
        }
        let local = self.local_port.is_some_and(|port| {
            host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
        });
        local || p.accepts(host) || p.mode == "direct" && self.origin_unlocked(host)
    }
    fn origin_unlocked(&self, host: &str) -> bool {
        self.primary
            .iter()
            .any(|s| s.strip_prefix("https://") == Some(host))
    }
    pub fn describe(&self, node: &Node) -> Value {
        let p = self.current.read().unwrap().clone();
        json!({"mode":p.mode,"domain":p.domain,"domains":p.domains(),"redirect_aliases":p.redirect_aliases,
                    "private":p.private(),"pending":p.pending,"local_port":self.local_port,
                    "ip_origin":self.public_ip,"ip_enabled":self.public_ip.is_some() && p.direct(),
                    "direct":self.primary.iter().find(|s|s.starts_with("https://")),"tls":self.tls,"managed":node.broker.enabled(),"lan":self.lan_info(),
                    "can_lan":node.broker.enabled() && self.public_ip.is_none() && !self.tls && !self.primary.iter().any(|s|s.starts_with("https://")) && p.pending.is_empty() && matches!(p.mode.as_str(),"local"|"private"|"domain")})
    }
    pub async fn change(
        &self,
        node: &Node,
        auth: &Auth,
        grant: &Grant,
        op: &str,
        data: &Value,
    ) -> Result<Value> {
        let _lock = self.gate.lock().await;
        let mut p = self.current.read().unwrap().clone();
        if op == "access" {
            return Ok(self.describe(node));
        }
        if op == "access-ip" {
            let enabled = data["enabled"].as_bool().ok_or_else(|| {
                anyhow::anyhow!(crate::language::Msg("server.gateway.access_mode"))
            })?;
            ensure!(
                self.public_ip.is_some(),
                crate::language::Msg("server.gateway.ip_disabled")
            );
            let local = self.local_port.is_some_and(|port| {
                grant.origin == format!("http://localhost:{port}")
                    || grant.origin == format!("http://127.0.0.1:{port}")
            });
            let confirmed = !p.domain.is_empty()
                && p.domains()
                    .iter()
                    .any(|d| grant.origin == format!("https://{d}"));
            ensure!(
                local || confirmed,
                crate::language::Msg("server.gateway.edit_from_verified")
            );
            ensure!(
                !enabled || auth.status(&grant.origin).await?["password"] == true,
                crate::language::Msg("server.gateway.ip_password_first")
            );
            if p.mode == "domain" {
                p.keep_direct = enabled;
                if enabled {
                    p.keep_private = false;
                }
            } else {
                p.mode = if enabled { "direct" } else { "local" }.into();
            }
            node.db.save("access", &p).await?;
            *self.current.write().unwrap() = p;
            auth.restrict_sessions(|origin| self.active_origin(origin))
                .await;
            crate::trace::Trace::known_reason(crate::language::Msg("server.trace.panel_other"));
            node.db
                .record_text(
                    "security",
                    None,
                    if enabled {
                        crate::language::Msg("server.network.ip_enabled")
                    } else {
                        crate::language::Msg("server.network.ip_disabled")
                    },
                )
                .await?;
            return Ok(json!({"ip_enabled":enabled}));
        }
        let previous = p.routes();
        let reason = match op {
            "access-stage" => {
                let name = hostname(text(data, "domain")?)?;
                ensure!(
                    self.local_port.is_some(),
                    crate::language::Msg("server.gateway.proxy_local")
                );
                ensure!(
                    name != p.domain && !p.aliases.iter().any(|s| s == name),
                    crate::language::Msg("server.gateway.domain_used")
                );
                ensure!(
                    p.pending.is_empty() || p.pending == name,
                    crate::language::Msg("server.gateway.other_domain_pending")
                );
                ensure!(
                    p.domains().len() < crate::catalog::MAX_DOMAINS,
                    crate::language::Msg("server.gateway.domain_limit")
                );
                p.pending = name.into();
                crate::language::Msg("server.trace.panel_new")
            }
            "access-confirm" => {
                ensure!(
                    !p.pending.is_empty() && grant.origin == format!("https://{}", p.pending),
                    crate::language::Msg("server.gateway.sign_in_first")
                );
                let status = auth.status(&grant.origin).await?;
                ensure!(
                    status["has_key"] == true || status["password"] == true,
                    crate::language::Msg("server.gateway.add_passkey")
                );
                p.confirm(self.public_ip.is_some());
                crate::language::Msg("server.trace.panel_confirm")
            }
            "access-domain" => p.edit(data, &grant.origin)?,
            "access-mode" => {
                let mode = field(data, "mode");
                match mode {
                    "local" => ensure!(
                        self.local_port.is_some(),
                        crate::language::Msg("server.gateway.local_off")
                    ),
                    "private" => ensure!(
                        self.tls || self.lan.read().unwrap().is_some(),
                        crate::language::Msg("server.gateway.private_tls")
                    ),
                    "direct" => {
                        ensure!(
                            self.primary.iter().any(|v| v.starts_with("https://")),
                            crate::language::Msg("server.gateway.external_https")
                        );
                        ensure!(
                            self.public_ip.is_none(),
                            crate::language::Msg("server.gateway.ip_switch")
                        );
                    }
                    "cancel" => ensure!(
                        !p.pending.is_empty(),
                        crate::language::Msg("server.gateway.no_domain")
                    ),
                    _ => bail!(crate::language::Msg("server.gateway.mode")),
                }
                if mode != "cancel" {
                    if mode == "local" || mode == "private" {
                        ensure!(
                            grant.origin.starts_with("http://localhost:")
                                || grant.origin.starts_with("http://127.0.0.1:"),
                            crate::language::Msg("server.gateway.ssh_confirm")
                        );
                    }
                    p = Policy {
                        mode: mode.into(),
                        ..Policy::default()
                    };
                }
                p.pending.clear();
                match mode {
                    "cancel" => crate::language::Msg("server.trace.panel_cancel"),
                    "local" => crate::language::Msg("server.trace.panel_ssh"),
                    "private" => crate::language::Msg("server.trace.panel_private"),
                    _ => crate::language::Msg("server.trace.panel_direct"),
                }
            }
            _ => bail!(crate::language::Msg("server.grant.unknown")),
        };
        let managed = node.broker.enabled();
        ensure!(
            managed || op == "access-mode",
            crate::language::Msg("server.broker.install")
        );
        let manual = managed && node.broker.run(p.routes()).await?["external"] == true;
        let result = async {
            let code = if op == "access-stage" {
                Some(
                    auth.create_handoff(grant, &format!("https://{}", p.pending))
                        .await?,
                )
            } else {
                None
            };
            node.db.save("access", &p).await?;
            Ok::<_, anyhow::Error>(code)
        }
        .await;
        let handoff = match result {
            Ok(code) => code,
            Err(error) => {
                if managed {
                    node.broker.run(previous).await?;
                }
                return Err(error);
            }
        };
        *self.current.write().unwrap() = p.clone();
        if handoff.is_none() {
            auth.restrict_sessions(|origin| self.active_origin(origin))
                .await;
        }
        crate::trace::Trace::known_reason(reason);
        let name = if op == "access-confirm" {
            grant.origin.strip_prefix("https://").unwrap_or_default()
        } else {
            field(data, "domain")
        };
        let message = if name.is_empty() || hostname(name).is_err() {
            crate::language::Msg("server.network.changed").presentation()
        } else {
            crate::language::Text {
                key: "server.network.domain",
                args: serde_json::json!({"name":name}),
            }
        };
        node.db.record_text("security", None, message).await?;
        Ok(
            json!({"code":handoff,"domain":p.pending,"external":manual,"port":self.local_port,
            "redirect":if op=="access-confirm" && p.redirect_aliases {Some(p.domain)} else {None}}),
        )
    }
}

#[cfg(test)]
#[path = "../tests/cases/access.rs"]
mod scenarios;
