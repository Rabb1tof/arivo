//! Traefik rules are stored in the same transaction as generated routes.
//! The wire format names a deployment or a route-only grant. It cannot
//! describe a socket, a file, an arbitrary redirect or a Traefik expression.
use crate::{
    deploy::{Deployment, Method, Protocol},
    gateway::{self, Engine},
    language::{Msg, Text},
    route_guard::{self, Grants},
    routes::{self, Route},
    runtime,
    util::{digest, field, hostname, ident},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket},
    path::Path,
    time::Duration,
};
use uuid::Uuid;

#[path = "node_route_runtime.rs"]
mod live;
#[path = "node_route_review.rs"]
mod review;
pub(crate) use review::dispatch;

type Table = BTreeMap<String, Route>;
const INVALID: Msg = Msg("server.node_routes.invalid");
const CHANGED: Msg = Msg("server.gateway.rules_services");
const INELIGIBLE: Msg = Msg("server.node_routes.target");
const LIMIT: usize = 128;
const ORIGIN: Msg = Msg("server.node_routes.origin");

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Http,
    Sni,
    Tcp,
    Udp,
    Reality,
    Dashboard,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    pub kind: Kind,
    pub host: String,
    pub path: String,
    pub priority: u16,
    pub strip: bool,
    pub redirect: String,
    pub target: String,
    pub port: u16,
    pub listen: u16,
    pub landing: String,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rule {
    pub id: String,
    pub spec: Draft,
    // These values come from the panel's confirmed access policy only.
    pub panel: String,
    pub node: String,
    // An existing landing's ordinary domain remains owned by that app.
    // It is hidden on public 443 only while the matching rule is enabled.
    pub shadow: String,
    pub origin: Option<Origin>,
    source_identity: String,
    landing_identity: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Origin {
    pub address: SocketAddr,
    pub client: Ipv4Addr,
    pub backend: String,
    pub paths: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Context {
    node: String,
    domain: String,
    owner: bool,
}

impl Context {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.node == "local" || Uuid::try_parse(&self.node).is_ok(),
            INVALID
        );
        if !self.domain.is_empty() {
            hostname(&self.domain)?;
        }
        Ok(())
    }
}

fn app_id(id: &str) -> Result<&str> {
    let (a, b) = id.split_once(':').ok_or(INELIGIBLE)?;
    ident(a)?;
    ident(b)?;
    Ok(id)
}

fn segment(parent: &str, child: &str) -> bool {
    parent == "/"
        || parent == child
        || child
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

impl Draft {
    pub(crate) fn protocol(&self) -> &'static str {
        if self.kind == Kind::Udp { "udp" } else { "tcp" }
    }
    fn dedicated(&self) -> bool {
        matches!(self.kind, Kind::Tcp | Kind::Udp)
    }
    pub(crate) fn weight(&self) -> usize {
        if self.priority != 0 {
            self.priority.into()
        } else if self.path == "/" {
            1
        } else {
            1 + self.path.len()
        }
    }
    fn address(&self) -> String {
        if self.dedicated() {
            format!(":{}", self.listen)
        } else {
            self.host.clone()
        }
    }
    fn validate(&self) -> Result<()> {
        if self.dedicated() {
            ensure!(self.host.is_empty(), INVALID);
            let (http, https) = routes::listener_ports()?;
            if self.kind == Kind::Udp && [443, https].contains(&self.listen) {
                bail!(Msg("server.node_routes.http3"));
            }
            ensure!(
                self.listen >= 1024
                    && ![http, https].contains(&self.listen)
                    && !matches!(self.listen, 29000..=31999),
                Msg("server.node_routes.reserved")
            );
            crate::bindings::validate_target_port(self.listen)?;
        } else {
            hostname(&self.host)?;
            ensure!(self.listen == 0, INVALID);
        }
        if self.kind == Kind::Http {
            if self.path != "/" {
                crate::deploy::validate_prefix(&self.path)?;
            }
            ensure!(
                self.priority <= 10000 && !(self.strip && self.path == "/"),
                INVALID
            );
            if !self.redirect.is_empty() {
                if self.redirect != "/" {
                    crate::deploy::validate_prefix(&self.redirect)?;
                }
                ensure!(
                    !self.strip && !segment(&self.path, &self.redirect),
                    Msg("server.node_routes.loop")
                );
            }
        } else {
            ensure!(
                self.path.is_empty()
                    && self.priority == 0
                    && !self.strip
                    && self.redirect.is_empty(),
                INVALID
            );
        }
        if self.kind == Kind::Reality {
            app_id(&self.landing)?;
            ensure!(
                self.target.strip_prefix("app:") != Some(&self.landing),
                INELIGIBLE
            );
        } else {
            ensure!(self.landing.is_empty(), INVALID);
        }
        if self.kind == Kind::Dashboard || !self.redirect.is_empty() {
            ensure!(self.target.is_empty() && self.port == 0, INVALID);
        } else {
            crate::bindings::validate_target_port(self.port)?;
            if let Some(app) = self.target.strip_prefix("app:") {
                app_id(app)?;
            } else {
                let key = self.target.strip_prefix("grant:").ok_or(INELIGIBLE)?;
                ensure!(Uuid::try_parse(key).is_ok(), INELIGIBLE);
            }
        }
        Ok(())
    }
}

impl Rule {
    pub(crate) fn belongs_to(&self, id: &str) -> bool {
        self.spec.target.strip_prefix("app:") == Some(id)
            || self.spec.landing == id && !id.is_empty()
    }
    pub(crate) fn app_only(&self) -> bool {
        self.spec.kind != Kind::Dashboard && !self.spec.target.starts_with("grant:")
    }
    pub(crate) fn grant(&self) -> Option<&str> {
        self.spec.target.strip_prefix("grant:")
    }
    fn check(&self, route: &Route) -> Result<()> {
        let s = &self.spec;
        s.validate()?;
        ensure!(
            Uuid::try_parse(&self.id).is_ok()
                && route.instance == format!("@node:{}", self.id)
                && !route.external
                && route.host == s.address()
                && route.tcp == !matches!(s.kind, Kind::Http | Kind::Dashboard)
                && route.paths.is_empty()
                && route.redirect_to.is_none()
                && route.binding_port.is_none()
                && (!route.enabled || s.enabled),
            INVALID
        );
        if s.kind == Kind::Dashboard {
            hostname(&self.panel)?;
            ensure!(self.node == "local" && s.host != self.panel, INVALID);
        } else {
            ensure!(self.panel.is_empty() && self.node.is_empty(), INVALID);
        }
        if let Some(origin) = &self.origin {
            ensure!(
                s.kind == Kind::Reality && (31000..=31999).contains(&origin.address.port()),
                ORIGIN
            );
            if self.grant().is_some() {
                ensure!(
                    origin.address.ip() == Ipv4Addr::LOCALHOST
                        && origin.client == Ipv4Addr::LOCALHOST,
                    ORIGIN
                );
            } else {
                ensure!(
                    matches!(origin.address.ip(),std::net::IpAddr::V4(ip) if ip.is_private() && ip!=origin.client)
                        && origin.client.is_private(),
                    ORIGIN
                );
            }
            if route.enabled {
                routes::upstream(&origin.backend)?;
            }
        } else {
            ensure!(!route.enabled || s.kind != Kind::Reality, ORIGIN);
        }
        if route.enabled && !s.target.is_empty() {
            let addr = routes::upstream(&route.target)?;
            if self.grant().is_some() {
                ensure!(
                    addr.ip() == Ipv4Addr::LOCALHOST && (29000..=30999).contains(&addr.port()),
                    INELIGIBLE
                );
            }
        }
        Ok(())
    }
}

impl Route {
    pub(crate) fn terminates_tls(&self) -> bool {
        !self.tcp
            || self
                .editor
                .as_deref()
                .is_some_and(|r| r.spec.kind == Kind::Reality)
    }
}

// Compare exact path segments. No priority may silently replace a sibling,
// a generated path or a more specific child. A redirect can match several
// prefixes, so evaluate its destination with the real priority ordering.
fn check_http(paths: &[(String, usize, String)]) -> Result<()> {
    for (index, (a, priority, redirect)) in paths.iter().enumerate() {
        for (b, other, _) in &paths[..index] {
            ensure!(a != b, Msg("server.node_routes.duplicate"));
            ensure!(
                !(segment(a, b) && priority >= other || segment(b, a) && other >= priority),
                Msg("server.node_routes.priority")
            );
        }
        let mut next = redirect;
        for _ in 0..paths.len() {
            if next.is_empty() {
                break;
            }
            let Some((_, _, dest)) = paths
                .iter()
                .filter(|(p, _, _)| segment(p, next))
                .max_by_key(|(_, w, _)| w)
            else {
                break;
            };
            next = dest;
            ensure!(
                next.is_empty() || next != redirect,
                Msg("server.node_routes.loop")
            );
        }
    }
    Ok(())
}

pub(crate) fn check_port(all: &Table, port: u16, protocol: &str) -> Result<()> {
    if port != 0 {
        ensure!(
            all.values()
                .filter_map(|r| r.editor.as_deref())
                .all(|rule| !(rule.spec.enabled
                    && rule.spec.listen == port
                    && rule.spec.protocol() == protocol
                    || protocol == "tcp"
                        && rule
                            .origin
                            .as_ref()
                            .is_some_and(|o| o.address.port() == port))),
            Msg("server.node_routes.reserved")
        );
    }
    Ok(())
}

pub(crate) fn conflicts(all: &Table, host: &str, owner: &str) -> Result<()> {
    for entry in all.values().filter(|r| r.host == host) {
        if let Some(rule) = entry.editor.as_deref().filter(|r| r.spec.enabled) {
            ensure!(owner != "@panel", Msg("server.node_routes.panel"));
            if rule.spec.kind == Kind::Reality && rule.shadow == owner {
                continue;
            }
            if rule.spec.kind == Kind::Http && rule.spec.path != "/" {
                continue;
            }
            bail!(Msg("server.node_routes.sni"));
        }
    }
    Ok(())
}

pub(crate) fn validate(all: &Table) -> Result<()> {
    let mut hosts: BTreeMap<&str, Vec<&Rule>> = BTreeMap::new();
    let mut ports = BTreeSet::new();
    let mut origins = BTreeSet::new();
    let mut count = 0;
    for (key, route) in all {
        let Some(rule) = route.editor.as_deref() else {
            ensure!(!route.instance.starts_with("@node:"), INVALID);
            continue;
        };
        count += 1;
        ensure!(count <= LIMIT && key == &route.instance, INVALID);
        rule.check(route)?;
        let s = &rule.spec;
        if let Some(origin) = &rule.origin {
            ensure!(origins.insert(origin.address.port()), ORIGIN);
        }
        if !s.enabled {
            continue;
        }
        if s.dedicated() {
            ensure!(
                ports.insert((s.protocol(), s.listen))
                    && (s.kind == Kind::Udp || !all.contains_key(&s.address())),
                Msg("server.node_routes.reserved")
            );
        } else {
            hosts.entry(&route.host).or_default().push(rule);
        }
    }
    for (host, rules) in hosts {
        let generated = all.get(host);
        let mut paths = Vec::new();
        if let Some(base) = generated {
            ensure!(base.instance != "@panel", Msg("server.node_routes.panel"));
            if rules.len() == 1
                && rules[0].spec.kind == Kind::Reality
                && rules[0].shadow == base.instance
                && !base.tcp
                && !base.external
                && base.redirect_to.is_none()
                && !base.instance.starts_with('@')
            {
                continue;
            }
            ensure!(
                !base.tcp && !base.external && base.redirect_to.is_none(),
                Msg("server.node_routes.sni")
            );
            paths.push(("/".to_string(), 1, String::new()));
            for p in base.paths.keys() {
                paths.push((p.clone(), p.len() + 1, String::new()));
            }
        }
        for r in &rules {
            if r.spec.kind == Kind::Http {
                paths.push((
                    r.spec.path.clone(),
                    r.spec.weight(),
                    r.spec.redirect.clone(),
                ));
            } else {
                ensure!(
                    rules.len() == 1 && generated.is_none(),
                    Msg("server.node_routes.sni")
                );
            }
        }
        check_http(&paths)?;
    }
    Ok(())
}

pub(crate) fn panel_changed(all: &mut Table, primary: Option<&String>) {
    // A previous domain can change owners. Do not direct a sign-in to
    // it after removing the name or promoting another primary domain.
    for r in all.values_mut() {
        if let Some(editor) = r.editor.as_deref_mut()
            && editor.spec.kind == Kind::Dashboard
            && primary != Some(&editor.panel)
        {
            editor.spec.enabled = false;
            r.enabled = false;
        }
    }
}

pub(crate) fn shadows(all: &Table) -> BTreeSet<&str> {
    all.values()
        .filter_map(|r| r.editor.as_deref())
        .filter(|rule| {
            rule.spec.kind == Kind::Reality && rule.spec.enabled && !rule.shadow.is_empty()
        })
        .map(|r| r.spec.host.as_str())
        .collect()
}

pub(crate) async fn refresh(root: &Path, all: &mut Table, item: Option<&Deployment>) {
    if !all.values().any(|r| r.editor.is_some()) {
        return;
    }
    // Missing ownership proof blocks grant routes only. Keep unrelated
    // sites and redirects available while the grant file is repaired.
    let grants = route_guard::load(root).unwrap_or_default();
    for route in all.values_mut().filter(|r| r.editor.is_some()) {
        let rule = route.editor.as_deref_mut().unwrap();
        if !rule.spec.enabled || item.is_some_and(|i| !rule.belongs_to(&i.config.id())) {
            continue;
        }
        // This deployment is committed with the route table. Its new
        // release must survive even if the other endpoint is temporarily
        // unavailable. Compose keeps its installation lineage throughout.
        if let Some(deployed) = item.filter(|d| d.config.method != Method::Compose) {
            let id = deployed.config.id();
            if rule.spec.landing == id {
                rule.landing_identity.clone_from(&deployed.runtime.release);
            } else if rule.spec.target.strip_prefix("app:") == Some(&id) {
                rule.source_identity.clone_from(&deployed.runtime.release);
            }
        }
        let mut candidate = route.clone();
        if live::resolve(
            root,
            &mut candidate,
            &grants,
            live::Resolution::Refresh(item),
        )
        .await
        .is_ok()
        {
            *route = candidate;
        } else {
            route.enabled = false;
        }
    }
}

#[cfg(test)]
#[path = "../tests/cases/node_route_lifecycle.rs"]
mod lifecycle;
#[cfg(test)]
#[path = "../tests/cases/node_routes.rs"]
pub(crate) mod tests;
