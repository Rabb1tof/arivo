//! Build a bounded dependency graph from deployment receipts and installed
//! routes. Raw configuration, environment, commands and URLs stay on the node.
use crate::{
    broker::Task,
    deploy::{Deployment, Method, Protocol},
    fleet::Fleet,
    language::{Msg, Text},
    node::Node,
    node_routes::Kind,
    permission::{self, Mode, Policy},
    routes::Route,
    runtime,
    util::{digest, field, ident, text},
};
use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    time::Duration,
};

const MANUAL: &str = "map-links";
const MAX_LOCAL: usize = 900;
const MAX_ALL: usize = 6000;

#[derive(Clone, Serialize, Deserialize)]
struct Object {
    node: String,
    owner: String,
    kind: String,
    label: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    caption: Value,
    // Only public deployment, service and domain identifiers for navigation.
    reference: String,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Link {
    from: String,
    to: String,
    evidence: String,
    reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    reason_key: String,
}
// Port labels are part of existing vertex IDs and both port and proxy
// names can appear in an approved link. Reproduce the v1 source exactly.
// Only facts reproducing the complete source may supply a translation.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Caption {
    Published(u16),
    App(u16),
    Unit(u16),
    Forward {
        udp: bool,
        host: u16,
        target: u16,
        public: bool,
    },
    Local(u16),
    Path {
        port: u16,
        prefix: String,
    },
    Proxy {
        host: String,
        engine: String,
    },
}
impl Caption {
    fn parts(&self) -> (String, Text) {
        let literal = |s: String| (s.clone(), Text::literal(s));
        let port = |key, number: &u16| Text {
            key,
            args: json!({"port":number.to_string()}),
        };
        match self {
            Self::Published(p) => (
                format!("TCP {p} · публикация по IP"),
                port("server.map.published", p),
            ),
            Self::App(p) => (format!("TCP {p} · приложение"), port("server.map.app", p)),
            Self::Unit(p) => (format!("TCP {p} · служба"), port("server.map.unit", p)),
            Self::Local(p) => literal(format!("TCP {p} · localhost")),
            Self::Path { port, prefix } => literal(format!("TCP {port} · {prefix}")),
            Self::Forward {
                udp,
                host,
                target,
                public,
            } => {
                let protocol = if *udp { "UDP" } else { "TCP" };
                if *public {
                    (
                        format!("{protocol} {host} → {target} · публичный"),
                        Text {
                            key: "server.map.public",
                            args: json!({"protocol":protocol,"host":host.to_string(),"target":target.to_string()}),
                        },
                    )
                } else {
                    literal(format!("{protocol} {host} → {target} · localhost"))
                }
            }
            Self::Proxy { host, engine } => {
                let (name, mode) = match engine.as_str() {
                    "external" => ("Внешний прокси", Msg("server.map.external").presentation()),
                    "caddy" => ("Caddy", Text::literal("Caddy")),
                    "traefik" => ("Traefik", Text::literal("Traefik")),
                    _ => (
                        "Прокси неактивен",
                        Msg("server.map.inactive").presentation(),
                    ),
                };
                (
                    format!("{name} · {host}"),
                    Text {
                        key: "server.map.proxy",
                        args: json!({"mode":mode,"host":host}),
                    },
                )
            }
        }
    }
}

impl Object {
    fn title(&self) -> Text {
        if !matches!(self.kind.as_str(), "proxy" | "port") {
            return Text::literal(&self.label);
        }
        if let Ok(caption) = serde_json::from_value::<Caption>(self.caption.clone())
            && (self.kind == "proxy") == matches!(caption, Caption::Proxy { .. })
        {
            let (source, text) = caption.parts();
            if source == self.label {
                return text;
            }
        }
        Text::original(&self.label)
    }
    fn preview(&self) -> Text {
        Text {
            key: "server.map.entry",
            args: json!({"node":self.node,"owner":self.owner,"label":self.title()}),
        }
    }
    fn display(&self) -> Value {
        let mut row = json!(self);
        row.as_object_mut().unwrap().remove("caption");
        if matches!(self.kind.as_str(), "proxy" | "port") {
            let text = self.title();
            if text.key == "server.map.proxy" {
                row["labels"]["short"] = text.args["mode"].clone();
            }
            row["label"] = json!(text.to_string());
            row["labels"]["label"] = json!(text);
        }
        row
    }
}
impl Link {
    fn display(&self) -> Value {
        let text = Msg::known(&self.reason_key)
            .filter(|m| {
                matches!(
                    m.0,
                    "server.map.port"
                        | "server.map.route"
                        | "server.map.disabled"
                        | "server.map.sni"
                        | "server.map.reality"
                        | "server.map.http"
                        | "server.map.depends"
                        | "server.map.hint"
                        | "server.map.volume"
                        | "server.map.instance"
                        | "server.map.manual"
                ) && m.english() == self.reason
            })
            .map(Msg::presentation)
            .unwrap_or_else(|| Text::original(&self.reason));
        json!({"from":self.from,"to":self.to,"evidence":self.evidence,"reason":text.to_string(),"labels":{"reason":text}})
    }
}
#[derive(Serialize, Deserialize, Default)]
struct Map {
    objects: BTreeMap<String, Object>,
    // Older hubs ignore these vertices and cannot attach the incident links.
    // A current hub requires a whole-node proxy grant before merging them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    route_objects: BTreeMap<String, Object>,
    links: BTreeSet<Link>,
    partial: bool,
}
impl Map {
    fn object(
        &mut self,
        kind: &str,
        owner: &str,
        key: &str,
        label: &str,
        reference: &str,
    ) -> String {
        let id = digest(format!("{kind}\n{owner}\n{key}"))[..32].to_owned();
        if self.objects.len() + self.route_objects.len() >= MAX_LOCAL
            && !self.objects.contains_key(&id)
        {
            self.partial = true;
            return id;
        }
        self.objects.insert(
            id.clone(),
            Object {
                node: String::new(),
                owner: owner.into(),
                kind: kind.into(),
                label: label.chars().take(280).collect(),
                caption: Value::Null,
                reference: reference.chars().take(255).collect(),
            },
        );
        id
    }
    fn connect(&mut self, from: &str, to: &str, evidence: &str, reason: Msg) {
        if from != to && self.objects.contains_key(from) && self.objects.contains_key(to) {
            if self.links.len() >= MAX_LOCAL * 2 {
                self.partial = true;
                return;
            }
            self.links.insert(Link {
                from: from.into(),
                to: to.into(),
                evidence: evidence.into(),
                reason: reason.english(),
                reason_key: reason.0.into(),
            });
        }
    }
    fn binding(&mut self, owner: &str, caption: Caption, service: &str) -> String {
        self.binding_for(owner, caption, service, service)
    }
    fn binding_for(&mut self, owner: &str, caption: Caption, service: &str, key: &str) -> String {
        let (label, _) = caption.parts();
        let id = self.object("port", owner, &format!("{key}/{label}"), &label, "");
        if let Some(item) = self.objects.get_mut(&id) {
            item.caption = json!(caption);
        }
        self.connect(&id, service, "confirmed", Msg("server.map.port"));
        id
    }
    fn route(&mut self, owner: &str, r: &Route, engine: &str, port: &str) {
        if r.host.starts_with(':') {
            return;
        }
        let domain = self.object("domain", owner, &r.host, &r.host, &r.host);
        let caption = Caption::Proxy {
            host: match r.editor.as_deref() {
                Some(e) if e.spec.kind == Kind::Http => format!("{}{}", r.host, e.spec.path),
                _ => r.host.clone(),
            },
            engine: if r.external { "external" } else { engine }.into(),
        };
        // A proxy vertex represents one route. Sharing it across hosts would
        // incorrectly mark unrelated sites as affected by a service stop.
        let key = if r.editor.is_some() {
            format!("{}/{}", r.instance, r.host)
        } else {
            r.host.clone()
        };
        let proxy = self.object("proxy", owner, &key, &caption.parts().0, "");
        if let Some(item) = self.objects.get_mut(&proxy) {
            item.caption = json!(caption);
        }
        self.connect(
            &domain,
            &proxy,
            "confirmed",
            if r.enabled {
                Msg("server.map.route")
            } else {
                Msg("server.map.disabled")
            },
        );
        self.connect(
            &proxy,
            port,
            "confirmed",
            if r.tcp {
                Msg("server.map.sni")
            } else {
                Msg("server.map.http")
            },
        );
    }
}

fn database(image: &str) -> bool {
    let image = image.split('@').next().unwrap_or("");
    let repo = image
        .rsplit_once(':')
        .filter(|(_, tag)| !tag.contains('/'))
        .map_or(image, |(name, _)| name);
    let repo = repo.strip_prefix("docker.io/").unwrap_or(repo);
    let repo = repo.strip_prefix("library/").unwrap_or(repo);
    matches!(
        repo,
        "postgres"
            | "mysql"
            | "mariadb"
            | "redis"
            | "mongo"
            | "cassandra"
            | "valkey/valkey"
            | "timescale/timescaledb"
            | "pgvector/pgvector"
            | "clickhouse/clickhouse-server"
            | "bitnami/postgresql"
            | "bitnami/redis"
            | "bitnami/mariadb"
            | "bitnami/mysql"
    )
}

// Only exact references to a service on a shared Compose network count as
// hints. A URL may contain credentials, so return names already in the model.
fn hints(v: &Value, known: &serde_json::Map<String, Value>) -> BTreeSet<String> {
    let nets = |entry: &Value| -> BTreeSet<String> {
        entry["networks"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| BTreeSet::from(["default".into()]))
    };
    let networks = nets(v);
    let mut result = BTreeSet::new();
    let mut consider = |key: &str, val: &str| {
        let key = key.to_ascii_uppercase();
        if val.len() > 4096 || val.contains('$') {
            return;
        }
        let host = if key.ends_with("_HOST")
            || matches!(key.as_str(), "PGHOST" | "REDIS_HOSTNAME" | "DB_HOSTNAME")
        {
            val.split_once(':')
                .filter(|(_, port)| port.parse::<u16>().is_ok())
                .map_or(val, |(name, _)| name)
                .to_owned()
        } else if key.ends_with("_URL")
            || key.ends_with("_URI")
            || key.ends_with("_DSN")
            || key == "DSN"
        {
            let Ok(url) = url::Url::parse(val) else {
                return;
            };
            let Some(name) = url.host_str() else { return };
            name.to_owned()
        } else {
            return;
        };
        if let Some(other) = known.get(&host)
            && !networks.is_disjoint(&nets(other))
        {
            result.insert(host);
        }
    };
    let vars = &v["environment"];
    if let Some(map) = vars.as_object() {
        for (k, v) in map {
            if let Some(value) = v.as_str() {
                consider(k, value)
            }
        }
    } else if let Some(list) = vars.as_array() {
        for (k, v) in list
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|s| s.split_once('='))
        {
            consider(k, v)
        }
    }
    result
}
fn relations(g: &mut Map, app: &Deployment, model: &Value, services: &BTreeMap<String, String>) {
    let Some(rows) = model["services"].as_object() else {
        return;
    };
    let owner = app.config.id();
    for (name, v) in rows {
        let Some(source) = services.get(name) else {
            continue;
        };
        let deps = &v["depends_on"];
        let known = deps
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(
                deps.as_object()
                    .into_iter()
                    .flat_map(|m| m.keys().map(String::as_str)),
            )
            .collect::<BTreeSet<_>>();
        for label in &known {
            if let Some(target) = services.get(*label) {
                g.connect(source, target, "confirmed", Msg("server.map.depends"))
            }
        }
        for label in hints(v, rows) {
            if !known.contains(label.as_str())
                && let Some(target) = services.get(&label)
            {
                g.connect(source, target, "inferred", Msg("server.map.hint"))
            }
        }
        for volume in v["volumes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Some((name, _)) = volume.split_once(':')
                && ident(name).is_ok()
                && model["volumes"].get(name).is_some()
            {
                let full = format!("{}_{name}", app.config.runtime());
                let target = g.object("volume", &owner, name, name, &full);
                g.connect(source, &target, "confirmed", Msg("server.map.volume"));
            }
        }
    }
}

fn frozen(root: &Path, app: &Deployment) -> Result<(Value, Value)> {
    let dir = runtime::control_dir(root, app);
    let model = serde_json::from_slice(&runtime::read_limited(
        &dir.join("compose.json"),
        4 * 1024 * 1024,
    )?)?;
    // The pinned service image in compose.json is an internal release tag.
    // Use the frozen source, never a newer checkout, to recognize DB images.
    let source = if app.config.template.is_empty() {
        "compose-source.yaml"
    } else {
        "template.yaml"
    };
    let original = runtime::read_limited(&dir.join(source), 256 * 1024)
        .ok()
        .and_then(|b| serde_saphyr::from_slice::<Value>(&b).ok())
        .unwrap_or_default();
    Ok((model, original))
}

struct AppServices {
    primary: String,
    paths: BTreeMap<String, (u16, String)>,
}

fn add_app(
    g: &mut Map,
    app: &Deployment,
    stack: Option<(Value, Value)>,
    docker: &Value,
    paths: &[&Route],
    engine: &str,
) -> AppServices {
    let c = &app.config;
    let owner = c.id();
    let id = g.object("instance", &owner, &owner, &owner, &owner);
    let primary = app
        .runtime
        .primary
        .as_ref()
        .or_else(|| {
            app.runtime
                .targets
                .first()
                .filter(|_| app.runtime.targets.len() == 1)
        })
        .cloned()
        .unwrap_or_default();
    let mut services = BTreeMap::new();
    if let Some((model, original)) = stack {
        for name in model["services"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys())
        {
            if ident(name).is_err() {
                g.partial = true;
                continue;
            }
            let ref_id = docker
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| {
                    row["stack"] == c.runtime()
                        && row["service"] == *name
                        && app
                            .runtime
                            .targets
                            .contains(&format!("docker:{}", field(row, "name")))
                })
                .map(|r| format!("docker:{}", field(r, "name")))
                .unwrap_or_else(|| {
                    if name == &c.service {
                        primary.clone()
                    } else {
                        String::new()
                    }
                });
            let is_db = database(field(&original["services"][name], "image"))
                || database(field(&model["services"][name], "image"));
            let svc = g.object(
                if is_db { "database" } else { "service" },
                &owner,
                name,
                name,
                &ref_id,
            );
            g.connect(&id, &svc, "confirmed", Msg("server.map.instance"));
            services.insert(name.clone(), svc);
        }
        relations(g, app, &model, &services);
    }
    if services.is_empty() {
        if c.method == Method::Compose {
            g.partial = true
        }
        for target in &app.runtime.targets {
            let display = target
                .split_once(':')
                .map_or(target.as_str(), |(_, value)| value);
            let name = if &primary == target {
                c.service.as_str()
            } else {
                display
            };
            let kind = if c.method == Method::Docker && database(&c.source) {
                "database"
            } else {
                "service"
            };
            let svc = g.object(kind, &owner, name, display, target);
            g.connect(&id, &svc, "confirmed", Msg("server.map.instance"));
            services.insert(name.into(), svc);
        }
    }
    let primary = services.get(&c.service).unwrap_or(&id);
    if c.host_port() > 0 {
        g.binding(&owner, Caption::Local(c.host_port()), primary);
    }
    if c.publish > 0 {
        g.binding(&owner, Caption::Published(c.publish), primary);
    }
    for p in &c.ports {
        g.binding(
            &owner,
            Caption::Forward {
                udp: matches!(p.protocol, Protocol::Udp),
                host: p.host,
                target: p.target,
                public: p.public,
            },
            primary,
        );
    }
    let app_services = AppServices {
        primary: primary.clone(),
        paths: c
            .paths
            .iter()
            .filter_map(|p| {
                let service = services.get(&p.service)?;
                Some((p.prefix.clone(), (p.port, service.clone())))
            })
            .collect(),
    };
    for r in paths
        .iter()
        .filter(|r| crate::bindings::belongs_to(r, &owner))
    {
        let port = r.binding_port.unwrap_or(if c.host_port() > 0 {
            c.host_port()
        } else {
            c.port
        });
        if port == 0 {
            continue;
        }
        let target = g.binding(&owner, Caption::App(port), primary);
        g.route(&owner, r, engine, &target);
        for prefix in r.paths.keys() {
            if let Some((port, service)) = app_services.paths.get(prefix) {
                let key = g.binding(
                    &owner,
                    Caption::Path {
                        port: *port,
                        prefix: prefix.clone(),
                    },
                    service,
                );
                g.route(&owner, r, engine, &key);
            }
        }
    }
    app_services
}

fn editor_routes(
    g: &mut Map,
    root: &Path,
    paths: &BTreeMap<String, Route>,
    apps: &BTreeMap<String, AppServices>,
) {
    let mut rules = paths
        .values()
        .filter_map(|r| {
            let rule = r.editor.as_deref()?;
            (rule.spec.enabled && !rule.spec.target.is_empty()).then_some((r, rule))
        })
        .peekable();
    if rules.peek().is_none() {
        return;
    }
    let base = g.objects.keys().cloned().collect::<BTreeSet<_>>();
    let grants = crate::route_guard::load(root).unwrap_or_default();
    for (r, rule) in rules {
        let spec = &rule.spec;
        let (owner, service, caption) = if let Some(app) = spec.target.strip_prefix("app:") {
            let Some(services) = apps.get(app) else {
                g.partial = true;
                continue;
            };
            (app, services.primary.clone(), Caption::App(spec.port))
        } else {
            let Some(grant) = spec
                .target
                .strip_prefix("grant:")
                .and_then(|id| grants.get(id))
                .filter(|v| {
                    v.port == spec.port
                        && v.protocol == spec.protocol()
                        && (spec.kind != Kind::Reality || v.is_xray())
                        && (!r.enabled || r.target == format!("127.0.0.1:{}", v.listen))
                })
            else {
                g.partial = true;
                continue;
            };
            let target = &grant.target;
            let Ok((_, name)) = crate::broker::unit(target) else {
                g.partial = true;
                continue;
            };
            let service = g.object("service", "", target, name, target);
            ("", service, Caption::Unit(spec.port))
        };
        let caption = if matches!(spec.kind, Kind::Tcp | Kind::Udp) {
            Caption::Forward {
                udp: spec.kind == Kind::Udp,
                host: spec.listen,
                target: spec.port,
                public: true,
            }
        } else {
            caption
        };
        // The same Xray client port can have different websites per SNI.
        // Route-specific vertices prevent one website affecting every name.
        let port = g.binding_for(
            owner,
            caption,
            &service,
            &format!("{}/{service}", r.instance),
        );
        g.route(owner, r, "traefik", &port);
        if spec.kind == Kind::Reality {
            let (Some(origin), Some(landing)) = (&rule.origin, apps.get(&spec.landing)) else {
                g.partial = true;
                continue;
            };
            let website = g.binding_for(
                &spec.landing,
                Caption::Path {
                    port: origin.address.port(),
                    prefix: "HTTPS".into(),
                },
                &landing.primary,
                &format!("{}/{}", r.instance, landing.primary),
            );
            g.connect(&port, &website, "confirmed", Msg("server.map.reality"));
            // The private HTTPS router also forwards the landing's Compose paths.
            for prefix in origin.paths.keys() {
                let Some((port, service)) = landing.paths.get(prefix) else {
                    g.partial = true;
                    continue;
                };
                let path = g.binding_for(
                    &spec.landing,
                    Caption::Path {
                        port: *port,
                        prefix: prefix.clone(),
                    },
                    service,
                    &format!("{}/{service}", r.instance),
                );
                g.connect(&website, &path, "confirmed", Msg("server.map.http"));
            }
        }
    }
    g.route_objects = g
        .objects
        .extract_if(.., |id, _| !base.contains(id))
        .collect();
}

pub(crate) fn executor(root: &Path, docker: &Value) -> Result<Value> {
    let mut g = Map {
        partial: docker.is_null() || docker["partial"] == true,
        ..Default::default()
    };
    let docker = docker.get("items").unwrap_or(docker);
    let table = crate::routes::list(root)?;
    let hidden = crate::node_routes::shadows(&table);
    let paths = table
        .iter()
        .filter(|(key, r)| r.editor.is_none() && !hidden.contains(key.as_str()))
        .map(|(_, r)| r)
        .collect::<Vec<_>>();
    let engine = crate::gateway::engine(root)?.as_str();
    let active = runtime::deployment_index(root)?;
    let mut apps = BTreeMap::new();
    for (id, fingerprint) in active {
        let Some(expected) = fingerprint else {
            continue;
        };
        if g.objects.len() >= MAX_LOCAL {
            g.partial = true;
            break;
        }
        let app = runtime::active(root, &id)?;
        ensure!(
            app.fingerprint()? == expected,
            crate::language::Msg("server.ops.refresh_map")
        );
        let stack = (app.config.method == Method::Compose)
            .then(|| frozen(root, &app).ok())
            .flatten();
        apps.insert(id, add_app(&mut g, &app, stack, docker, &paths, engine));
    }
    for r in &paths {
        if !crate::bindings::custom(r) {
            continue;
        }
        let Some((_, external)) = r.instance.split_once(':') else {
            continue;
        };
        if let Ok((_, name)) = crate::broker::unit(external)
            && let Some(port) = r.binding_port
        {
            let service = g.object("service", "", external, name, external);
            let id = g.binding("", Caption::Unit(port), &service);
            g.route("", r, engine, &id);
        }
    }
    if engine == "traefik" {
        editor_routes(&mut g, root, &table, &apps);
    }
    Ok(json!(g))
}

pub(crate) async fn local(node: &Node) -> Result<Value> {
    let mut g = if node.broker.enabled() {
        serde_json::from_value::<Map>(node.broker.run(Task::Infrastructure).await?)?
    } else {
        let mut map = Map::default();
        for app in node.deployments().await? {
            add_app(&mut map, &app, None, &Value::Null, &[], "none");
        }
        map
    };
    let services = node.services.all.read().await;
    for s in services
        .iter()
        .filter(|s| s.managed_by.is_none() && (s.running || s.policy.monitor || s.policy.manage))
    {
        let id = g.object("service", "", &s.id, &s.name, &s.id);
        if s.kind == "docker"
            && database(&s.description)
            && let Some(row) = g.objects.get_mut(&id)
        {
            row.kind = "database".into();
        }
    }
    drop(services);
    Ok(json!(g))
}

fn allowed(policy: Option<&Policy>, node: &str, object: &Object, editor: bool) -> bool {
    let Some(p) = policy else { return true };
    if !p.permits(node, &object.owner) {
        return false;
    }
    let Some(read) = permission::lookup("panel", "infrastructure") else {
        return false;
    };
    if p.mode_for(read, node, &object.owner) != Mode::Allow {
        return false;
    }
    if editor {
        let Some(proxy) = permission::lookup("node", "proxy") else {
            return false;
        };
        if !p.permits(node, "")
            || p.mode_for(read, node, "") != Mode::Allow
            || p.mode_for(proxy, node, "") != Mode::Allow
            || p.mode_for(proxy, node, &object.owner) != Mode::Allow
        {
            return false;
        }
    }
    // An explicit exception (including a per-project one) must not be
    // circumvented by reading the same object on a different screen.
    let area = match object.kind.as_str() {
        "domain" => "domains",
        "proxy" => "proxy",
        "port" => "ports",
        "volume" => "disk-overview",
        "service" | "database" => "services",
        _ => "projects",
    };
    p.rules.iter().all(|rule| {
        rule.node != node
            || rule.mode == Mode::Allow
            || (!rule.resource.is_empty()
                && rule.resource != object.owner
                && !(area == "services" && rule.resource == object.reference))
            || (rule.operation != format!("node.{area}")
                && (object.kind != "proxy" || rule.operation != "node.domains")
                && (object.owner.is_empty() || rule.operation != "node.projects"))
    })
}
impl Map {
    fn merge(&mut self, node: &str, local: Map, policy: Option<&Policy>, groups: &[&Policy]) {
        let unrestricted = policy.is_none_or(|p| p.permits(node, ""))
            || groups.iter().any(|p| p.permits(node, ""));
        self.partial |= local.partial && unrestricted;
        let mut local_ids = BTreeMap::new();
        for ((key, mut item), editor) in local
            .objects
            .into_iter()
            .map(|row| (row, false))
            .chain(local.route_objects.into_iter().map(|row| (row, true)))
        {
            if local_ids.contains_key(&key)
                || (!allowed(policy, node, &item, editor)
                    && !groups.iter().any(|p| allowed(Some(p), node, &item, editor)))
            {
                continue;
            }
            if self.objects.len() >= MAX_ALL {
                self.partial = true;
                break;
            }
            if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            item.node = node.into();
            let id = format!("{node}/{key}");
            local_ids.insert(key, id.clone());
            self.objects.insert(id, item);
        }
        for link in local.links {
            if let (Some(a), Some(b)) = (local_ids.get(&link.from), local_ids.get(&link.to)) {
                self.links.insert(Link {
                    from: a.clone(),
                    to: b.clone(),
                    evidence: link.evidence,
                    reason: link.reason,
                    reason_key: link.reason_key,
                });
            }
        }
    }
    fn select(&self, node: &str, target: &str, kind: &str) -> Option<&str> {
        self.objects
            .iter()
            .find(|(id, v)| match kind {
                "instance" => v.node == node && v.kind == "instance" && v.reference == target,
                "service" => {
                    v.node == node
                        && matches!(v.kind.as_str(), "service" | "database")
                        && v.reference == target
                }
                _ => id.as_str() == target,
            })
            .map(|(k, _)| k.as_str())
    }
    fn impact(&self, id: &str) -> Result<Value> {
        let selected = self
            .objects
            .get(id)
            .ok_or(crate::language::Msg("server.ops.gone"))?;
        let mut reverse: BTreeMap<&str, Vec<(&str, u8)>> = BTreeMap::new();
        for e in &self.links {
            let trust = match e.evidence.as_str() {
                "confirmed" => 0,
                "manual" => 1,
                _ => 2,
            };
            reverse.entry(&e.to).or_default().push((&e.from, trust));
        }
        // Activate an entire instance's service set for a group stop.
        // Never propagate through an unrelated listener of the same proxy.
        let mut levels = BTreeMap::from([(id, 0u8)]);
        let mut queue = VecDeque::from([id]);
        let mut included = vec![];
        if selected.kind == "instance" {
            for (key, item) in &self.objects {
                if item.node == selected.node
                    && item.owner == selected.owner
                    && matches!(item.kind.as_str(), "service" | "database")
                {
                    levels.insert(key.as_str(), 0);
                    queue.push_back(key);
                    included.push(json!({"label":item.label,"kind":item.kind}));
                }
            }
        }
        while let Some(dst) = queue.pop_front() {
            for &(src, weight) in reverse.get(dst).into_iter().flatten() {
                let next = levels[dst].max(weight);
                if levels.get(src).is_none_or(|&before| next < before) {
                    levels.insert(src, next);
                    queue.push_back(src);
                }
            }
        }
        let mut affected = Vec::new();
        for (key, weight) in levels {
            let Some(v) = self.objects.get(key) else {
                continue;
            };
            if id == key || matches!(v.kind.as_str(), "proxy" | "port" | "volume") {
                continue;
            }
            let same =
                v.node == selected.node && !selected.owner.is_empty() && v.owner == selected.owner;
            if same && (v.kind == "instance" || (selected.kind == "instance" && v.kind != "domain"))
            {
                continue;
            }
            affected.push(
                json!({"key":key,"node":v.node,"owner":v.owner,"kind":v.kind,"label":v.label,
                "evidence":match weight{0=>"confirmed",1=>"manual",_=>"inferred"}}),
            );
        }
        Ok(json!({"affected":affected,"included":included,"partial":self.partial}))
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Manual {
    from: String,
    to: String,
}
impl Manual {
    fn link(&self) -> Link {
        Link {
            from: self.from.clone(),
            to: self.to.clone(),
            evidence: "manual".into(),
            reason: Msg("server.map.manual").english(),
            reason_key: "server.map.manual".into(),
        }
    }
}
async fn edit(node: &Node, map: &Map, data: &Value, preview: bool) -> Result<Value> {
    let entry = Manual {
        from: text(data, "from")?.into(),
        to: text(data, "to")?.into(),
    };
    let a = map
        .objects
        .get(&entry.from)
        .ok_or(crate::language::Msg("server.ops.consumer"))?;
    let b = map
        .objects
        .get(&entry.to)
        .ok_or(crate::language::Msg("server.ops.dependency"))?;
    ensure!(
        a.node == text(data, "node")? && b.node == text(data, "other_node")?,
        crate::language::Msg("server.ops.server_changed")
    );
    ensure!(
        entry.from != entry.to,
        crate::language::Msg("server.ops.self_link")
    );
    let remove = match field(data, "action") {
        "add" => false,
        "remove" => true,
        _ => bail!(crate::language::Msg("server.ops.link_action")),
    };
    ensure!(
        remove
            || !map
                .links
                .iter()
                .any(|e| e.from == entry.from && e.to == entry.to && e.evidence == "confirmed"),
        crate::language::Msg("server.ops.link_verified")
    );
    if preview {
        let label = |row: &Object| format!("{} · {} · {}", row.node, row.owner, row.label);
        return Ok(
            json!({"from":label(a),"to":label(b),"labels":{"from":a.preview(),"to":b.preview()}}),
        );
    }
    let added = entry.clone();
    node.db
        .run(move |c| {
            let tx = c.transaction()?;
            let mut links: Vec<Manual> = crate::store::get(&tx, MANUAL)?.unwrap_or_default();
            if remove {
                ensure!(
                    links.contains(&added),
                    crate::language::Msg("server.ops.link_removed")
                );
                links.retain(|v| v != &added);
            } else {
                ensure!(
                    !links.contains(&added),
                    crate::language::Msg("server.ops.link_exists")
                );
                ensure!(
                    links.len() < 512,
                    crate::language::Msg("server.ops.link_limit")
                );
                links.push(added)
            }
            crate::store::put(&tx, MANUAL, &links)?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    let message = Text {
        key: if remove {
            "server.map.removed"
        } else {
            "server.map.added"
        },
        args: json!({"from":a.title(),"to":b.title()}),
    };
    node.db.record_text("infrastructure", None, message).await?;
    Ok(json!({"removed":remove,"link":entry.link().display()}))
}

pub async fn call(
    hub: &Node,
    fleet: &Fleet,
    action: &str,
    data: &Value,
    policy: Option<&Policy>,
) -> Result<Value> {
    call_with_groups(hub, fleet, action, data, policy, &[]).await
}

pub async fn call_with_groups(
    hub: &Node,
    fleet: &Fleet,
    action: &str,
    data: &Value,
    policy: Option<&Policy>,
    groups: &[&Policy],
) -> Result<Value> {
    let node = text(data, "node")?;
    let mut map = Map::default();
    let available = fleet.nodes(hub).await?;
    let read = permission::lookup("panel", "infrastructure")
        .ok_or(crate::language::Msg("server.grant.map"))?;
    let mut nodes = Vec::new();
    let mut labels = BTreeMap::new();
    let edit_link = matches!(action, "infrastructure-link" | "link-preview");
    ensure!(
        !edit_link || groups.is_empty(),
        crate::language::Msg("server.ops.link_grant")
    );
    let all = data["all"] == true;
    for row in available
        .as_array()
        .ok_or(crate::language::Msg("server.ops.server_list"))?
    {
        let id = field(row, "id");
        if id != node && !all && (!edit_link || field(data, "other_node") != id) {
            continue;
        }
        if policy.is_some_and(|p| p.mode_for(read, id, "") != Mode::Allow)
            && !groups
                .iter()
                .any(|p| p.mode_for(read, id, "") == Mode::Allow)
        {
            continue;
        }
        nodes.push((id.to_owned(), row["online"] == true));
        labels.insert(id.to_owned(), field(row, "name").to_owned());
    }
    ensure!(
        labels.contains_key(node),
        crate::language::Msg("server.key.unavailable")
    );
    let mut unavailable = vec![];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut work = stream::iter(nodes)
        .map(|(id, online)| async move {
            let result = async {
                ensure!(
                    online && tokio::time::Instant::now() < deadline,
                    crate::language::Msg("server.ops.link_missing")
                );
                let reply = if id == "local" {
                    local(hub).await?
                } else {
                    fleet
                        .call(&id, "monitor-infrastructure", &json!({}))
                        .await?
                };
                Ok::<_, anyhow::Error>(serde_json::from_value::<Map>(reply)?)
            };
            let result = tokio::time::timeout_at(deadline, result).await;
            (id, result)
        })
        .buffer_unordered(6);
    while let Some((id, result)) = work.next().await {
        if let Ok(Ok(graph)) = result {
            map.merge(&id, graph, policy, groups);
        } else {
            map.partial = true;
            unavailable.push(id)
        }
    }
    if edit_link {
        if let Some(policy) = policy {
            let op = permission::lookup("panel", "infrastructure-link")
                .ok_or(crate::language::Msg("server.grant.map"))?;
            for key in ["from", "to"] {
                let item = map
                    .objects
                    .get(text(data, key)?)
                    .ok_or(crate::language::Msg("server.ops.linked"))?;
                ensure!(
                    policy.permits(&item.node, "")
                        && policy.mode_for(op, &item.node, &item.owner) != Mode::Deny,
                    crate::language::Msg("server.ops.link_access")
                );
            }
        }
        return edit(hub, &map, data, action == "link-preview").await;
    }
    for entry in hub
        .db
        .load::<Vec<Manual>>(MANUAL)
        .await?
        .unwrap_or_default()
    {
        if map.objects.contains_key(&entry.from) && map.objects.contains_key(&entry.to) {
            map.links.insert(entry.link());
        }
    }
    let focus = field(data, "target");
    let selected = map.select(node, focus, field(data, "target_type"));
    if data["impact"] == true {
        let selected = selected.ok_or(crate::language::Msg("server.ops.map_object"))?;
        let mut result = map.impact(selected)?;
        result["nodes"] = json!(labels);
        return Ok(result);
    }
    let objects = map
        .objects
        .iter()
        .map(|(key, item)| (key, item.display()))
        .collect::<BTreeMap<_, _>>();
    let links = map.links.iter().map(Link::display).collect::<Vec<_>>();
    Ok(
        json!({"objects":objects,"links":links,"selected":selected,"partial":map.partial,"unavailable":unavailable,"nodes":labels}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::Runtime;
    use std::fs;

    fn shop() -> Result<Deployment> {
        Ok(Deployment {
            config: serde_json::from_value(
                json!({"project":"shop","instance":"prod","service":"web","method":"compose","source":"app.yaml",
                "port":8080,"domains":["shop.test"],"paths":[{"prefix":"/api","service":"worker","port":8001}],
                "ports":[{"protocol":"udp","host":18082,"target":18081}]}),
            )?,
            runtime: Runtime {
                release: uuid::Uuid::new_v4().simple().to_string(),
                running: true,
                targets: vec![
                    "docker:web-1".into(),
                    "docker:pg-1".into(),
                    "docker:job-1".into(),
                ],
                primary: Some("docker:web-1".into()),
                ..Default::default()
            },
        })
    }

    #[test]
    fn editor_graph_tracks_the_client_port_and_separate_website_with_node_access() -> Result<()> {
        use crate::node_routes::tests::example;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(root.join("gateway"), "traefik")?;
        let mut docker = Vec::new();
        for (project, port) in [("vpn", 2053), ("shop", 8080), ("second", 8081)] {
            let mut app = shop()?;
            app.config.project = project.into();
            app.config.port = port;
            app.config.ports.clear();
            app.runtime.primary = Some(format!("docker:{project}"));
            app.runtime.targets = vec![format!("docker:{project}")];
            let mut model = json!({"services":{"web":{}}});
            if project == "shop" {
                app.runtime.targets.push("docker:job-1".into());
                model["services"]["worker"] = json!({});
                docker
                    .push(json!({"stack":app.config.runtime(),"service":"worker","name":"job-1"}));
            } else {
                app.config.domains.clear();
                app.config.paths.clear();
            }
            let base = runtime::control_dir(root, &app);
            fs::create_dir_all(&base)?;
            fs::write(
                base.parent().unwrap().join("active.json"),
                serde_json::to_vec(&app)?,
            )?;
            fs::write(base.join("compose.json"), serde_json::to_vec(&model)?)?;
        }
        let mut site = example(Kind::Http, "shop.test", "/", 8080, 0);
        site.editor = None;
        site.instance = "shop:prod".into();
        site.paths.insert("/api".into(), "172.20.0.5:8001".into());
        let mut managed = example(Kind::Reality, "shop.test", "", 9443, 0);
        let editor = managed.editor.as_mut().unwrap();
        editor.shadow = site.instance.clone();
        editor.origin.as_mut().unwrap().paths = site.paths.clone();
        let mut other = example(Kind::Reality, "second.test", "", 9443, 0);
        let editor = other.editor.as_mut().unwrap();
        editor.spec.landing = "second:prod".into();
        editor.origin.as_mut().unwrap().address.set_port(31002);
        let mut disabled = example(Kind::Sni, "off.test", "", 8080, 0);
        disabled.editor.as_mut().unwrap().spec.enabled = false;
        disabled.enabled = false;
        let mut table = BTreeMap::from([(site.host.clone(), site)]);
        for route in [
            managed,
            other,
            disabled,
            example(Kind::Udp, "", "", 8888, 8443),
        ] {
            table.insert(route.instance.clone(), route);
        }
        fs::write(root.join("routes.json"), serde_json::to_vec(&table)?)?;
        let raw = executor(root, &Value::Array(docker))?;
        assert_eq!(raw["partial"], false);
        assert!(!raw.to_string().contains("172.20.0.5"));
        let policy_for = |zones: Value, target: Value| -> Result<Policy> {
            let mut policy: Policy = serde_json::from_value(
                json!({"targets":[target],"zones":zones,"rights":["read"]}),
            )?;
            policy.prepare(&json!([{"id":"local"}]))?;
            Ok(policy)
        };
        let whole = json!({"node":"local"});
        let areas = json!(["infrastructure", "network"]);
        let grant = policy_for(areas.clone(), whole.clone())?;
        let limited = policy_for(json!(["infrastructure"]), whole)?;
        let project = policy_for(areas, json!({"node":"local","project":"vpn"}))?;
        let mut hidden = Map::default();
        hidden.merge(
            "local",
            serde_json::from_value(raw.clone())?,
            Some(&limited),
            &[&project],
        );
        assert!(
            hidden
                .objects
                .values()
                .all(|v| !matches!(v.kind.as_str(), "port" | "domain" | "proxy"))
        );
        let mut map = Map::default();
        map.merge("local", serde_json::from_value(raw)?, Some(&grant), &[]);
        let domains = |service: &str| -> Result<BTreeSet<String>> {
            let id = map.select("local", service, "service").unwrap();
            let impact = map.impact(id)?;
            Ok(impact["affected"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["kind"] == "domain")
                .map(|v| field(v, "label").to_owned())
                .collect())
        };
        assert_eq!(
            domains("docker:vpn")?,
            BTreeSet::from(["shop.test".into(), "second.test".into()])
        );
        assert_eq!(
            domains("docker:shop")?,
            BTreeSet::from(["shop.test".into()])
        );
        assert_eq!(
            domains("docker:job-1")?,
            BTreeSet::from(["shop.test".into()])
        );
        assert!(map.links.iter().any(|link| {
            link.reason_key == "server.map.http"
                && map.objects[&link.from].label == "TCP 31001 · HTTPS"
                && map.objects[&link.to].label == "TCP 8001 · /api"
        }));
        assert_eq!(
            domains("docker:second")?,
            BTreeSet::from(["second.test".into()])
        );
        assert_eq!(
            map.links
                .iter()
                .filter(|l| l.reason_key == "server.map.sni")
                .count(),
            2
        );
        for link in &map.links {
            let (a, b) = (&map.objects[&link.from], &map.objects[&link.to]);
            if a.kind == "proxy" {
                assert_eq!(link.reason_key, "server.map.sni");
                assert!(b.label.starts_with("TCP 9443 ") && b.owner == "vpn:prod");
            }
            if link.reason_key == "server.map.reality" {
                assert!(a.label.starts_with("TCP 9443 ") && b.label.ends_with("HTTPS"));
            }
        }
        assert!(
            map.objects
                .values()
                .any(|v| v.label.starts_with("UDP 8443 → 8888"))
        );
        assert!(
            !map.objects
                .values()
                .any(|v| v.label.contains("2053") || v.label.contains("off.test"))
        );
        Ok(())
    }

    #[test]
    fn external_graph_uses_the_granted_destination_without_exporting_private_addresses()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let id = uuid::Uuid::new_v4().to_string();
        fs::write(root.join("gateway"), "traefik")?;
        let mut route = crate::node_routes::tests::example(Kind::Sni, "vpn.test", "", 9443, 0);
        route.editor.as_mut().unwrap().spec.target = format!("grant:{id}");
        route.target = "127.0.0.1:29123".into();
        fs::write(
            root.join("routes.json"),
            serde_json::to_vec(&BTreeMap::from([(route.instance.clone(), route)]))?,
        )?;
        let missing = executor(root, &json!([]))?;
        assert_eq!(missing["partial"], true);
        assert!(!missing.to_string().contains("vpn.test"));
        let grants = json!({ (id.clone()): {
            "id":id,"target":"systemd:example.service","protocol":"tcp","port":9443,"listen":29123,
            "group":"/system.slice/example.service","container":null,"executable":digest("example"),"xray":false
        }});
        crate::util::write_atomic(
            &root.join("route-grants.json"),
            serde_json::to_vec(&grants)?,
            0o600,
        )?;
        let raw = executor(root, &json!([]))?;
        for secret in ["127.0.0.1", "TCP 29123", "/system.slice", &id] {
            assert!(!raw.to_string().contains(secret));
        }
        let mut map = Map::default();
        map.merge("local", serde_json::from_value(raw)?, None, &[]);
        let service = map
            .select("local", "systemd:example.service", "service")
            .unwrap();
        assert!(
            map.links
                .iter()
                .any(|l| l.to == service && map.objects[&l.from].label.starts_with("TCP 9443 "))
        );
        assert!(
            map.impact(service)?["affected"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["label"] == "vpn.test")
        );
        Ok(())
    }

    #[test]
    fn deployed_stack_consumers_come_from_receipts_and_explicit_references() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let app = shop()?;
        let base = runtime::control_dir(root, &app);
        fs::create_dir_all(&base)?;
        fs::write(
            base.parent().unwrap().join("active.json"),
            serde_json::to_vec(&app)?,
        )?;
        let model = json!({"services":{
            "web":{"depends_on":{"db":{"condition":"service_healthy"}},"environment":{"DATABASE_URL":"postgres://name:sensitive-value@db/site"}},
            "worker":{"environment":["DB_HOST=db","SECRET=do-not-export"]},
            "different":{"networks":["other"],"environment":{"DB_HOST":"db"}},
            "search":{"image":"my-org/postgres:fake","environment":{"MESSAGE":"db"}},
            "db-copy":{"image":"busybox"},
            "db":{"image":"local-archive","volumes":["store:/var/lib/postgresql/data"]}},
            "volumes":{"store":{}}});
        fs::write(base.join("compose.json"), serde_json::to_vec(&model)?)?;
        fs::write(
            base.join("compose-source.yaml"),
            "services:\n  db:\n    image: postgres:17-alpine\n",
        )?;
        fs::write(root.join("gateway"), "traefik")?;
        fs::write(
            root.join("routes.json"),
            serde_json::to_vec(&json!({"shop.test":{
                "host":"shop.test","instance":"shop:prod","target":"10.0.0.2:8080","enabled":true,"external":false,"paths":{"/api":"10.0.0.4:8001"}
            }}))?,
        )?;
        let registry = json!([{"stack":app.config.runtime(),"service":"db","name":"pg-1"}]);
        let raw = executor(root, &registry)?;
        let exported = raw.to_string();
        for secret in [
            "sensitive-value",
            "do-not-export",
            "postgres://",
            "10.0.0.2",
            "DB_HOST",
            "SECRET",
            "DATABASE_URL",
        ] {
            assert!(!exported.contains(secret));
        }
        let mut map = Map::default();
        map.merge("local", serde_json::from_value(raw)?, None, &[]);
        let id = map.select("local", "docker:pg-1", "service").unwrap();
        assert_eq!(map.objects[id].kind, "database");
        assert_eq!(
            map.objects
                .values()
                .filter(|v| v.kind == "database")
                .count(),
            1
        );
        assert!(
            map.objects
                .values()
                .any(|v| v.kind == "proxy" && v.label.contains("Traefik"))
        );
        assert!(
            map.objects
                .values()
                .any(|v| v.kind == "port" && v.label.contains("UDP 18082"))
        );
        assert!(
            map.links
                .iter()
                .any(|e| e.from == id && map.objects[&e.to].kind == "volume")
        );
        let impact = map.impact(id)?;
        let rows = impact["affected"].as_array().unwrap();
        assert!(
            rows.iter()
                .any(|v| v["label"] == "web" && v["evidence"] == "confirmed")
        );
        assert!(
            rows.iter()
                .any(|v| v["label"] == "worker" && v["evidence"] == "inferred")
        );
        assert!(rows.iter().any(|v| v["label"] == "shop.test"));
        assert!(
            !rows
                .iter()
                .any(|v| matches!(field(v, "label"), "search" | "different" | "db-copy"))
        );
        Ok(())
    }

    #[tokio::test]
    async fn graph_captions_keep_vertex_ids_and_reject_unrelated_metadata() -> Result<()> {
        let mut map = Map::default();
        let owner = "shop:prod";
        let service = map.object("service", owner, "app", "TCP 84 · приложение", "docker:app");
        let port = map.binding(owner, Caption::App(84), &service);
        let source = "TCP 84 · приложение";
        assert_eq!(
            port,
            digest(format!("port\n{owner}\n{service}/{source}"))[..32]
        );
        assert_eq!(map.objects[&port].label, source);
        let raw = json!(map);
        let link = map.links.first().unwrap();
        for (locale, name, reason) in [
            ("de", "TCP 84 · Anwendung", "Dienstport"),
            ("en", "TCP 84 · application", "Service port"),
            ("ru", source, "Порт сервиса"),
        ] {
            crate::language::resolve("panel", locale)
                .scope(async {
                    let shown = map.objects[&port].display();
                    assert_eq!(shown["label"], name);
                    assert!(shown.get("caption").is_none());
                    assert_eq!(map.objects[&service].display()["label"], source);
                    let row = link.display();
                    assert_eq!(row["reason"], reason);
                    assert_eq!(row["from"], port);
                    assert_eq!(row["to"], service);
                    assert_eq!(row["evidence"], "confirmed");
                    assert_eq!(json!(map), raw);
                })
                .await;
        }
        let mut untrusted = map.objects[&port].clone();
        for caption in [
            json!(Caption::Unit(84)),
            json!(Caption::App(85)),
            json!({"key":"server.ops.gone","args":{}}),
            Value::Null,
        ] {
            untrusted.caption = caption;
            let preview = untrusted.preview();
            assert_eq!(preview.args["label"]["key"], "server.detail.original");
            assert_eq!(preview.args["label"]["args"]["text"], source);
        }
        let mut old = json!(link);
        old.as_object_mut().unwrap().remove("reason_key");
        let old: Link = serde_json::from_value(old)?;
        assert_eq!(
            old.display()["labels"]["reason"]["args"]["text"],
            link.reason
        );
        Ok(())
    }

    #[test]
    fn hidden_domains_are_not_revealed_by_proxy_labels_or_incident_edges() -> Result<()> {
        let mut policy: Policy = serde_json::from_value(
            json!({"targets":[{"node":"local"}],"rights":["read"],"zones":["infrastructure","network"],
            "rules":[{"operation":"node.domains","node":"local","mode":"deny","resource":"shop:prod"}]}),
        )?;
        policy.prepare(&json!([{"id":"local"}]))?;
        let mut raw = Map::default();
        let hidden = raw.object("proxy", "shop:prod", "site", "Caddy · hidden.test", "");
        let url = raw.object("domain", "shop:prod", "site", "hidden.test", "hidden.test");
        let port = raw.object("port", "shop:prod", "tcp", "TCP 84", "");
        raw.connect(&url, &hidden, "confirmed", Msg("server.map.route"));
        raw.connect(&hidden, &port, "confirmed", Msg("server.map.route"));
        let mut visible = Map::default();
        visible.merge("local", raw, Some(&policy), &[]);
        assert_eq!(visible.objects.len(), 1);
        assert!(visible.links.is_empty());
        assert!(!serde_json::to_string(&visible)?.contains("hidden.test"));
        Ok(())
    }

    #[test]
    fn member_map_combines_visible_objects_without_combining_grants() -> Result<()> {
        let policy = |project: &str| -> Result<Policy> {
            let mut p: Policy =
                serde_json::from_value(json!({"targets":[{"node":"local","project":project}],
                "zones":["infrastructure"],"rights":["read"]}))?;
            p.prepare(&json!([{"id":"local"}]))?;
            Ok(p)
        };
        let mut raw = Map::default();
        for app in ["shop", "blog", "private"] {
            raw.object("instance", &format!("{app}:prod"), "site", app, app);
        }
        let mut visible = Map::default();
        visible.merge("local", raw, Some(&policy("shop")?), &[&policy("blog")?]);
        assert_eq!(visible.objects.len(), 2);
        assert!(visible.objects.values().all(|o| o.label != "private"));
        Ok(())
    }

    #[tokio::test]
    async fn manual_links_survive_restart_and_impact_handles_cycles() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = crate::store::Store::open(&tmp.path().join("db"))?;
        let node = Node::new(store.clone(), tmp.path().into(), None);
        let fleet = Fleet::new(store.clone());
        for project in ["shop", "payments"] {
            let mut item = shop()?;
            item.config.project = project.into();
            item.config.method = Method::Docker;
            item.config.service.clear();
            item.config.source = "postgres:17".into();
            item.runtime.targets = vec![format!("docker:{project}")];
            item.runtime.primary = item.runtime.targets.first().cloned();
            store
                .save(&format!("instance:{}", item.config.id()), &item)
                .await?;
        }
        let map = call(
            &node,
            &fleet,
            "infrastructure",
            &json!({"node":"local"}),
            None,
        )
        .await?;
        let item = |owner: &str| {
            map["objects"]
                .as_object()
                .unwrap()
                .iter()
                .find(|(_, v)| v["kind"] == "instance" && v["owner"] == owner)
                .unwrap()
                .0
                .clone()
        };
        let from = item("shop:prod");
        let to = item("payments:prod");
        let mut body =
            json!({"node":"local","other_node":"local","action":"add","from":from,"to":to});
        assert!(
            call(&node, &fleet, "link-preview", &body, None).await?["from"]
                .as_str()
                .unwrap()
                .contains("shop:prod")
        );
        call(&node, &fleet, "infrastructure-link", &body, None).await?;
        assert!(
            call(&node, &fleet, "infrastructure-link", &body, None)
                .await
                .is_err()
        );
        let reversed =
            json!({"node":"local","other_node":"local","action":"add","from":to,"to":from});
        call(&node, &fleet, "infrastructure-link", &reversed, None).await?;
        let restarted = Node::new(store, tmp.path().into(), None);
        let query =
            json!({"node":"local","target_type":"instance","target":"payments:prod","impact":true});
        let affect = call(&restarted, &fleet, "infrastructure", &query, None).await?;
        assert_eq!(affect["affected"].as_array().unwrap().len(), 1);
        assert_eq!(affect["affected"][0]["evidence"], "manual");
        assert_eq!(affect["affected"][0]["label"], "shop:prod");
        body["action"] = json!("remove");
        call(&restarted, &fleet, "infrastructure-link", &body, None).await?;
        assert!(
            call(&restarted, &fleet, "infrastructure", &query, None).await?["affected"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        Ok(())
    }
}
