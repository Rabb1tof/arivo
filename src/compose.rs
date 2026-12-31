//! Translate the supported, unprivileged subset into an isolated Compose model.
//! Compose is a privileged client. Never hand it arbitrary files straight from Git.
use crate::{
    deploy::{Config, ServicePath, image},
    language::{Msg, Text},
    util::{ident, safe_file},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub struct Plan {
    pub selected: String,
    pub missing: Vec<String>,
    pub model: Value,
    pub changes: Vec<Value>,
    pub builds: Vec<(String, String, String)>,
    pub pull: BTreeMap<String, Pull>,
    pub declared_logs: BTreeSet<String>,
}
fn named_volume(mount: &str) -> Result<&str> {
    let mut parts = mount.split(':');
    let name = parts.next().unwrap();
    let dest = parts
        .next()
        .ok_or(crate::language::Msg("server.deploy.volumes"))?;
    ensure!(
        dest.starts_with('/')
            && matches!(parts.next(), None | Some("ro" | "rw"))
            && parts.next().is_none(),
        crate::language::Msg("server.deploy.mount")
    );
    ident(name)
}
fn relative(s: &str) -> Result<String> {
    if s == "." {
        return Ok(s.into());
    }
    Ok(safe_file(s.trim_start_matches("./"))?.into())
}

/// Render only service names, internal TCP ports, variable names and route suggestions.
/// Never return interpolation messages, secrets or build commands.
#[derive(Default, serde::Serialize)]
pub struct Hints {
    services: BTreeMap<String, BTreeSet<u16>>,
    required: BTreeMap<String, bool>,
    inputs: BTreeSet<String>,
    #[serde(skip)]
    referenced: BTreeSet<String>,
    primary: Option<String>,
    paths: Vec<ServicePath>,
    issue: Option<Msg>,
    defaults: BTreeMap<String, String>,
}

fn target_port(value: &Value) -> Option<u16> {
    let n = match value {
        Value::Object(map) => {
            if map.get("protocol").is_some_and(|p| p != "tcp") {
                return None;
            }
            return match map.get("target")? {
                v @ (Value::Number(_) | Value::String(_)) => target_port(v),
                _ => None,
            };
        }
        Value::Number(v) => u16::try_from(v.as_u64()?).ok()?,
        Value::String(s) => {
            let s = s.strip_suffix("/tcp").unwrap_or(s);
            s.rsplit(':').next()?.parse().ok()?
        }
        _ => return None,
    };
    (n != 0).then_some(n)
}
fn variable_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn port_from_env(key: &str, value: &str) -> Option<u16> {
    let port = match key {
        "ASPNETCORE_URLS" | "DOTNET_URLS" => value
            .strip_prefix("http://")?
            .split_once(':')?
            .1
            .parse()
            .ok()?,
        "PORT" | "ASPNETCORE_HTTP_PORTS" | "HTTP_PORT" => value.parse().ok()?,
        _ => return None,
    };
    (port > 0).then_some(port)
}
fn is_web(name: &str) -> bool {
    matches!(
        name,
        "frontend" | "web" | "ui" | "client" | "www" | "gateway" | "app"
    )
}

// A completed init container is not a long-running health target. Until
// releases can preserve migration outcomes independently, refuse these
// stacks before any build, shutdown or invocation of compose up.
pub(crate) fn check_dependencies(services: &serde_json::Map<String, Value>) -> Result<()> {
    for (name, service) in services {
        if let Some(dependencies) = service["depends_on"].as_object() {
            for dependency in dependencies.values() {
                if let Some(condition) = dependency.get("condition") {
                    ensure!(
                        matches!(
                            condition.as_str(),
                            Some("service_started" | "service_healthy")
                        ),
                        crate::language::Text {
                            key: "server.checks.depends",
                            args: serde_json::json!({"name": name.to_string()})
                        }
                    );
                }
            }
        }
    }
    Ok(())
}

impl Hints {
    pub(crate) fn view(&self) -> Value {
        let mut result = json!(self);
        if let Some(issue) = self.issue {
            result["issue"] = json!(issue.english());
            result["labels"]["issue"] = json!(issue.presentation());
        }
        result
    }

    fn record_requirements(&mut self, value: &str) -> Result<()> {
        let mut rest = value;
        while let Some((_, tail)) = rest.split_once('$') {
            if let Some(after) = tail.strip_prefix('$') {
                rest = after;
                continue;
            }
            rest = tail;
            let Some((expr, after)) = tail.strip_prefix('{').and_then(|v| v.split_once('}')) else {
                continue;
            };
            rest = after;
            let end = expr
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(expr.len());
            let (name, op) = expr.split_at(end);
            if !variable_name(name) {
                continue;
            }
            self.referenced.insert(name.to_owned());
            ensure!(
                self.referenced.len() <= 128,
                crate::language::Msg("server.deploy.variables")
            );
            if op.starts_with(":?") || op.starts_with('?') {
                *self.required.entry(name.to_string()).or_default() |= op.starts_with(":?");
            } else if op.is_empty() {
                self.inputs.insert(name.to_owned());
                // Configurations often use plain interpolation for essential
                // credentials. Do not start a DB or signer with empty secrets.
                if matches!(
                    name,
                    "POSTGRES_PASSWORD" | "MYSQL_ROOT_PASSWORD" | "JWT_SECRET"
                ) {
                    self.required.insert(name.to_owned(), true);
                }
            }
        }
        Ok(())
    }
    fn from_services(services: &serde_json::Map<String, Value>) -> Result<Self> {
        ensure!(
            !services.is_empty() && services.len() <= 32,
            crate::language::Msg("server.deploy.service_count")
        );
        check_dependencies(services)?;
        let mut hints = Self::default();
        let mut tags = BTreeMap::new();
        for (name, service) in services {
            ident(name)?;
            // Docker repository names are lower case, unlike Compose service names.
            if let Some(other) = tags.insert(name.to_ascii_lowercase(), name) {
                bail!(crate::language::Text {
                    key: "server.checks.service_tag",
                    args: serde_json::json!({"other": other.to_string(),"name": name.to_string()})
                });
            }
            if service.get("image").is_none() && service.get("build").is_none() {
                hints.issue = Some(Msg("server.compose.override"));
            } else if service.get("env_file").is_some() {
                hints.issue = Some(Msg("server.compose.env_file"));
            }
            let mut ports: BTreeSet<u16> = ["expose", "ports"]
                .into_iter()
                .filter_map(|k| service[k].as_array())
                .flatten()
                .filter_map(target_port)
                .take(32)
                .collect();
            if let Some(img) = service["image"].as_str() {
                hints.record_requirements(img)?;
            }
            let mut inferred = BTreeSet::new();
            let mut record = |k: &str, v: &str| -> Result<()> {
                if let Some(port) = port_from_env(k, v) {
                    inferred.insert(port);
                }
                hints.record_requirements(v)
            };
            match &service["environment"] {
                Value::Object(vars) => {
                    for (k, v) in vars {
                        if let Some(value) = v.as_str() {
                            record(k, value)?
                        } else if v.is_number() {
                            record(k, &v.to_string())?
                        }
                    }
                }
                Value::Array(vars) => {
                    for value in vars.iter().filter_map(Value::as_str) {
                        if let Some((k, v)) = value.split_once('=') {
                            record(k, v)?;
                        }
                    }
                }
                _ => {}
            }
            if ports.is_empty() {
                ports = inferred;
            }
            hints.services.insert(name.clone(), ports);
        }
        let web = hints
            .services
            .keys()
            .filter(|name| is_web(name))
            .cloned()
            .collect::<Vec<_>>();
        hints.primary = if hints.services.len() == 1 {
            hints.services.keys().next().cloned()
        } else if web.len() == 1 && hints.services[&web[0]].len() == 1 {
            Some(web[0].clone())
        } else {
            None
        };
        if hints.primary.as_deref().is_some_and(is_web)
            && let Some(ports) = hints.services.get("api")
            && ports.len() == 1
        {
            hints.paths.push(ServicePath {
                prefix: "/api".into(),
                service: "api".into(),
                port: *ports.first().unwrap(),
            });
        }
        Ok(hints)
    }

    pub fn enrich(&mut self, dir: &std::path::Path) {
        use crate::runtime::{inside, read_limited};
        let read = |path: &str| {
            inside(dir, path)
                .and_then(|file| read_limited(&file, 64 * 1024))
                .ok()
                .and_then(|v| String::from_utf8(v).ok())
        };
        // Only non-secret, simple template identifiers are eligible for suggestions.
        // Never open the project's .env or expand variables on the host.
        if let Some(sample) = read(".env.example") {
            for line in sample.lines() {
                if let Some((key, value)) = line.trim().split_once('=')
                    && matches!(
                        key,
                        "POSTGRES_DB"
                            | "POSTGRES_USER"
                            | "MYSQL_DATABASE"
                            | "MYSQL_USER"
                            | "JWT_ISSUER"
                            | "JWT_AUDIENCE"
                    )
                    && self.inputs.contains(key)
                    && ident(value).is_ok()
                {
                    self.defaults.insert(key.to_owned(), value.to_owned());
                }
            }
        }
        // Only suggest a literal, prefix-preserving proxy to a declared service.
        // User confirmation is required before any domain is routed.
        if let Some(front) = self.primary.as_deref().filter(|s| is_web(s))
            && let Some(conf) = read(&format!("{front}/nginx.conf"))
        {
            let mut location = None;
            for line in conf.lines().map(str::trim) {
                if line.starts_with("location ") {
                    location = line.trim_end_matches('{').split_ascii_whitespace().last();
                } else if line.starts_with('}') {
                    location = None;
                } else if let Some(path) = location
                    && let Some(dest) = line.strip_prefix("proxy_pass http://")
                    && let Some((authority, suffix)) = dest.trim_end_matches(';').split_once('/')
                    && path.strip_prefix('/') == Some(suffix)
                    && let Some((service, port)) = authority.split_once(':')
                    && let Ok(port) = port.parse::<u16>()
                    && matches!(service, "api" | "backend" | "server")
                    && self
                        .services
                        .get(service)
                        .is_some_and(|p| p.contains(&port))
                    && let Some(prefix) = path.strip_suffix('/')
                    && crate::deploy::validate_prefix(prefix).is_ok()
                    && self.paths.len() < 16
                    && !self.paths.iter().any(|r| r.prefix == prefix)
                {
                    self.paths.push(ServicePath {
                        prefix: prefix.into(),
                        service: service.into(),
                        port,
                    });
                }
            }
        }
    }

    pub fn rank(&self) -> u8 {
        if self.issue.is_some() {
            return 0;
        }
        if !self.paths.is_empty() {
            return 4;
        }
        match self.primary.as_ref() {
            Some(name)
                if matches!(
                    name.as_str(),
                    "db" | "postgres" | "mysql" | "redis" | "mongo" | "database"
                ) =>
            {
                0
            }
            Some(name) if !self.services[name].is_empty() => 3,
            Some(_) => 2,
            None => 1,
        }
    }

    fn missing(&self, cfg: &Config) -> Vec<String> {
        let derived = if cfg.template.is_empty() {
            BTreeMap::new()
        } else {
            crate::templates::derived(cfg)
        };
        self.required
            .iter()
            .filter(
                |(k, nonempty)| match cfg.env.get(*k).or_else(|| derived.get(*k)) {
                    Some(v) => **nonempty && v.is_empty(),
                    None => !(k.as_str() == "PORT" && cfg.port != 0),
                },
            )
            .map(|(k, _)| k.clone())
            .collect()
    }
    fn selected(&self, service: &str) -> Result<String> {
        if self.services.contains_key(service) {
            return Ok(service.to_owned());
        }
        if service.is_empty()
            && let Some(primary) = &self.primary
        {
            return Ok(primary.clone());
        }
        let choices = self.services.keys().cloned().collect::<Vec<_>>().join(", ");
        if service.is_empty() {
            bail!(crate::language::Text {
                key: "server.checks.choose",
                args: serde_json::json!({"choices": choices.to_string()})
            })
        }
        bail!(crate::language::Text {
            key: "server.checks.missing",
            args: serde_json::json!({"service": service.to_string(),"choices": choices.to_string()})
        })
    }
}

fn parse(bytes: &[u8]) -> Result<Value> {
    ensure!(
        bytes.len() <= 256 * 1024,
        crate::language::Msg("server.deploy.compose_size")
    );
    serde_saphyr::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.deploy.compose_read")))
}

pub fn inspect(bytes: &[u8]) -> Result<Hints> {
    let raw = parse(bytes)?;
    Hints::from_services(
        raw["services"]
            .as_object()
            .ok_or(crate::language::Msg("server.deploy.compose_structure"))?,
    )
}

pub fn preview(bytes: &[u8], cfg: &Config) -> Result<Value> {
    let hints = inspect(bytes)?;
    let names = hints.services.keys().collect::<Vec<_>>();
    let Ok(selected) = hints.selected(&cfg.service) else {
        return Ok(json!({"compose":hints.view(),"services":names,"choose_service":true}));
    };
    let plan = plan(bytes, cfg, "preview")?;
    let mut images = std::collections::BTreeMap::new();
    if cfg.template.is_empty() {
        for (name, service) in plan.model["services"]
            .as_object()
            .ok_or(crate::language::Msg("server.ops.compose_services"))?
        {
            if let Some(image) = service["image"].as_str()
                && !plan.builds.iter().any(|(built, _, _)| built == image)
            {
                images.insert(name, image);
            }
        }
    }
    Ok(
        json!({"changes":plan.changes,"images":images,"bind":cfg.host_port(),"port":cfg.port,"service":selected,
        "services":names,"compose":hints.view(),"server_ip":crate::lan::server_address(),"missing":plan.missing,"hash":crate::util::digest(bytes)}),
    )
}

// Resolve only explicit, non-secret image selectors. Never pass a repository
// expression to a shell, or put credentials into a registry request.
fn resolve_image(value: &str, env: &BTreeMap<String, String>) -> Result<String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some((before, tail)) = rest.split_once('$') {
        out.push_str(before);
        let (expr, after) = tail
            .strip_prefix('{')
            .and_then(|s| s.split_once('}'))
            .context(Text {
                key: "server.compose.image_syntax",
                args: json!({"example":"${IMAGE_TAG:-latest}"}),
            })?;
        let (key, default) = expr.split_once(":-").unwrap_or((expr, ""));
        ensure!(
            matches!(
                key,
                "IMAGE"
                    | "IMAGE_OWNER"
                    | "IMAGE_NAME"
                    | "IMAGE_TAG"
                    | "IMAGE_VERSION"
                    | "IMAGE_REGISTRY"
                    | "REGISTRY"
                    | "REGISTRY_HOST"
                    | "NAMESPACE"
                    | "VERSION"
                    | "TAG"
            ),
            crate::language::Msg("server.deploy.image_vars")
        );
        let text = env
            .get(key)
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .unwrap_or(default);
        ensure!(
            !text.is_empty(),
            crate::language::Text {
                key: "server.checks.image_variable",
                args: serde_json::json!({"key": key.to_string()})
            }
        );
        out.push_str(text);
        ensure!(
            out.len() <= 240,
            crate::language::Msg("server.deploy.image_length")
        );
        rest = after;
    }
    out.push_str(rest);
    ensure!(image(&out), crate::language::Msg("server.deploy.image"));
    Ok(out)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Pull {
    Always,
    Never,
    #[default]
    Missing,
}

fn check_restrictions(obj: &serde_json::Map<String, Value>) -> Result<()> {
    if let Some(drop) = obj.get("cap_drop") {
        ensure!(
            drop.as_array().is_some_and(|items| !items.is_empty()
                && items
                    .iter()
                    .all(|v| v.as_str().is_some_and(|cap| !cap.is_empty()
                        && cap.len() <= 64
                        && cap
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b == b'_' || b.is_ascii_digit())))),
            crate::language::Msg("server.deploy.cap_drop")
        );
    }
    if let Some(options) = obj.get("security_opt") {
        ensure!(
            options.as_array().is_some_and(|items| !items.is_empty()
                && items.iter().all(|v| matches!(
                    v.as_str(),
                    Some("no-new-privileges" | "no-new-privileges:true" | "no-new-privileges=true")
                ))),
            crate::language::Msg("server.deploy.security_opt")
        );
    }
    Ok(())
}

pub fn plan(bytes: &[u8], cfg: &Config, tag: &str) -> Result<Plan> {
    if !cfg.template.is_empty() {
        crate::templates::check_inputs(cfg, bytes)?;
    }
    let raw = parse(bytes)?;
    let map = raw
        .as_object()
        .ok_or(crate::language::Msg("server.deploy.compose_object"))?;
    for k in map.keys() {
        ensure!(
            matches!(
                k.as_str(),
                "services" | "version" | "name" | "volumes" | "networks"
            ) || k.starts_with("x-"),
            crate::language::Text {
                key: "server.checks.section",
                args: serde_json::json!({"k": k.to_string()})
            }
        )
    }
    let mut services = raw["services"]
        .as_object()
        .ok_or(crate::language::Msg("server.deploy.compose_structure"))?
        .clone();
    let hints = Hints::from_services(&services)?;
    let selected = hints.selected(&cfg.service)?;
    let missing = hints.missing(cfg);
    for route in &cfg.paths {
        ensure!(
            services.contains_key(&route.service),
            crate::language::Text {
                key: "server.checks.path",
                args: serde_json::json!({"path": route.prefix.to_string(),"service": route.service.to_string()})
            }
        );
    }
    let mut pull = BTreeMap::new();
    let mut declared_logs = BTreeSet::new();
    let mut changes = vec![];
    let mut builds = vec![];
    let mut volumes = BTreeSet::new();
    if let Some(items) = raw["volumes"].as_object() {
        for (name, item) in items {
            ident(name)?;
            ensure!(
                item.is_null() || item.as_object().is_some_and(|o| o.is_empty()),
                crate::language::Msg("server.deploy.own_volumes")
            );
            volumes.insert(name.to_owned());
        }
    }
    let mut networks = BTreeSet::new();
    if let Some(items) = raw["networks"].as_object() {
        for (name, item) in items {
            ident(name)?;
            ensure!(
                item.is_null() || item.as_object().is_some_and(|o| o.is_empty()),
                crate::language::Msg("server.deploy.external_networks")
            );
            networks.insert(name.to_owned());
        }
    }
    for (name, item) in &mut services {
        ident(name)?;
        let obj = item
            .as_object_mut()
            .ok_or(crate::language::Msg("server.deploy.invalid_service"))?;
        for key in obj.keys() {
            ensure!(
                matches!(
                    key.as_str(),
                    "image"
                        | "pull_policy"
                        | "logging"
                        | "build"
                        | "container_name"
                        | "ports"
                        | "expose"
                        | "environment"
                        | "depends_on"
                        | "command"
                        | "entrypoint"
                        | "working_dir"
                        | "restart"
                        | "healthcheck"
                        | "init"
                        | "read_only"
                        | "cap_drop"
                        | "security_opt"
                        | "volumes"
                        | "networks"
                        | "stop_grace_period"
                        | "user"
                        | "mem_limit"
                        | "cpus"
                        | "hostname"
                        | "platform"
                        | "tty"
                        | "stdin_open"
                        | "shm_size"
                        | "tmpfs"
                ),
                crate::language::Text {
                    key: "server.checks.compose_setting",
                    args: serde_json::json!({"key": key.to_string()})
                }
            );
        }
        check_restrictions(obj)?;
        if let Some(v) = obj.get("volumes") {
            for item in v
                .as_array()
                .ok_or(crate::language::Msg("server.deploy.check_volumes"))?
            {
                let key = named_volume(
                    item.as_str()
                        .ok_or(crate::language::Msg("server.deploy.named_volume"))?,
                )?;
                ensure!(
                    volumes.contains(key),
                    crate::language::Text {
                        key: "server.checks.volume",
                        args: serde_json::json!({"key": key.to_string()})
                    }
                );
            }
        }
        if let Some(v) = obj.get("networks") {
            for item in v
                .as_array()
                .ok_or(crate::language::Msg("server.deploy.networks"))?
            {
                ensure!(
                    item.as_str().is_some_and(|v| networks.contains(v)),
                    crate::language::Msg("server.deploy.undeclared")
                );
            }
        }
        if let Some(v) = obj.remove("ports") {
            // The original YAML can include interpolation defaults, comments
            // in long-form fields, or other free text. Report only literal
            // ports and drop every unrelated property before leaving the node.
            let mut hidden = Vec::new();
            let removed: Vec<_> = v
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(index, value)| {
                    if let Some(raw) = value.as_str() {
                        let ports = raw
                            .strip_suffix("/udp")
                            .or_else(|| raw.strip_suffix("/tcp"))
                            .unwrap_or(raw);
                        let mut fields = ports.rsplitn(3, ':');
                        if fields.next().is_some_and(|p| p.parse::<u16>().is_ok())
                            && fields.next().is_none_or(|p| p.parse::<u16>().is_ok())
                            && fields.next().is_none_or(|p| {
                                p.trim_matches(['[', ']'])
                                    .parse::<std::net::IpAddr>()
                                    .is_ok()
                            })
                        {
                            return json!(raw);
                        }
                    }
                    target_port(value).map_or_else(
                        || {
                            hidden.push(index);
                            json!(
                                crate::runtime::deploy_review::labels::Line::from(Msg(
                                    "server.compose.hidden"
                                ))
                                .source
                            )
                        },
                        |n| json!(n),
                    )
                })
                .collect();
            let mut change = json!({"service":name,"removed_ports":removed});
            if !hidden.is_empty() {
                change["hidden_ports"] = json!(hidden);
            }
            changes.push(change)
        }
        if obj.remove("container_name").is_some() {
            changes.push(json!({"service":name,"isolated_name":true}))
        }
        if let Some(policy) = obj.remove("pull_policy") {
            let rule = match policy.as_str() {
                Some("always") => Pull::Always,
                Some("never") => Pull::Never,
                Some("missing" | "if_not_present") => Pull::Missing,
                _ => bail!(crate::language::Text {
                    key: "server.checks.pull_policy",
                    args: serde_json::json!({"name": name.to_string()})
                }),
            };
            ensure!(
                !obj.contains_key("build") || rule != Pull::Always,
                crate::language::Msg("server.deploy.build_policy")
            );
            pull.insert(name.clone(), rule);
        }
        if let Some(build) = obj.remove("build") {
            ensure!(
                cfg.compose_yaml.is_empty(),
                crate::language::Text {
                    key: "server.checks.build_folder",
                    args: serde_json::json!({"name": name.to_string()})
                }
            );
            let (context, file) = if let Some(s) = build.as_str() {
                (relative(s)?, "Dockerfile".into())
            } else if let Some(o) = build.as_object() {
                ensure!(
                    o.keys()
                        .all(|k| matches!(k.as_str(), "context" | "dockerfile")),
                    crate::language::Msg("server.deploy.compose_build")
                );
                (
                    relative(build["context"].as_str().unwrap_or("."))?,
                    safe_file(build["dockerfile"].as_str().unwrap_or("Dockerfile"))?.to_owned(),
                )
            } else {
                bail!(crate::language::Msg("server.deploy.build"))
            };
            let id = format!("{}-{}:{}", cfg.runtime(), name.to_lowercase(), tag);
            builds.push((id.clone(), context, file));
            obj.insert("image".into(), json!(id));
        } else {
            let raw = obj
                .get("image")
                .and_then(Value::as_str)
                .context(crate::language::Msg("server.deploy.image_required"))?;
            let actual = resolve_image(raw, &cfg.env)?;
            obj.insert("image".into(), json!(actual));
        }
        obj.insert("security_opt".into(), json!(["no-new-privileges:true"]));
        let explicit = obj.get("logging");
        if explicit.is_some() {
            declared_logs.insert(name.clone());
        }
        let logging =
            crate::containers::logs::compose(explicit, cfg.log_rotation.unwrap_or_default())
                .map_err(|error| {
                    Text {
                        key: "server.compose.logging",
                        args: json!({"name":name}),
                    }
                    .because(error)
                })?;
        obj.insert("logging".into(), logging);
        if cfg.memory > 0 {
            obj.insert("mem_limit".into(), json!(format!("{}m", cfg.memory)));
        }
        if cfg.cpu > 0. {
            obj.insert("cpus".into(), json!(cfg.cpu));
        }
        if name == &selected {
            if !cfg.restart.is_empty() {
                obj.insert("restart".into(), json!(cfg.restart));
            }
            let ports = cfg.mappings();
            if !ports.is_empty() {
                obj.insert("ports".into(), json!(ports));
            }
            if !cfg.env.is_empty() && cfg.template.is_empty() {
                let mut env = serde_json::Map::new();
                match obj.remove("environment") {
                    Some(Value::Object(o)) => env = o,
                    Some(Value::Array(rows)) => {
                        for row in rows {
                            let line = row
                                .as_str()
                                .ok_or(crate::language::Msg("server.deploy.variable"))?;
                            let (key, value) = line.split_once('=').unwrap_or((line, ""));
                            env.insert(key.into(), json!(value));
                        }
                    }
                    None => (),
                    _ => bail!(crate::language::Msg("server.deploy.environment")),
                }
                for (key, value) in &cfg.env {
                    // Variables used for interpolation belong only to services
                    // that request them. Do not copy DB/JWT secrets to the frontend.
                    if !hints.referenced.contains(key) || env.contains_key(key) {
                        env.insert(key.into(), json!(value.replace('$', "$$")));
                    }
                }
                obj.insert("environment".into(), Value::Object(env));
            }
        }
    }
    let mut model = json!({"services":services});
    for name in volumes {
        model["volumes"][&name] = json!({})
    }
    for name in networks {
        model["networks"][&name] = json!({})
    }
    if !cfg.template.is_empty() {
        crate::templates::configure(&mut model, cfg)?;
    }
    Ok(Plan {
        selected,
        pull,
        declared_logs,
        missing,
        model,
        changes,
        builds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Config {
        serde_json::from_value(json!({"project":"api","instance":"prod","method":"compose","service":"web","source":"compose.yaml","port":8080})).unwrap()
    }
    #[test]
    fn yaml_parser_preserves_compose_scalars_and_rejects_ambiguous_documents() -> Result<()> {
        let src = br#"services:
  web:
    image: nginx:alpine
    environment:
      ENABLED: "false"
      ID: '0012'
      TEXT: |-
        line 1
        line 2
    ports: ['9000:80']
"#;
        let plan = plan(src, &config(), "release")?;
        assert_eq!(
            plan.model["services"]["web"]["environment"],
            json!({"ENABLED":"false","ID":"0012","TEXT":"line 1\nline 2"})
        );
        assert!(parse(b"services: {}\n---\nservices: {}").is_err());
        assert!(parse(b"services: {web: {image: a, image: b}}").is_err());
        Ok(())
    }

    #[test]
    fn compose_does_not_publish_local_ports_or_copy_host_mounts() {
        let src=b"services:\n  web:\n    image: nginx:alpine\n    ports: ['9000:80']\n  db:\n    image: redis:alpine\n    ports: ['6379:6379']\n    volumes: ['store:/data']\nvolumes:\n  store: {}";
        let cfg = config();
        let p = plan(src, &cfg, "new").unwrap();
        assert_eq!(p.changes.len(), 2);
        for service in ["web", "db"] {
            assert!(p.model["services"][service].get("ports").is_none());
        }
        assert_eq!(p.model["services"]["db"]["volumes"][0], "store:/data");
        let p = plan(src, &Config { bind: 18880, ..cfg }, "new").unwrap();
        assert_eq!(
            p.model["services"]["web"]["ports"],
            json!(["127.0.0.1:18880:8080"])
        );
        assert!(p.model["services"]["db"].get("ports").is_none());
    }
    #[test]
    fn instance_restart_policy_is_applied_and_named_volumes_are_isolated() {
        let cfg = Config {
            restart: "on-failure".into(),
            memory: 96,
            cpu: 0.25,
            env: [("PRICE".into(), "x$HOME".into())].into(),
            ..config()
        };
        let src = b"services:\n  web:\n    build: {context: ./site, dockerfile: Dockerfile.app}\n    restart: always\n    environment: [LOG=on]\n    volumes: [store:/data]\n  db:\n    image: redis:alpine\nvolumes:\n  store: {}";
        let plan = plan(src, &cfg, "r1").unwrap();
        let web = &plan.model["services"]["web"];
        assert_eq!(plan.builds.len(), 1);
        assert_eq!(plan.builds[0].1, "site");
        assert_eq!(plan.builds[0].2, "Dockerfile.app");
        assert_eq!(web["restart"], "on-failure");
        assert_eq!(web["mem_limit"], "96m");
        assert_eq!(web["cpus"], 0.25);
        assert_eq!(web["environment"]["PRICE"], "x$$HOME");
        assert_eq!(web["environment"]["LOG"], "on");
        assert!(plan.model["services"]["db"].get("environment").is_none());
        assert_eq!(plan.model["volumes"]["store"], json!({}));
        assert_eq!(web["volumes"][0], "store:/data");
    }
    #[test]
    fn detect_internal_ports_requirements_and_ambiguous_services() -> Result<()> {
        let src = br#"services:
  red:
    image: test:latest
    ports: ['127.0.0.1:19000:7000', {target: 7001, published: 9100}, '8080/udp', '9000-9010']
    expose: [7000, "7002/tcp", 0, 90000]
    environment:
      DB: "${DB:?do not publish this message}"
      EXAMPLE: "${NOT_REQUIRED:-do-not-expose-this-value}"
      ESCAPED: "$${NOT_PARSED:?optional}"
  blue:
    image: test:latest
    environment: ["ASPNETCORE_URLS=http://+:5000","EXTRA=${FOO?required}"]
"#;
        let h = inspect(src)?;
        assert_eq!(h.services["red"], BTreeSet::from([7000, 7001, 7002]));
        assert_eq!(h.services["blue"], BTreeSet::from([5000]));
        assert_eq!(h.primary, None);
        assert!(h.selected("web").is_err());
        assert_eq!(h.selected("blue")?, "blue");
        let text = serde_json::to_string(&h)?;
        assert!(
            !text.contains("do-not-expose")
                && !text.contains("do not publish")
                && !text.contains("NOT_PARSED")
        );
        let mut cfg = config();
        cfg.service.clear();
        let choice = preview(src, &cfg)?;
        assert_eq!(choice["choose_service"], true);
        assert!(choice.get("hash").is_none());
        assert!(plan(src, &cfg, "new").is_err());
        cfg.service = "blue".into();
        assert_eq!(h.missing(&cfg), ["DB", "FOO"]);
        cfg.env.insert("FOO".into(), String::new());
        cfg.env.insert("DB".into(), String::new());
        assert_eq!(h.missing(&cfg), ["DB"]);
        cfg.env.insert("DB".into(), "hidden-fixture".into());
        assert!(h.missing(&cfg).is_empty());
        assert!(!preview(src, &cfg)?.to_string().contains("hidden-fixture"));
        Ok(())
    }

    #[test]
    fn registry_compose_routes_and_secret_scope() -> Result<()> {
        let src = br#"services:
  postgres:
    image: postgres:16-alpine
    environment:
      PASSWORD: ${POSTGRES_PASSWORD}
  api:
    image: ghcr.io/${IMAGE_OWNER:-example}/api:${IMAGE_TAG:-latest}
    pull_policy: always
    environment:
      ASPNETCORE_URLS: http://+:5000
      Signing: ${JWT_SECRET}
      Db: ${POSTGRES_PASSWORD}
  frontend:
    image: ghcr.io/${IMAGE_OWNER:-example}/front:${IMAGE_TAG:-latest}
    expose: ['80']
    depends_on:
      api: {condition: service_healthy}
"#;
        let mut cfg = config();
        cfg.service.clear();
        cfg.port = 80;
        let hints = inspect(src)?;
        assert_eq!(hints.primary.as_deref(), Some("frontend"));
        assert_eq!(hints.paths[0].prefix, "/api");
        assert_eq!(hints.paths[0].port, 5000);
        cfg.paths = hints.paths;
        assert_eq!(
            preview(src, &cfg)?["missing"],
            json!(["JWT_SECRET", "POSTGRES_PASSWORD"])
        );
        cfg.env = [
            ("JWT_SECRET".to_string(), "hidden-value-one".to_string()),
            ("POSTGRES_PASSWORD".into(), "hidden-db-value".into()),
            ("IMAGE_TAG".into(), "release-42".into()),
            ("WEB".into(), "public".into()),
        ]
        .into();
        let p = plan(src, &cfg, "abc")?;
        assert_eq!(p.selected, "frontend");
        assert!(p.pull["api"] == Pull::Always);
        assert!(p.missing.is_empty());
        let services = &p.model["services"];
        assert_eq!(services["api"]["image"], "ghcr.io/example/api:release-42");
        assert_eq!(services["frontend"]["environment"], json!({"WEB":"public"}));
        assert!(services["api"].get("pull_policy").is_none());
        assert_eq!(services["api"]["environment"]["Signing"], "${JWT_SECRET}");
        cfg.paths[0].service = "other".into();
        assert!(plan(src, &cfg, "abc").is_err());
        assert!(resolve_image("localhost/repo:${JWT_SECRET}", &cfg.env).is_err());
        assert!(resolve_image("test:${IMAGE_VERSION}", &cfg.env).is_err());
        assert!(resolve_image("test:${IMAGE_TAG:-bad tag}", &BTreeMap::new()).is_err());
        assert!(resolve_image("test:$(command)", &cfg.env).is_err());
        Ok(())
    }
    #[test]
    fn reject_unknown_compose_targets_and_out_of_bounds_files() {
        for input in [
            "services: {}",
            "services: [foo]",
            "services: { 'invalid/name': {image: abc} }",
            "not-yaml: [",
        ] {
            assert!(inspect(input.as_bytes()).is_err());
        }
        let services = |n| {
            (0..n)
                .map(|i| format!("  service{i}: {{image: test}}\n"))
                .collect::<String>()
        };
        assert!(inspect(format!("services:\n{}", services(32)).as_bytes()).is_ok());
        assert!(inspect(format!("services:\n{}", services(33)).as_bytes()).is_err());
        assert!(inspect(&vec![b'a'; 256 * 1024 + 1]).is_err());
        let mut cfg = config();
        cfg.paths = vec![ServicePath {
            prefix: "/api".into(),
            service: "api".into(),
            port: 5000,
        }];
        cfg.validate().unwrap();
        cfg.paths.push(cfg.paths[0].clone());
        assert!(cfg.validate().is_err());
        cfg.paths.pop();
        for path in [
            "no-slash",
            "/",
            "/api/",
            "/api//v1",
            "/../escape",
            "/api ?",
            "/api\n}",
            "/:x",
            "/a%2fb",
        ] {
            cfg.paths[0].prefix = path.into();
            assert!(cfg.validate().is_err());
        }
        cfg.paths[0].prefix = "/api/v1".into();
        cfg.paths[0].port = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn protected_single_service_is_deployable_without_web() {
        let src = br#"services:
  collector:
    build: .
    expose: [8080]
    environment:
      APP_USER: ${APP_USER:-admin}
      APP_PASSWORD: ${APP_PASSWORD:?required}
    volumes: [store:/data]
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
volumes:
  store:
"#;
        let cfg = Config {
            service: String::new(),
            env: [("APP_PASSWORD".into(), "qa-$pass".into())].into(),
            ..config()
        };
        let p = plan(src, &cfg, "new").unwrap();
        let svc = &p.model["services"]["collector"];
        assert_eq!(svc["cap_drop"], json!(["ALL"]));
        assert_eq!(svc["security_opt"], json!(["no-new-privileges:true"]));
        assert_eq!(svc["read_only"], true);
        assert!(svc.get("ports").is_none());
        assert_eq!(svc["volumes"], json!(["store:/data"]));
        assert_eq!(svc["environment"]["APP_PASSWORD"], "qa-$$pass");
        assert_eq!(svc["environment"]["APP_USER"], "${APP_USER:-admin}");
    }

    #[test]
    fn compose_rejects_host_privileges_before_running_docker() {
        for line in [
            "privileged: true",
            "cap_add: [SYS_ADMIN]",
            "cap_drop: [\"${CAP}\"]",
            "security_opt: ['seccomp:unconfined']",
            "security_opt: ['no-new-privileges:false']",
            "security_opt: ['no-new-privileges:true', 'apparmor:unconfined']",
            "security_opt: []",
            "network_mode: host",
            "pid: host",
            "volumes: ['/etc:/host']",
            "extends: base",
            "env_file: /etc/env",
            "build: ../project",
        ] {
            let yaml = format!("services:\n  web:\n    image: nginx\n    {line}\n");
            assert!(plan(yaml.as_bytes(), &config(), "test").is_err(), "{line}")
        }
    }

    #[test]
    fn service_names_must_not_collide_after_docker_tag_normalization() -> Result<()> {
        let src = b"services:\n  web:\n    build: frontend\n  Web:\n    build: docs\n";
        let error = preview(src, &config()).unwrap_err();
        let explanation = crate::problem::presentation(&error).unwrap();
        assert_eq!(explanation.key, "server.checks.service_tag");
        for (tag, part) in [
            ("en", "Docker tag"),
            ("ru", "тег Docker"),
            ("de", "Docker-Tag"),
        ] {
            let text = explanation.render(crate::language::resolve("panel", tag));
            assert!(text.contains("web") && text.contains("Web") && text.contains(part));
        }
        assert!(plan(src, &config(), "abcdef123456").is_err());
        let distinct = b"services:\n  web:\n    build: frontend\n  Docs:\n    build: docs\n";
        let plan = plan(distinct, &config(), "abcdef123456")?;
        assert_ne!(plan.builds[0].0, plan.builds[1].0);
        Ok(())
    }
}
