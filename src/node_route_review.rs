//! A change is reviewed and then reconstructed from current local state under
//! deployment.lock. Neither a grant ID nor an old preview confers authority.
use super::*;
use crate::{
    gateway_tls, local_policy, traefik,
    util::{secure_eq, text},
};
use anyhow::Context as _;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Change {
    Save {
        id: String,
        rule: Draft,
    },
    Delete {
        id: String,
    },
    Grant {
        target: String,
        protocol: String,
        port: u16,
    },
    Revoke {
        id: String,
    },
}

struct State {
    context: Context,
    routes: Table,
    grants: Grants,
    apps: Vec<Value>,
    dashboard: bool,
    network: bool,
    external: bool,
    running: bool,
    revision: String,
}

impl State {
    async fn load(root: &Path, context: Context) -> Result<Self> {
        context.validate()?;
        let routes = routes::list(root)?;
        let grants = route_guard::load(root)?;
        let dashboard = !root.join("kept-apps").try_exists()? && crate::dashboard::enabled(root)?;
        let policy = local_policy::public();
        let network = local_policy::allowed(&policy, local_policy::Feature::Network);
        let external =
            network && local_policy::allowed(&policy, local_policy::Feature::RouteTargets);
        let running = traefik::running_verified().await?;
        let mut apps = Vec::new();
        let index = runtime::visit_active(root, |item| {
            let c = &item.config;
            let port = if live::available(item, "tcp", c.port)
                && crate::bindings::validate_port(c.port).is_ok()
            {
                c.port
            } else {
                0
            };
            let mut ports = BTreeSet::new();
            for p in &c.ports {
                let protocol = if p.protocol == Protocol::Tcp {
                    "tcp"
                } else {
                    "udp"
                };
                if (p.target != port || protocol == "udp")
                    && live::available(item, protocol, p.target)
                    && crate::bindings::validate_port(p.target).is_ok()
                {
                    ports.insert((p.target, protocol));
                }
            }
            if port != 0 || !ports.is_empty() {
                let bindings = ports
                    .into_iter()
                    .map(|(p, proto)| json!({"port":p,"protocol":proto}))
                    .collect::<Vec<_>>();
                apps.push(json!({"id":c.id(),"template":c.template,"running":item.runtime.running && !item.runtime.publication_pending,
                    "port":port,"bindings":bindings}));
            }
            Ok(())
        })?;
        apps.sort_by(|a, b| field(a, "id").cmp(field(b, "id")));
        let revision = digest(serde_json::to_vec(&(
            &context,
            &routes,
            &grants,
            index,
            dashboard,
            network,
            external,
            running,
            routes::listener_ports()?,
        ))?);
        Ok(Self {
            context,
            routes,
            grants,
            apps,
            dashboard,
            network,
            external,
            running,
            revision,
        })
    }

    async fn view(&self, dashboard_blocked: Option<Msg>) -> Result<Value> {
        use futures_util::{StreamExt, stream};
        // Check a few grants concurrently. A slow daemon or a dead target
        // does not prevent revocation from the editor.
        let grants = stream::iter(self.grants.values())
            .map(|g| async move {
                let available = tokio::time::timeout(Duration::from_secs(3), async {
                    self.external
                        && route_guard::check(g).await.is_ok()
                        && route_guard::listening(g).await
                })
                .await
                .unwrap_or(false);
                json!({
                    "id":g.id, "target":g.target, "protocol":g.protocol,
                    "port":g.port, "reachable":available, "xray":g.is_xray()
                })
            })
            .buffered(4)
            .collect::<Vec<_>>()
            .await;
        let (http, https) = routes::listener_ports()?;
        let mut rules = Vec::new();
        let mut listeners = Vec::new();
        let mut listener = |address: &str, port: u16, protocol: &str, description: &str| {
            listeners.push(json!({"address":address,"port":port,"protocol":protocol,"description":description}));
        };
        if routes::has_sites(&self.routes) {
            listener("*", http, "tcp", "HTTP → HTTPS");
            listener("*", https, "tcp", "HTTPS · SNI");
            listener("*", https, "udp", "HTTP/3");
        }
        let hidden = shadows(&self.routes);
        for (key, route) in &self.routes {
            let raw = route
                .host
                .strip_prefix(':')
                .and_then(|n| n.parse::<u16>().ok());
            let port = raw.unwrap_or(https);
            let host = if raw.is_some() {
                ""
            } else {
                route.host.as_str()
            };
            let enabled = key == &route.host && !hidden.contains(host);
            let tls = if raw.is_some() {
                "none"
            } else if route.tcp {
                "passthrough"
            } else {
                "terminate"
            };
            let protocol = route.editor.as_deref().map_or("tcp", |r| r.spec.protocol());
            if raw.is_some() && route.enabled && !route.external {
                listener("*", port, protocol, &route.instance);
            }
            let mut base = json!({"id":key,"owner":route.instance,"address":"*","listen":port,
                "protocol":protocol,"tls":tls,"enabled":enabled,"reachable":enabled && route.enabled && self.running && !route.external,
                "destination":route.target,"external":route.external});
            if let Some(editor) = route.editor.as_deref() {
                let d = &editor.spec;
                let grant = editor
                    .grant()
                    .and_then(|i| grants.iter().find(|g| g["id"] == i));
                let owner = if let Some(row) = grant {
                    field(row, "target")
                } else if d.kind == Kind::Dashboard {
                    &editor.panel
                } else {
                    d.target.strip_prefix("app:").unwrap_or("")
                };
                base["id"] = json!(editor.id);
                base["owner"] = json!(owner);
                base["enabled"] = json!(d.enabled);
                let site = if d.kind == Kind::Dashboard
                    && dashboard_blocked.is_none()
                    && self.dashboard
                    && self.context.node == "local"
                    && self.context.domain == editor.panel
                {
                    crate::dashboard::Site::active(&self.routes, route)
                } else {
                    None
                };
                base["reachable"] = json!(
                    route.enabled
                        && self.running
                        && (editor.grant().is_none()
                            || grant.is_some_and(|g| g["reachable"] == true))
                        && (d.kind != Kind::Dashboard || site.is_some())
                );
                base["source"] = json!("custom");
                base["destination"] = if d.kind == Kind::Dashboard {
                    json!(site.map(|s| s.destination()).unwrap_or_default())
                } else if !d.redirect.is_empty() {
                    json!(d.redirect)
                } else {
                    json!(format!("{owner} · {}", d.port))
                };
                base["rule"] = json!(d);
                if let Some(origin) = &editor.origin {
                    base["target_address"] = json!(origin.address);
                    if route.enabled {
                        listener(
                            &origin.address.ip().to_string(),
                            origin.address.port(),
                            "tcp",
                            &d.landing,
                        );
                    }
                }
                rules.push(base);
                continue;
            }
            let source = if route.instance == "@panel" {
                "panel"
            } else if crate::bindings::custom(route) {
                "legacy"
            } else {
                "app"
            };
            let owner = if source == "legacy" {
                route.instance.split_once(':').map_or("", |(_, id)| id)
            } else {
                &route.instance
            };
            base["owner"] = json!(owner);
            base["source"] = json!(source);
            if let Some(alias) = &route.redirect_to {
                base["destination"] = json!(format!("https://{alias}"));
            }
            base["rule"] = json!({"kind":if route.tcp{"sni"}else{"http"},"host":host,"path":if route.tcp{""}else{"/"},
                "priority":0,"target":owner,"port":route.binding_port.unwrap_or_default(),"landing":"",
                "listen":raw.unwrap_or_default(),"strip":false,"redirect":"","enabled":enabled});
            for (p, dest) in &route.paths {
                let mut row = base.clone();
                row["id"] = json!(format!("{key}{p}"));
                row["rule"]["path"] = json!(p);
                row["rule"]["priority"] = json!(1 + p.len());
                row["destination"] = json!(dest);
                rules.push(row);
            }
            rules.push(base);
        }
        for (port, name) in [
            (crate::bridge::PORT, "arivo-bridge.socket"),
            (traefik::API_PORT, "api@internal"),
        ] {
            listener("127.0.0.1", port, "tcp", name);
            rules.push(json!({"id":format!("@internal:{port}"),"source":"system","owner":"Arivo","enabled":self.running,
                "reachable":self.running,"address":"127.0.0.1","listen":port,"protocol":"tcp","tls":"none","destination":name,
                "rule":{"kind":"http","host":"","path":"/","priority":0,"target":"","port":0,"landing":"","listen":port,"strip":false,"redirect":"","enabled":self.running}}));
        }
        let mut result = json!({"revision":self.revision,"dashboard":self.dashboard,"running":self.running,
            "network_enabled":self.network,"external_enabled":self.external,"rules":rules,"apps":self.apps,
            "grants":grants,"listeners":listeners});
        if let Some(reason) = dashboard_blocked {
            result["dashboard_reason"] = json!(reason.english());
            result["labels"]["dashboard_reason"] = json!(reason.presentation());
        }
        ensure!(
            serde_json::to_vec(&result)?.len() < crate::broker::MAX_PACKET - 8192,
            Msg("server.ops.response_size")
        );
        Ok(result)
    }
}

struct Pending {
    routes: Table,
    grants: Grants,
    affected: BTreeSet<String>,
    restart: bool,
    start: bool,
    summary: Text,
    target: Option<String>,
    rule: String,
}

fn entrypoints(routes: &Table) -> BTreeSet<(String, String)> {
    let mut keys = BTreeSet::new();
    for r in routes.values().filter(|r| r.enabled && !r.external) {
        if r.host.starts_with(':') {
            let protocol = r
                .editor
                .as_deref()
                .map_or("tcp", |rule| rule.spec.protocol());
            keys.insert((protocol.to_owned(), r.host.clone()));
        } else {
            keys.insert(("https".to_owned(), String::new()));
        }
        if let Some(o) = r.editor.as_deref().and_then(|rule| rule.origin.as_ref()) {
            keys.insert(("origin".to_owned(), o.address.to_string()));
        }
    }
    keys
}

fn existing<'a>(all: &'a Table, id: &str, owner: bool) -> Result<&'a Rule> {
    let rule = all
        .get(&format!("@node:{id}"))
        .and_then(|r| r.editor.as_deref())
        .filter(|r| r.id == id)
        .ok_or(CHANGED)?;
    ensure!(
        owner || rule.spec.kind != Kind::Dashboard,
        Msg("server.api.denied")
    );
    Ok(rule)
}

fn port_free(root: &Path, draft: &Draft, old: Option<&Rule>) -> Result<()> {
    let p = draft.listen;
    if !draft.enabled || !draft.dedicated() {
        return Ok(());
    }
    let tcp = draft.kind == Kind::Tcp;
    if old.is_some_and(|r| r.spec.enabled && r.spec.kind == draft.kind && r.spec.listen == p) {
        return Ok(());
    }
    let free = runtime::reservations(root)?.iter().all(|r| {
        !(tcp && (r.host == p || r.published == p)
            || r.ports
                .iter()
                .any(|b| b.host == p && (b.protocol == Protocol::Tcp) == tcp))
    });
    ensure!(
        free && if tcp {
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, p)).is_ok()
        } else {
            UdpSocket::bind((Ipv4Addr::UNSPECIFIED, p)).is_ok()
        },
        Text {
            key: "server.checks.public_busy",
            args: json!({"port":p.to_string()})
        }
    );
    Ok(())
}

impl Pending {
    fn summary(&self, review: bool) -> Text {
        if review && self.start {
            Text {
                key: "server.node_routes.start",
                args: json!({"action":self.summary}),
            }
        } else {
            self.summary.clone()
        }
    }

    async fn build(root: &Path, before: &State, change: Change, new_id: String) -> Result<Self> {
        let mut next = before.routes.clone();
        let mut grants = before.grants.clone();
        let mut affected = BTreeSet::new();
        let mut target = None;
        let mut rule_id = String::new();
        let owner = before.context.owner;
        let (key, subject) = match change {
            Change::Save { id, rule: spec } => {
                spec.validate()?;
                // Review can precede the first discovery after an upgrade.
                // Keep the revision and rollback table as read from disk.
                if spec.enabled && spec.kind == Kind::Http {
                    routes::restore_stopped_paths(root, &mut next, &spec.host, None)?;
                }
                if spec.enabled && spec.dedicated() {
                    crate::bindings::validate_port(spec.listen)?;
                }
                if spec.enabled && spec.port != 0 {
                    crate::bindings::validate_port(spec.port)?;
                }
                let old = if id.is_empty() {
                    None
                } else {
                    Some(existing(&next, &id, owner)?)
                };
                let id = if id.is_empty() { new_id } else { id };
                let dashboard = spec.kind == Kind::Dashboard;
                let mut panel = String::new();
                let mut node = String::new();
                if dashboard {
                    ensure!(owner, Msg("server.api.denied"));
                    ensure!(
                        before.context.node == "local"
                            && (!spec.enabled
                                || before.dashboard
                                    && crate::dashboard::primary(
                                        &before.routes,
                                        &before.context.domain
                                    )
                                    .is_some()),
                        Msg("server.node_routes.alias")
                    );
                    panel = if spec.enabled {
                        before.context.domain.clone()
                    } else {
                        old.ok_or(INVALID)?.panel.clone()
                    };
                    node = before.context.node.clone();
                }
                if let Some(prior) = old {
                    affected.insert(prior.spec.address());
                }
                let host = spec.address();
                let mut shadow = String::new();
                if spec.kind == Kind::Reality
                    && let Some(base) = next.get(&host)
                    && (spec.landing == base.instance
                        || old.is_some_and(|r| r.spec.host == host && r.shadow == base.instance))
                {
                    shadow = base.instance.clone();
                }
                if spec.enabled && !spec.dedicated() {
                    ensure!(
                        host != before.context.domain,
                        Msg("server.node_routes.panel")
                    );
                    ensure!(
                        routes::managed_listener(&before.routes)?,
                        Msg("server.gateway.ports_busy")
                    );
                }
                port_free(root, &spec, old)?;
                let origin = if spec.kind != Kind::Reality {
                    None
                } else if !spec.enabled {
                    old.and_then(|r| r.origin.clone())
                } else {
                    Some(live::reserve(root, &next, old, &spec).await?)
                };
                target = origin.as_ref().map(|o| o.address.to_string());
                let enabled = spec.enabled;
                let mut route = Route {
                    instance: format!("@node:{id}"),
                    host: host.clone(),
                    external: false,
                    enabled: false,
                    target: String::new(),
                    redirect_to: None,
                    paths: BTreeMap::new(),
                    binding_port: None,
                    tcp: !matches!(spec.kind, Kind::Http | Kind::Dashboard),
                    editor: Some(Box::new(Rule {
                        id,
                        spec,
                        panel,
                        node,
                        shadow,
                        origin,
                        source_identity: String::new(),
                        landing_identity: String::new(),
                    })),
                };
                if enabled {
                    live::resolve(root, &mut route, &grants, live::Resolution::Review).await?;
                }
                affected.insert(host.clone());
                rule_id = route.instance.clone();
                next.insert(rule_id.clone(), route);
                (
                    if enabled {
                        "server.node_routes.save"
                    } else {
                        "server.node_routes.disable"
                    },
                    host,
                )
            }
            Change::Delete { id } => {
                let name = existing(&next, &id, owner)?.spec.address();
                affected.insert(name.clone());
                next.remove(&format!("@node:{id}"));
                ("server.node_routes.delete", name)
            }
            Change::Grant {
                target,
                protocol,
                port,
            } => {
                ensure!(owner && before.external, Msg("server.api.denied"));
                let g =
                    route_guard::prepare(root, &grants, &new_id, &target, &protocol, port).await?;
                grants.insert(new_id, g);
                (
                    "server.node_routes.grant",
                    format!("{target} · {port}/{protocol}"),
                )
            }
            Change::Revoke { id } => {
                ensure!(owner, Msg("server.api.denied"));
                let g = grants.remove(&id).ok_or(CHANGED)?;
                next.retain(|_, r| {
                    let Some(grant) = r.editor.as_deref().and_then(Rule::grant) else {
                        return true;
                    };
                    if grant == id {
                        affected.insert(r.host.clone());
                        return false;
                    }
                    // A local policy change can precede discovery. Withdraw
                    // the other blocked relays in this same reviewed table,
                    // keeping their grants and the user's rules for recovery.
                    if !before.external && r.enabled {
                        affected.insert(r.host.clone());
                        r.enabled = false;
                    }
                    true
                });
                (
                    "server.node_routes.revoke",
                    format!("{} · {}/{}", g.target, g.port, g.protocol),
                )
            }
        };
        validate(&next)?;
        let restart = before.running && entrypoints(&next) != entrypoints(&before.routes);
        let start = !before.running && next != before.routes && gateway::active(&next);
        if restart || start {
            let sites = if start { &next } else { &before.routes };
            affected.extend(
                sites
                    .values()
                    .filter(|r| r.enabled && !r.external)
                    .map(|r| r.host.clone()),
            );
        }
        let summary = Text {
            key,
            args: json!({"target":subject}),
        };
        Ok(Self {
            routes: next,
            grants,
            affected,
            restart,
            start,
            summary,
            target,
            rule: rule_id,
        })
    }

    async fn publish(&self, root: &Path, before: &State) -> Result<()> {
        // Grant creation does not change any route. Revoke in the opposite
        // order so no proxy ever directs a connection to a released socket.
        if self.routes != before.routes {
            let certs = gateway_tls::certificates(root, Engine::Traefik, &self.routes)?;
            Box::pin(traefik::candidate(root, &self.routes, &certs)).await?;
            if let Some(selected) = self.routes.get(&self.rule).filter(|r| r.enabled) {
                // The candidate can outlive a service restart. Compare the
                // real owner and destination again before publication.
                let mut current = selected.clone();
                live::resolve(root, &mut current, &self.grants, live::Resolution::Confirm).await?;
                ensure!(&current == selected, CHANGED);
            }
            let restore = async |root: &Path| -> Result<()> {
                if before.running {
                    Box::pin(routes::apply(root, &before.routes)).await
                } else if self.start {
                    traefik::restore_start(root).await
                } else {
                    Ok(())
                }
            };
            let apply = async |root: &Path, table: &Table| -> Result<()> {
                if table == &before.routes {
                    restore(root).await?;
                    // A write failure before rename leaves the original
                    // table intact. If durability is still in doubt, keep
                    // the journal for discovery after commit_table returns.
                    if self.start && routes::list(root).as_ref().ok() == Some(table) {
                        routes::finish_restored_start(root)?;
                    }
                    return Ok(());
                }
                Box::pin(gateway::apply_routes(
                    root,
                    Engine::Traefik,
                    table,
                    Some(before.running),
                ))
                .await?;
                let verified = async {
                    if let Some(route) = table.get(&self.rule).filter(|r| r.enabled)
                        && let Some(r) = route.editor.as_deref().filter(|r| r.origin.is_some())
                    {
                        live::verify_origin(root, r).await?;
                    }
                    if self.restart || self.start {
                        gateway::verify_panel(root, table).await?;
                    }
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                if let Err(e) = verified {
                    restore(root)
                        .await
                        .map_err(|error| Msg("server.gateway.recovery_error").because(error))?;
                    if self.start {
                        routes::finish_restored_start(root)?;
                    }
                    return Err(e);
                }
                Ok(())
            };
            Box::pin(routes::commit_table(
                root,
                &before.routes,
                &self.routes,
                || Ok(()),
                apply,
            ))
            .await?;
            if before.running || self.start {
                fs::remove_file(root.join(routes::REFRESH))
                    .context(crate::broker::MissingMutationReply)?;
            }
        }
        if self.grants != before.grants
            && let Err(error) = route_guard::publish(root, &self.grants).await
        {
            if self.routes != before.routes {
                // Revocation has priority. Restoring a withdrawn route here
                // could point it at a different owner. Report the partial state.
                return Err(Msg("server.node_routes.partial").because(error));
            }
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) async fn dispatch(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let context: Context = serde_json::from_value(data["context"].clone()).map_err(|_| INVALID)?;
    let before = State::load(root, context).await?;
    if op == "traefik-routes" {
        let blocked = if before.context.node == "local"
            && before.running
            && before.dashboard
            && before
                .routes
                .values()
                .any(|route| crate::dashboard::Site::active(&before.routes, route).is_some())
        {
            match routes::refresh_marker(root) {
                Ok(Some(_)) => Some(crate::dashboard::REFRESHING),
                Ok(None)
                    if matches!(traefik::dashboard_pending(root, &before.routes), Ok(false)) =>
                {
                    None
                }
                _ => Some(traefik::DASHBOARD_REFRESH),
            }
        } else {
            None
        };
        return before.view(blocked).await;
    }
    ensure!(
        matches!(op, "traefik-plan" | "traefik-apply") && before.network,
        Msg("server.api.denied")
    );
    let apply = op == "traefik-apply";
    let change: Change = serde_json::from_value(data["change"].clone()).map_err(|_| INVALID)?;
    ensure!(data["revision"] == before.revision, CHANGED);
    let at = crate::now();
    let (nonce, expires) = if apply {
        let expires = data["expires"].as_i64().ok_or(CHANGED)?;
        let token = text(data, "plan")?;
        ensure!(
            data["confirm"] == true
                && expires > at
                && expires <= at + 300
                && token.len() == 100
                && Uuid::try_parse(text(data, "request_id")?).is_ok(),
            CHANGED
        );
        let id = token.get(..36).ok_or(CHANGED)?;
        ensure!(Uuid::try_parse(id).is_ok(), CHANGED);
        (id.to_string(), expires)
    } else {
        (Uuid::new_v4().to_string(), at + 300)
    };
    let pending = Box::pin(Pending::build(root, &before, change, nonce.clone())).await?;
    let hash = digest(serde_json::to_vec(&(
        &nonce,
        expires,
        &before.revision,
        &data["change"],
        &pending.routes,
        &pending.grants,
        &pending.affected,
        pending.restart,
        pending.start,
    ))?);
    let plan = format!("{nonce}{hash}");
    let summary = pending.summary(!apply);
    let mut result = json!({"summary":summary.english(),"labels":{"summary":summary},"revision":before.revision});
    if let Some(address) = &pending.target {
        result["target_address"] = json!(address);
    }
    if !apply {
        result["start"] = json!(pending.start);
        result["expires"] = json!(expires);
        result["plan"] = json!(plan);
        result["change"] = data["change"].clone();
        result["restart"] = json!(pending.restart);
        result["affected"] = json!(pending.affected);
        result["blocked"] = json!([]);
        return Ok(result);
    }
    ensure!(
        secure_eq(text(data, "plan")?, &plan) && expires > crate::now(),
        CHANGED
    );
    Box::pin(pending.publish(root, &before)).await?;
    let committed = State::load(root, before.context).await?;
    ensure!(
        committed.routes == pending.routes && committed.grants == pending.grants,
        CHANGED
    );
    result["request_id"] = data["request_id"].clone();
    result["revision"] = json!(committed.revision);
    result["applied"] = json!(true);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_routes::tests::example;

    #[tokio::test]
    async fn dashboard_view_requires_the_current_local_primary_and_canonical_rule_id() -> Result<()>
    {
        let panel = "panel.example.org";
        let mut origin = example(Kind::Http, panel, "/", 8731, 0);
        origin.instance = "@panel".into();
        origin.target = "127.0.0.1:8731".into();
        origin.editor = None;
        let dashboard = example(Kind::Dashboard, "dash.example.org", "", 0, 0);
        let id = dashboard.editor.as_ref().unwrap().id.clone();
        let mut snapshot = State {
            context: Context {
                node: "local".into(),
                domain: panel.into(),
                owner: true,
            },
            routes: Table::from([
                (panel.into(), origin),
                (dashboard.instance.clone(), dashboard),
            ]),
            grants: Grants::new(),
            apps: vec![],
            dashboard: true,
            network: true,
            external: false,
            running: true,
            revision: String::new(),
        };
        let view = async |state: &State| -> Result<Value> {
            Ok(state.view(None).await?["rules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .unwrap()
                .clone())
        };
        let active = view(&snapshot).await?;
        let interrupted = snapshot.view(Some(traefik::DASHBOARD_REFRESH)).await?;
        assert_eq!(
            interrupted["labels"]["dashboard_reason"]["key"],
            "server.dashboard.refresh"
        );
        assert!(
            interrupted["rules"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == id
                    && row["reachable"] == false
                    && row["destination"] == "")
        );
        assert_eq!(
            active["destination"],
            format!("https://{panel}/#traefik-dashboard/local/{id}")
        );
        assert_eq!(active["reachable"], true);
        let home = tempfile::tempdir()?;
        for running in [true, false] {
            snapshot.running = running;
            let plan = Pending::build(
                home.path(),
                &snapshot,
                Change::Delete { id: id.clone() },
                String::new(),
            )
            .await?;
            assert_eq!(plan.start, !running);
            assert!(!plan.restart);
            assert_eq!(plan.affected.contains(panel), !running);
            assert_eq!(
                plan.summary(true).english().contains("starts Traefik"),
                !running
            );
            assert!(plan.summary(true).english().contains("dash.example.org"));
            assert_eq!(plan.summary(false).key, "server.node_routes.delete");
            let mut rule = existing(&snapshot.routes, &id, true)?.spec.clone();
            rule.enabled = false;
            let disabled = Pending::build(
                home.path(),
                &snapshot,
                Change::Save {
                    id: id.clone(),
                    rule,
                },
                String::new(),
            )
            .await?;
            assert_eq!(disabled.start, !running);
            assert_eq!(disabled.affected, plan.affected);
        }
        let primary = snapshot.routes.remove(panel).unwrap();
        let last = Pending::build(
            home.path(),
            &snapshot,
            Change::Delete { id: id.clone() },
            String::new(),
        )
        .await?;
        assert!(!last.start && !last.restart && last.routes.is_empty());
        snapshot.routes.insert(panel.into(), primary);
        snapshot.running = true;
        snapshot.context.domain = "new.example.org".into();
        assert_eq!(view(&snapshot).await?["destination"], "");
        snapshot.context.domain = panel.into();
        snapshot.routes.get_mut(panel).unwrap().external = true;
        let external = view(&snapshot).await?;
        assert_eq!(external["destination"], "");
        assert_eq!(external["reachable"], false);
        Ok(())
    }

    #[tokio::test]
    async fn stopped_compose_paths_from_019_are_reserved_before_and_during_discovery() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let host = "shop.test";
        let child = "/api/private";
        let mut item = Deployment {
            config: serde_json::from_value(json!({
                "project":"shop", "instance":"prod", "method":"compose", "service":"front",
                "port":8080, "domains":[host],
                "paths":[{"prefix":child, "service":"worker", "port":8081}]
            }))?,
            runtime: crate::deploy::Runtime {
                release: Uuid::new_v4().to_string(),
                ..Default::default()
            },
        };
        fs::create_dir_all(runtime::control_dir(root, &item))?;
        runtime::save(root, &item)?;
        let file = root.join("routes.json");
        let old = json!({(host):{"host":host,"instance":"shop:prod","target":"",
            "enabled":false,"external":false,"tcp":false}});
        fs::write(&file, old.to_string())?;
        let before = routes::list(root)?;
        let mut next = before.clone();
        routes::restore_stopped_paths(root, &mut next, host, None)?;
        assert_eq!(routes::list(root)?, before);
        assert_eq!(next[host].paths[child], "");
        assert!(!next[host].enabled && next[host].target.is_empty());
        let mut rule = example(Kind::Http, host, child, 0, 0);
        rule.target.clear();
        let spec = &mut rule.editor.as_mut().unwrap().spec;
        spec.target.clear();
        spec.redirect = "/public".into();
        let key = rule.instance.clone();
        next.insert(key.clone(), rule.clone());
        assert!(validate(&next).is_err());
        rule.editor.as_mut().unwrap().spec.path = "/api".into();
        next.insert(key.clone(), rule.clone());
        validate(&next)?;

        let mut saved = before;
        saved.insert(key, rule);
        fs::write(&file, serde_json::to_vec(&saved)?)?;
        crate::runtime::lifecycle_tests::SANDBOX
            .scope(root.into(), async {
                item.runtime.publication_pending = true;
                runtime::save(root, &item)?;
                routes::refresh(root).await?;
                assert_eq!(routes::list(root)?, saved);
                item.runtime.publication_pending = false;
                runtime::save(root, &item)?;
                fs::write(root.join("blocked-proxy"), b"1")?;
                assert!(routes::refresh(root).await.is_err());
                assert_eq!(routes::list(root)?, saved);
                fs::remove_file(root.join("blocked-proxy"))?;
                routes::refresh(root).await?;
                assert_eq!(routes::list(root)?, next);
                assert_eq!(
                    serde_json::from_slice::<Table>(&fs::read(root.join("published"))?)?,
                    next
                );
                Ok::<_, anyhow::Error>(())
            })
            .await
    }

    #[tokio::test]
    async fn revoke_before_discovery_respects_the_current_external_policy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let revoked = Uuid::new_v4().to_string();
        let retained = Uuid::new_v4().to_string();
        let mut site = example(Kind::Http, "shop.test", "/", 8080, 0);
        site.editor = None;
        site.instance = "shop:prod".into();
        let mut first = example(Kind::Http, "shop.test", "/api", 9100, 0);
        let mut second = example(Kind::Tcp, "", "", 9101, 8443);
        let mut grants = Grants::new();
        for (route, id, listen) in [
            (&mut first, &revoked, 29001),
            (&mut second, &retained, 29002),
        ] {
            let spec = &mut route.editor.as_mut().unwrap().spec;
            spec.target = format!("grant:{id}");
            route.target = format!("127.0.0.1:{listen}");
            grants.insert(
                id.clone(),
                serde_json::from_value(json!({
                    "id":id, "target":"systemd:example.service", "port":spec.port,
                    "protocol":"tcp", "listen":listen, "group":"/system.slice/example.service",
                    "container":null, "executable":digest("example"), "xray":false
                }))?,
            );
        }
        let mut before = State {
            context: Context {
                node: "local".into(),
                domain: String::new(),
                owner: true,
            },
            routes: Table::from([
                (site.host.clone(), site.clone()),
                (first.instance.clone(), first.clone()),
                (second.instance.clone(), second.clone()),
            ]),
            grants,
            apps: vec![],
            dashboard: false,
            network: true,
            external: true,
            running: true,
            revision: String::new(),
        };
        validate(&before.routes)?;
        for external in [true, false] {
            before.external = external;
            let pending = Pending::build(
                dir.path(),
                &before,
                Change::Revoke {
                    id: revoked.clone(),
                },
                String::new(),
            )
            .await?;
            assert!(!pending.routes.contains_key(&first.instance));
            assert!(!pending.grants.contains_key(&revoked));
            assert_eq!(pending.grants[&retained], before.grants[&retained]);
            assert_eq!(pending.routes[&site.host], site);
            let other = &pending.routes[&second.instance];
            assert_eq!(other.enabled, external);
            assert_eq!(other.editor, second.editor);
            assert_eq!(pending.restart, !external);
            assert_eq!(pending.affected.contains(&second.host), !external);
            assert!(pending.affected.contains(&first.host));
        }
        Ok(())
    }
}
