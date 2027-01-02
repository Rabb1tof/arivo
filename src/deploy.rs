//! Project is a grouping key. Every deployable setting belongs to an instance.
use crate::{
    broker::Task,
    language::{Msg, Text},
    node::Node,
    now,
    util::{digest, field, hostname, ident, random_token, safe_file, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Docker,
    Compose,
    Systemd,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Tcp,
    Udp,
}

/// Explicit Docker bindings for the primary container, independent of HTTP routes.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ContainerPort {
    pub protocol: Protocol,
    pub host: u16,
    pub target: u16,
    #[serde(default)]
    pub public: bool,
}

impl ContainerPort {
    pub fn address(&self) -> std::net::Ipv4Addr {
        if self.public {
            std::net::Ipv4Addr::UNSPECIFIED
        } else {
            std::net::Ipv4Addr::LOCALHOST
        }
    }

    fn mapping(&self) -> String {
        let protocol = match self.protocol {
            Protocol::Tcp => "tcp",
            Protocol::Udp => "udp",
        };
        format!(
            "{}:{}:{}/{protocol}",
            self.address(),
            self.host,
            self.target
        )
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServicePath {
    pub prefix: String,
    pub service: String,
    pub port: u16,
}
pub fn validate_prefix(prefix: &str) -> Result<()> {
    ensure!(
        prefix.starts_with('/')
            && prefix.len() <= 128
            && prefix[1..]
                .split('/')
                .all(|segment| !matches!(segment, "" | "." | "..")
                    && segment
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))),
        crate::language::Msg("server.deploy.route")
    );
    Ok(())
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub project: String,
    pub instance: String,
    pub method: Method,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub directory: String,
    /// Docker image, path relative to the repository, or path in the owner's source directory.
    #[serde(default)]
    pub source: String,
    /// Private source for a self-contained Compose deployment. Never return the
    /// document to a browser, even when editing an existing instance.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub compose_yaml: String,
    #[serde(default, skip_serializing_if = "crate::connections::Links::is_empty")]
    pub connections: crate::connections::Links,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<crate::recipes::Signed>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_hash: String,
    /// An explicit per-instance choice. Absence preserves pre-tag installations.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::template_update::read_tag"
    )]
    pub image_tag: Option<String>,
    /// Only the executor can attach a prior, hash-verified built-in document.
    #[serde(skip)]
    pub(crate) installed_source: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<crate::network_templates::Access>,
    #[serde(default)]
    pub build: String,
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub bind: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<ContainerPort>,
    /// Optional public HTTP listener on the server. Legacy workloads stay private.
    #[serde(default)]
    pub publish: u16,
    /// Recorded by the executor. A node mode change must not change an existing binding on restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    /// Explicit consent to an unfiltered listener, independent of a proxied HTTP publication.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_public: bool,
    #[serde(default)]
    pub memory: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_rotation: Option<crate::containers::logs::Rotation>,
    #[serde(default)]
    pub cpu: f32,
    #[serde(default)]
    pub restart: String,
    #[serde(default)]
    pub health: String,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redirect_aliases: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<ServicePath>,
    #[serde(default)]
    pub automatic: bool,
}
pub(crate) fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|v| v == b'-' || v.is_ascii_lowercase() || v.is_ascii_digit())
        && !s.ends_with('-')
}
pub fn branch(s: &str) -> bool {
    s.len() <= 128
        && !s.is_empty()
        && !s.starts_with('-')
        && s.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && !part.ends_with(".lock")
                && !part.contains("..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}
pub fn image(s: &str) -> bool {
    s.len() <= 240
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && !s.contains("..")
        && !s.contains("//")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":/@._-".contains(&b))
}
pub fn check_repo(s: &str) -> Result<()> {
    let url = url::Url::parse(s).map_err(|error| Msg("server.deploy.git_link").because(error))?;
    ensure!(
        s.len() < 400
            && ((s.starts_with("https://") && url.username().is_empty())
                || (s.starts_with("ssh://") && url.username() == "git"))
            && url.password().is_none()
            && url.host().is_some()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().len() > 1
            && !s.contains(['\\', '%'])
            && !s.split('/').any(|p| matches!(p, "." | ".."))
            && !s.chars().any(|c| c.is_control() || c.is_whitespace()),
        crate::language::Msg("server.deploy.git_url")
    );
    Ok(())
}
impl Method {
    pub(crate) fn host_port(self, port: u16, bind: u16, direct: bool) -> u16 {
        match (self, bind, port) {
            (Method::Systemd, _, _) => port,
            (_, 0, 1..=1023) if direct => 18000 + port,
            (_, 0, _) if direct => port,
            _ => bind,
        }
    }
}
impl Config {
    fn publication(&self) -> Value {
        json!([
            self.port,
            self.bind,
            self.publish,
            self.direct_public,
            self.domains,
            self.redirect_aliases,
            self.ports,
            self.paths,
            self.dns
        ])
    }

    pub fn id(&self) -> String {
        format!("{}:{}", self.project, self.instance)
    }
    pub fn runtime(&self) -> String {
        format!("arivo-{}", &digest(self.id())[..16])
    }
    pub(crate) fn host_port(&self) -> u16 {
        self.method.host_port(self.port, self.bind, self.direct)
    }
    pub(crate) fn mappings(&self) -> Vec<String> {
        let host = self.host_port();
        let mut ports = vec![];
        if self.direct && self.direct_public && self.publish > 0 {
            ports.push(format!("0.0.0.0:{}:{}", self.publish, self.port));
        }
        if host > 0 && (ports.is_empty() || host != self.publish) {
            ports.push(format!("127.0.0.1:{host}:{}", self.port));
        }
        ports.extend(self.ports.iter().map(ContainerPort::mapping));
        ports
    }
    fn sockets(&self) -> impl Iterator<Item = (Protocol, u16)> + '_ {
        [self.host_port(), self.publish]
            .into_iter()
            .filter(|&p| p != 0)
            .map(|p| (Protocol::Tcp, p))
            .chain(self.ports.iter().map(|p| (p.protocol, p.host)))
    }
    fn edit_variables(&mut self, saved: BTreeMap<String, String>, data: &Value) -> Result<()> {
        let merge = data["merge_env"] == true;
        let replace = data["replace_env"] == true;
        if self.template == "adguard-home" {
            ensure!(
                self.env
                    .get("ADMIN_PASSWORD")
                    .is_none_or(|v| Some(v) == saved.get("ADMIN_PASSWORD")),
                crate::language::Msg("server.deploy.adguard")
            );
        }
        let remove: Vec<String> = match data.get("remove_env") {
            Some(keys) => serde_json::from_value(keys.clone())
                .map_err(|error| Msg("server.deploy.removed").because(error))?,
            None => Vec::new(),
        };
        ensure!(
            !(merge && replace) && (remove.is_empty() || merge),
            crate::language::Msg("server.deploy.edit_mode")
        );
        if !replace {
            let changes = std::mem::replace(&mut self.env, saved);
            if merge {
                for key in remove {
                    ensure!(
                        !changes.contains_key(&key) && self.env.remove(&key).is_some(),
                        crate::language::Msg("server.deploy.variable_changed")
                    );
                }
                self.env.extend(changes);
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.connections.validate(self)?;
        if let Some(tag) = &self.image_tag {
            crate::template_tags::validate_tag(tag)?;
        }
        if let Some(rotation) = self.log_rotation {
            ensure!(
                self.method != Method::Systemd,
                crate::language::Msg("server.deploy.journal")
            );
            rotation.validate()?;
        }
        ensure!(
            !self.template.is_empty()
                || (self.recipe.is_none()
                    && self.template_hash.is_empty()
                    && self.image_tag.is_none()),
            crate::language::Msg("server.deploy.template_only")
        );
        if !self.compose_yaml.is_empty() {
            ensure!(
                self.method == Method::Compose
                    && self.repo.is_empty()
                    && self.template.is_empty()
                    && self.source == "compose.yaml",
                crate::language::Msg("server.deploy.yaml")
            );
            ensure!(
                self.compose_yaml.len() <= 256 * 1024 && !self.compose_yaml.trim().is_empty(),
                crate::language::Msg("server.deploy.paste")
            );
        }
        ensure!(
            slug(&self.project) && slug(&self.instance),
            crate::language::Msg("server.deploy.names")
        );
        ensure!(
            self.version.len() <= 90 && self.version.chars().all(|c| !c.is_control()),
            crate::language::Msg("server.deploy.version")
        );
        ensure!(
            self.cpu.is_finite()
                && self.cpu >= 0.
                && self.cpu <= 256.
                && (self.cpu == 0. || self.cpu >= 0.01)
                && (self.memory == 0 || (16..=1048576).contains(&self.memory)),
            crate::language::Msg("server.deploy.resources")
        );
        ensure!(
            matches!(self.restart.as_str(), "" | "always" | "on-failure" | "no"),
            crate::language::Msg("server.deploy.restart")
        );
        if !self.repo.is_empty() {
            check_repo(&self.repo)?;
            ensure!(
                branch(&self.branch),
                crate::language::Msg("server.deploy.branch")
            );
            if !self.directory.is_empty() {
                safe_file(&self.directory)?;
            }
        } else {
            ensure!(
                self.directory.is_empty(),
                crate::language::Msg("server.deploy.git_directory")
            );
        }
        ensure!(
            self.dns.is_none() || self.template == "adguard-home",
            crate::language::Msg("server.deploy.dns")
        );
        ensure!(
            self.bind == 0 || (self.bind >= 1024 && self.port != 0),
            crate::language::Msg("server.deploy.local_port")
        );
        ensure!(
            self.ports.is_empty() || (self.method != Method::Systemd && self.ports.len() <= 16),
            crate::language::Msg("server.deploy.port_count")
        );
        let mut used = BTreeSet::from([
            (Protocol::Tcp, self.host_port()),
            (Protocol::Tcp, self.publish),
        ]);
        for port in &self.ports {
            ensure!(
                port.host >= 1024
                    && port.target > 0
                    && !matches!(port.host, 8731..=8733 | 28731..=28732),
                crate::language::Msg("server.deploy.port_pair")
            );
            ensure!(
                used.insert((port.protocol, port.host)),
                crate::language::Text {
                    key: "server.checks.protocol",
                    args: serde_json::json!({"port": port.host.to_string()})
                }
            );
        }
        if self.publish != 0 {
            ensure!(
                self.port > 0,
                crate::language::Msg("server.deploy.http_port")
            );
            ensure!(
                self.publish >= 1024 && (self.direct_public || self.publish != self.host_port()),
                crate::language::Msg("server.deploy.external_port")
            );
            ensure!(
                !self.direct_public || self.method != Method::Systemd || self.publish == self.port,
                crate::language::Msg("server.deploy.direct")
            );
        }
        ensure!(
            !self.direct_public || self.publish != 0,
            crate::language::Msg("server.deploy.ip_port")
        );
        ensure!(
            self.port > 0 || (self.domains.is_empty() && self.health.is_empty()),
            crate::language::Msg("server.deploy.port_required")
        );
        ensure!(
            self.health.is_empty()
                || (self.health.starts_with('/')
                    && !self.health.starts_with("//")
                    && !self
                        .health
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace())
                    && self.health.len() <= 256),
            crate::language::Msg("server.deploy.health_path")
        );
        for s in [&self.build, &self.start] {
            ensure!(
                s.len() <= 2048 && !s.contains('\0'),
                crate::language::Msg("server.deploy.command")
            );
        }
        match self.method {
            Method::Systemd => {
                ensure!(
                    self.port == 0 || self.port >= 1024,
                    crate::language::Msg("server.deploy.unprivileged")
                );
                ensure!(
                    !self.start.trim().is_empty() || !self.source.is_empty(),
                    crate::language::Msg("server.deploy.run_command")
                );
                if !self.source.is_empty() {
                    safe_file(&self.source)?;
                }
                ensure!(
                    !self.repo.is_empty() || !self.source.is_empty(),
                    crate::language::Msg("server.deploy.service_source")
                );
            }
            Method::Docker => {
                if self.repo.is_empty() {
                    ensure!(
                        image(&self.source),
                        crate::language::Msg("server.deploy.image_tag")
                    )
                } else if !self.source.is_empty() {
                    safe_file(&self.source)?;
                }
            }
            Method::Compose => {
                safe_file(&self.source)?;
                if !self.service.is_empty() {
                    ident(&self.service)?;
                }
            }
        }
        ensure!(
            self.env.len() <= 128
                && self.env.iter().all(|(k, v)| !k.is_empty()
                    && k.len() <= 120
                    && !k.as_bytes()[0].is_ascii_digit()
                    && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && v.len() <= 4096
                    && !v.contains(['\0', '\r', '\n'])),
            crate::language::Msg("server.deploy.parameters")
        );
        ensure!(
            self.domains.len() <= crate::catalog::MAX_DOMAINS,
            crate::language::Msg("server.deploy.domains")
        );
        ensure!(
            !self.redirect_aliases || self.domains.len() >= 2,
            crate::language::Msg("server.deploy.redirect")
        );
        ensure!(
            self.domains.iter().collect::<BTreeSet<_>>().len() == self.domains.len(),
            crate::language::Msg("server.deploy.duplicate")
        );
        ensure!(
            self.paths.is_empty()
                || (self.method == Method::Compose && self.port > 0 && self.paths.len() <= 16),
            crate::language::Msg("server.deploy.routes")
        );
        let mut prefixes = BTreeSet::new();
        for path in &self.paths {
            validate_prefix(&path.prefix)?;
            ident(&path.service)?;
            ensure!(
                path.port != 0 && prefixes.insert(&path.prefix),
                crate::language::Msg("server.deploy.path_ports")
            );
        }
        for d in &self.domains {
            hostname(d)?;
        }
        if !self.template.is_empty() {
            crate::templates::validate(self)?;
        }
        Ok(())
    }
    pub(crate) fn check_domain_change(&self, domains: &[String]) -> Result<()> {
        ensure!(
            !matches!(self.template.as_str(), "adminer" | "adguard-home") || domains.is_empty(),
            crate::language::Msg("server.deploy.local")
        );
        ensure!(
            self.template != "headscale" || domains.len() == 1,
            crate::language::Msg("server.deploy.headscale")
        );
        if !self.template.is_empty()
            && (crate::recipes::meta(self)?.domain || self.template == "wg-easy")
        {
            ensure!(
                domains.first() == self.domains.first(),
                crate::language::Msg("server.deploy.primary")
            );
        }
        Ok(())
    }

    pub fn env_text(&self) -> String {
        let mut vars = self.env.clone();
        if !self.template.is_empty() {
            vars.extend(crate::templates::derived(self));
        }
        if self.port != 0 {
            vars.entry("PORT".into())
                .or_insert_with(|| self.port.to_string());
        }
        vars.iter()
            .map(|(k, v)| {
                if self.method == Method::Compose {
                    // env-file uses dotenv parsing. Quote literal values so comments,
                    // dollars, spaces, quotes and backslashes survive interpolation.
                    let escaped = serde_json::to_string(&v.replace('$', "$$")).expect("string");
                    format!("{k}={escaped}\n")
                } else {
                    format!("{k}={v}\n")
                }
            })
            .collect()
    }
}
#[derive(Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Runtime {
    /// Exact primary image selected for this template release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_image_id: Option<String>,
    /// Registry manifests selected explicitly without rewriting shared local tags.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub registry_manifests: BTreeMap<String, String>,
    /// Private receipts for the Dockerfiles reviewed with a Git release.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub build_inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outline_fingerprint: String,
    pub release: String,
    /// The first release of a Compose instance. Absent on the initial
    /// deployment and on older manifests, where release is the identity.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lineage: String,
    pub previous: Option<String>,
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<String>,
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub path_targets: BTreeMap<String, String>,
    /// Internal endpoints for explicitly configured, private TCP listeners.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tcp_targets: BTreeMap<u16, String>,
    pub running: bool,
    /// The process or publication still needs an explicit owner decision.
    /// Automatic discovery must not expose this service after a reboot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publication_pending: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub recovery: String,
    pub changed: i64,
    pub revision: String,
}

impl Runtime {
    pub(crate) fn launch_unverified(&self) -> bool {
        matches!(self.recovery.as_str(), "start" | "replace")
    }

    pub(crate) fn lineage(&self) -> &str {
        if self.lineage.is_empty() {
            &self.release
        } else {
            &self.lineage
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Deployment {
    pub config: Config,
    pub runtime: Runtime,
}
pub(crate) const STALE_CONFIG: crate::language::Msg = crate::language::Msg("server.deploy.stale");

impl Deployment {
    /// A release fixes the private launch inputs. Addresses can still be
    /// edited in place, even within a single second. Do not expose a digest
    /// of secrets or invalidate valid edits when a Docker lease changes.
    pub(crate) fn config_version(&self) -> String {
        let mut state = json!([
            self.config.id(),
            self.runtime.release,
            self.config.method,
            self.config.direct,
            self.config.publication()
        ]);
        if let Some(rotation) = self.config.log_rotation {
            // Keep the previous digest for existing manifests and approvals.
            state.as_array_mut().unwrap().push(json!(rotation));
        }
        if let Some(tag) = &self.config.image_tag {
            // A selection-only change keeps the same release and containers.
            state.as_array_mut().unwrap().push(json!(tag));
        }
        digest(state.to_string())
    }

    fn edit_publication(&self, desired: &mut Config, data: &Value) -> Result<()> {
        let raw = &data["config"];
        let old = &self.config;
        if let Some(value) = raw.get("log_rotation") {
            ensure!(
                value.is_object(),
                crate::language::Msg("server.deploy.rotation")
            );
            ensure!(
                desired.log_rotation == old.log_rotation
                    || data["expected_config"] == self.config_version(),
                crate::language::Msg("server.deploy.log_config")
            );
        } else {
            desired.log_rotation = old.log_rotation;
        }
        if raw.get("ports").is_none() {
            desired.ports.clone_from(&old.ports);
        }
        if raw.get("publish").is_none() {
            desired.publish = old.publish;
            desired.direct_public = old.direct_public;
        }
        if raw.get("domains").is_none() {
            desired.domains.clone_from(&old.domains);
            if raw.get("redirect_aliases").is_none() {
                desired.redirect_aliases = old.redirect_aliases;
            }
        }
        if raw.get("bind").is_none() {
            desired.bind = old.bind;
        }
        if raw.get("port").is_none() {
            desired.port = old.port;
        }
        if raw.get("paths").is_none() {
            desired.paths.clone_from(&old.paths);
        }
        if raw.get("dns").is_none() {
            desired.dns.clone_from(&old.dns);
        }
        if let Some(expected) = data.get("expected_config") {
            ensure!(*expected == self.config_version(), STALE_CONFIG);
        } else {
            // Existing clients may still edit parameters, but cannot open
            // an address by replaying the contents of an old form.
            ensure!(desired.publication() == old.publication(), STALE_CONFIG);
        }
        Ok(())
    }

    pub(crate) fn fingerprint(&self) -> Result<String> {
        Ok(digest(serde_json::to_vec(self)?))
    }
    fn targets_running(&self, services: &[crate::services::Service]) -> bool {
        !self.runtime.targets.is_empty()
            && self
                .runtime
                .targets
                .iter()
                .all(|id| services.iter().any(|s| &s.id == id && s.running))
    }
    fn update_config(&self) -> Config {
        let mut config = self.config.clone();
        if self.runtime.revision.get(..12) == Some(config.version.as_str()) {
            config.version.clear();
        }
        config
    }
    pub fn exposed(&self) -> Value {
        self.public_config(&std::cell::OnceCell::new())
    }
    fn public_config(&self, address: &std::cell::OnceCell<Option<std::net::Ipv4Addr>>) -> Value {
        let mut v = serde_json::to_value(&self.config).unwrap();
        v.as_object_mut().unwrap().remove("env");
        v.as_object_mut().unwrap().remove("recipe");
        if let Some(mut meta) = crate::templates::image_summary(&self.config) {
            meta["app_digest"] = json!(self.runtime.template_image_id);
            v["template_images"] = meta;
        }
        if v.as_object_mut().unwrap().remove("compose_yaml").is_some() {
            v["inline_compose"] = json!(true);
        }
        v["variables"] = json!(self.config.env.keys().collect::<Vec<_>>());
        v["id"] = Value::String(self.config.id());
        v["config_version"] = json!(self.config_version());
        v["runtime"] = json!(self.runtime);
        if self.runtime.recovery == "replace" {
            // The release identifies the candidate to reconcile. A matching
            // name in a service inventory is not proof of its active image.
            v["runtime"]["unknown"] = json!(true);
            v["runtime"]["running"] = json!(false);
        }
        if self.config.method == Method::Compose {
            v["runtime"]["lineage"] = json!(self.runtime.lineage());
        }
        v["runtime"].as_object_mut().unwrap().remove("build_inputs");
        if self.config.direct {
            v["local_port"] = json!(self.config.host_port());
        }
        if self.config.publish != 0 {
            v["server_ip"] = json!(address.get_or_init(crate::lan::server_address));
        }
        v
    }
}
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub mode: String,
    pub branches: Vec<String>,
    pub watch: Vec<String>,
    pub max: usize,
    pub pattern: String,
}
impl Rule {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.mode.as_str(), "off" | "all" | "selected" | "existing") && self.max <= 20,
            crate::language::Msg("server.deploy.mode")
        );
        ensure!(
            self.mode != "selected" || !self.branches.is_empty(),
            crate::language::Msg("server.deploy.branch_required")
        );
        ensure!(
            self.branches.iter().all(|s| branch(s)) && self.watch.iter().all(|s| slug(s)),
            crate::language::Msg("server.deploy.instances")
        );
        if self.mode == "existing" {
            ensure!(
                !self.watch.is_empty()
                    && self.max == 0
                    && self.pattern.is_empty()
                    && self.branches.is_empty(),
                crate::language::Msg("server.deploy.existing")
            );
        }
        if !self.pattern.is_empty() {
            ensure!(
                self.pattern.contains("{instance}"),
                crate::language::Text {
                    key: "server.checks.instance_token",
                    args: serde_json::json!({"token": ("{instance}").to_string()})
                }
            );
            hostname(
                &self
                    .pattern
                    .replace("{project}", "p")
                    .replace("{instance}", "i"),
            )?;
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Hook {
    pub id: String,
    pub key: String,
    pub project: String,
    pub rule: Rule,
}
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Start,
    Reconcile,
    Stop,
    Restart,
    Rollback,
    Remove,
}

enum DeployOrigin<'a> {
    Manual(Option<&'a str>, Option<String>),
    ReviewedCreate(Option<&'a str>),
    Guarded(Option<String>),
    Push(&'a str),
}

fn bind_review(reply: &mut Value, inputs: &Value) -> Result<()> {
    if let Some(state) = reply.as_object_mut().and_then(|o| o.remove("launch_state")) {
        let state = state
            .as_str()
            .ok_or(crate::language::Msg("server.deploy.snapshot"))?;
        reply["launch_guard"] =
            json!({"state":state,"proof":crate::runtime::launch_state::seal(state,inputs)?});
    }
    Ok(())
}

fn check_conflicts(cfg: &Config, all: &[Deployment]) -> Result<()> {
    for d in all {
        let c = &d.config;
        if c.id() == cfg.id() {
            continue;
        }
        ensure!(
            !c.domains.iter().any(|d| cfg.domains.contains(d)),
            crate::language::Msg("server.deploy.domain_taken")
        );
        for (protocol, port) in cfg.sockets() {
            ensure!(
                !c.sockets().any(|pair| pair == (protocol, port)),
                crate::language::Text {
                    key: "server.checks.used",
                    args: serde_json::json!({"port": port.to_string(),"instance": (c.id()).to_string()})
                }
            );
        }
    }
    Ok(())
}
impl Node {
    // Called with the node write permit. Normal reads do no extra IPC. On
    // restart or after a lost reply compare only fingerprints, then retrieve
    // changed manifests one at a time to stay within the broker packet limit.
    async fn sync_instances_locked(&self) -> Result<()> {
        self.sync_instances_before(None).await
    }

    async fn sync_instances_before(&self, deadline: Option<tokio::time::Instant>) -> Result<()> {
        if !self.sync_instances.load(Ordering::Acquire) {
            return Ok(());
        }
        // Bound only the inventory IPC. DeploymentIndex also reconciles
        // durable native-switch receipts under deployment.lock. Never replay
        // a deploy on timeout or interrupt a database save in progress.
        // The next sync starts at the index and skips verified manifests.
        let read = async |task| -> Result<Value> {
            if let Some(end) = deadline {
                let timeout = || crate::problem::NoReply(Msg("server.broker.reply"));
                ensure!(tokio::time::Instant::now() < end, timeout());
                return tokio::time::timeout_at(end, self.broker.run(task))
                    .await
                    .map_err(|_| timeout())?;
            }
            self.broker.run(task).await
        };
        let index: BTreeMap<String, Option<String>> =
            serde_json::from_value(read(Task::DeploymentIndex).await?)?;
        let mut changed = 0;
        for (id, fingerprint) in index {
            let key = format!("instance:{id}");
            let previous = self.db.load::<Deployment>(&key).await?;
            if let Some(fingerprint) = fingerprint {
                if previous
                    .as_ref()
                    .map(Deployment::fingerprint)
                    .transpose()?
                    .as_ref()
                    == Some(&fingerprint)
                {
                    continue;
                }
                let item: Deployment = serde_json::from_value(
                    read(Task::ReadDeployment {
                        id: id.clone(),
                        fingerprint: fingerprint.clone(),
                    })
                    .await?,
                )?;
                ensure!(
                    item.config.id() == id && item.fingerprint()? == fingerprint,
                    crate::language::Msg("server.deploy.state_changed")
                );
                self.db.save(&key, &item).await?;
            } else if let Some(item) = previous {
                self.forget_instance(&item).await?;
            } else {
                continue;
            }
            changed += 1;
        }
        self.sync_instances.store(false, Ordering::Release);
        if changed != 0 {
            let _ = self
                .db
                .record_text(
                    "recovery",
                    None,
                    Text {
                        key: "server.deployment.restored",
                        args: json!({"count":changed}),
                    },
                )
                .await;
        }
        Ok(())
    }

    async fn sync_if_idle(&self, deadline: Option<tokio::time::Instant>) -> Result<()> {
        if self.sync_instances.load(Ordering::Acquire)
            && let Ok(_sync) = self.background_sync.try_lock()
            && let Ok(_guard) = self.jobs.try_acquire()
        {
            self.sync_instances_before(deadline).await?;
        }
        Ok(())
    }

    async fn save_instance(&self, item: &Deployment) -> Result<()> {
        self.db
            .save(&format!("instance:{}", item.config.id()), item)
            .await
            .map_err(|e| crate::language::Msg("server.deploy.database").because(e))?;
        self.sync_instances.store(false, Ordering::Release);
        Ok(())
    }

    pub async fn deployments(&self) -> Result<Vec<Deployment>> {
        self.sync_if_idle(None).await?;
        self.db.list("instance:").await
    }

    pub(crate) async fn inventory_deployments(
        &self,
        deadline: tokio::time::Instant,
    ) -> Result<Vec<Deployment>> {
        self.sync_if_idle(Some(deadline)).await?;
        // A concurrent recovery or write can leave only part of the index
        // visible. Do not infer unmanaged targets from that partial state.
        ensure!(
            !self.sync_instances.load(Ordering::Acquire),
            crate::problem::Busy::Project
        );
        self.db.list("instance:").await
    }
    pub async fn deployment(&self, id: &str) -> Result<Deployment> {
        self.sync_if_idle(None).await?;
        self.db
            .load(&format!("instance:{id}"))
            .await?
            .ok_or_else(|| crate::language::Msg("server.deploy.missing").into())
    }
    pub(crate) async fn persist_deploy(&self, item: &Deployment) -> Result<()> {
        self.save_instance(item).await?;
        self.refresh_services().await?;
        Ok(())
    }
    async fn record_failed_deploy(
        &self,
        id: &str,
        actor: &'static str,
        error: &anyhow::Error,
    ) -> Result<()> {
        let unknown = error.is::<crate::broker::MissingMutationReply>();
        let text = crate::language::Text {
            key: if unknown {
                "deploy.verify_result"
            } else {
                "deploy.failed"
            },
            args: json!({"instance":id}),
        };
        // Old executors only return one of four exact first-party descriptions.
        let build_log = !unknown
            && match crate::problem::code(error) {
                "build_log" => true,
                "" if crate::problem::presentation(error).is_none() => {
                    crate::broker::download::build_message(&error.to_string())
                }
                _ => false,
            };
        let write = crate::store::Store::write_event(
            "error",
            Some((id, actor, if unknown { "unknown" } else { "failed" })),
            text.render(crate::language::resolve("panel", "en")),
            Value::Null,
            json!({"presentation":text,"build_log":build_log}),
        );
        self.db.run(move |db| write(db)).await
    }

    async fn deploy_locked(
        &self,
        config: Config,
        preview: Option<String>,
        check: Option<String>,
        create: Option<String>,
        origin: DeployOrigin<'_>,
        request: Option<&str>,
    ) -> Result<Value> {
        let manual_create = matches!(origin, DeployOrigin::ReviewedCreate(_));
        let reviewed_state = match &origin {
            DeployOrigin::Manual(_, state) | DeployOrigin::Guarded(state) => state.clone(),
            _ => None,
        };
        let (actor, automatic_from, guard_launch, reviewed_builds) = match origin {
            DeployOrigin::Manual(proof, _) | DeployOrigin::ReviewedCreate(proof) => {
                ("owner", None, false, proof.map(str::to_owned))
            }
            DeployOrigin::Guarded(_) => ("owner", None, true, None),
            DeployOrigin::Push(id) => ("git", Some(id.to_owned()), true, None),
        };
        config.validate()?;
        let all = self.deployments().await?;
        check_conflicts(&config, &all)?;
        let id = config.id();
        let prior = all.iter().find(|p| p.config.id() == id);
        let expected_config = prior.map(Deployment::config_version);
        if let Some(old) = prior {
            ensure!(
                !old.runtime.publication_pending,
                crate::language::Msg("server.deploy.unfinished")
            );
            if !config.template.is_empty() {
                ensure!(
                    old.config.image_tag == config.image_tag
                        && if config.installed_source.is_some() {
                            config.template_hash == old.config.template_hash
                                && old.config.recipe.is_none()
                        } else {
                            crate::recipes::bytes(&old.config)? == crate::recipes::bytes(&config)?
                        },
                    crate::language::Msg("server.deploy.revision")
                );
            }
            ensure!(
                old.config.method == config.method && old.config.template == config.template,
                crate::language::Msg("server.deploy.method")
            );
        }
        let task = self.tasks.begin(&config, actor, request);
        self.sync_instances
            .store(self.broker.enabled(), Ordering::Release);
        let value = match self
            .broker
            .run(Task::Deploy {
                config: Box::new(config),
                accept_progress: true,
                manual_create,
                preview,
                check,
                create,
                automatic_from,
                guard_launch,
                reviewed_builds,
                reviewed_state,
                expected_config,
            })
            .await
        {
            Ok(value) => value,
            Err(error) => {
                crate::trace::Trace::failure("deploy", &error);
                self.services.invalidate();
                task.failed(&error);
                let _ = self.record_failed_deploy(&id, actor, &error).await;
                return Err(error);
            }
        };
        let item: Deployment = serde_json::from_value(value)?;
        self.persist_deploy(&item).await?;
        let before = all
            .iter()
            .find(|p| p.config.id() == id)
            .map(crate::timeline::instance)
            .unwrap_or_default();
        let version = item
            .config
            .image_tag
            .as_ref()
            .unwrap_or(&item.config.version);
        let message = Text {
            key: if item.config.image_tag.is_some() {
                "server.deployment.image_updated"
            } else {
                "server.deployment.installed"
            },
            args: json!({"id":id,"version":version}),
        };
        self.db
            .record_change_text(
                "deploy",
                Some((&id, actor, "done")),
                message.clone(),
                crate::timeline::delta(&before, &crate::timeline::instance(&item)),
            )
            .await?;
        task.completed(if item.config.image_tag.is_some() {
            message
        } else {
            Text {
                key: "server.deployment.version",
                args: json!({"version":version}),
            }
        });
        Ok(item.exposed())
    }

    pub async fn project_call(&self, op: &str, data: Value) -> Result<Value> {
        if op == "projects" {
            self.sync_if_idle(None).await?;
            // A concurrent index recovery can be between two manifest
            // writes. Do not retain that intermediate list across the wait.
            let mut saved: Option<Vec<Deployment>> = if self.sync_instances.load(Ordering::Acquire)
            {
                None
            } else {
                Some(self.db.list("instance:").await?)
            };
            // The updater holds the executor lock during the first discovery.
            // An uninitialized inventory does not mean every service stopped.
            let mut writing = None;
            if saved.as_ref().is_none_or(|list| !list.is_empty())
                && self.broker.enabled()
                && let Err(error) = self.refresh_if_needed().await
            {
                // A write holds the slot after synchronizing the index. A
                // bare Busy during startup or interrupted recovery does not
                // prove that the saved list is complete.
                if data["display_pending"] != true || self.paused_inventory(&error).await.is_none()
                {
                    return Err(error);
                }
                saved = None;
                let writer = self.tasks.active_write();
                if !self.sync_instances.load(Ordering::Acquire) {
                    // The write finished while we checked the previous
                    // snapshot. Recheck once, without replaying a mutation.
                    self.refresh_if_needed().await?;
                } else if let Some((
                    target,
                    "deploy" | "lifecycle" | "bind-domains" | "remove-instance"
                    | "dependency-apply",
                )) = writer
                {
                    writing = Some(target);
                } else {
                    return Err(error);
                }
            }
            let mut list = match saved {
                Some(list) => list,
                None => self.db.list("instance:").await?,
            };
            let invalidated = self.services.needs_refresh();
            let services = self.services.all.read().await;
            let sources = self.services.sources.read().await;
            let mut unknown = std::collections::BTreeSet::new();
            for item in &mut list {
                if item.runtime.targets.iter().any(|id| {
                    crate::services::unknown(id, services.iter().find(|s| &s.id == id), &sources)
                }) {
                    unknown.insert(item.config.id());
                }
                item.runtime.running = item.targets_running(&services);
            }
            drop(sources);
            drop(services);
            let address = std::cell::OnceCell::new();
            return Ok(Value::Array(
                list.iter()
                    .map(|d| {
                        let mut data = d.public_config(&address);
                        if writing
                            .as_ref()
                            .is_some_and(|target| invalidated || *target == d.config.id())
                        {
                            data["runtime"]["busy"] = json!(true);
                            data["runtime"]["unknown"] = json!(true);
                            data["runtime"]["running"] = json!(false);
                        } else if unknown.contains(&d.config.id()) {
                            data["runtime"]["unknown"] = json!(true);
                        }
                        data
                    })
                    .collect(),
            ));
        }
        if op == "git-rule" {
            let project = text(&data, "project")?;
            let hook: Option<Hook> = self.db.load(&format!("hook:{project}")).await?;
            return Ok(hook.map_or_else(
                || json!({"rule":{"mode":"off","max":0,"watch":[],"branches":[],"pattern":""}}),
                |h| json!({"id":h.id,"rule":h.rule}),
            ));
        }
        if op == "port-status" {
            let port = serde_json::from_value(data["port"].clone())?;
            let id = field(&data, "id").to_owned();
            let preferred = data["preferred"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or_default();
            let mut reserved = vec![];
            for item in self.deployments().await? {
                reserved.extend(
                    item.config
                        .ports
                        .iter()
                        .filter(|p| p.protocol == Protocol::Tcp)
                        .map(|p| p.host),
                );
                if item.config.id() != id {
                    reserved.push(item.config.publish);
                    reserved.push(item.config.host_port());
                }
            }
            if let Some(local) = data["local"].as_u64().and_then(|v| u16::try_from(v).ok()) {
                reserved.push(local);
            }
            return self
                .broker
                .run(Task::PortStatus {
                    id,
                    port,
                    preferred,
                    reserved,
                })
                .await;
        }
        let _slot = if matches!(
            op,
            "detect"
                | "preview"
                | "source-files"
                | "project-version"
                | "template-plan"
                | "dependency-plan"
        ) {
            self.checks
                .try_acquire()
                .map_err(|error| Msg("server.deploy.project_busy").because(error))?
        } else {
            let slot = self.write_slot().await?;
            self.sync_instances_locked().await?;
            slot
        };
        let request = data["request_id"].as_str();
        let task = match op {
            "bind-domains" | "lifecycle" | "remove-instance" | "project-version" => {
                let item = self.deployment(text(&data, "id")?).await?;
                let kind = match op {
                    "bind-domains" => "bind-domains",
                    "lifecycle" => "lifecycle",
                    "remove-instance" => "remove-instance",
                    _ => "project-version",
                };
                Some(self.tasks.start(
                    &item.config.id(),
                    item.config.method,
                    "owner",
                    kind,
                    request,
                ))
            }
            "preview" if data["edit"] == true => {
                let mut cfg: Config = serde_json::from_value(data["config"].clone())?;
                if !cfg.template.is_empty() && cfg.recipe.is_none() {
                    let old = self.deployment(&cfg.id()).await?;
                    crate::recipes::historical(self, &old, &mut cfg).await?;
                }
                cfg.validate()?;
                Some(
                    self.tasks
                        .start(&cfg.id(), cfg.method, "owner", "preview", request),
                )
            }
            _ => None,
        };
        let result = self.run_project_call(op, data).await;
        if result.is_err()
            && matches!(
                op,
                "template-apply"
                    | "dependency-apply"
                    | "bind-domains"
                    | "lifecycle"
                    | "remove-instance"
            )
            && self.sync_instances.load(Ordering::Acquire)
        {
            // The executor may already have restored the previous release.
            // Its manifest can be identical even when the containers changed.
            self.services.invalidate();
        }
        if let Some(task) = task {
            match &result {
                Ok(value) => {
                    let message = match op {
                        "bind-domains" if value["publish"].as_u64().unwrap_or_default() > 0 => {
                            Text {
                                key: "server.project.saved_port",
                                args: json!({"port":value["publish"].to_string()}),
                            }
                        }
                        "bind-domains" => Msg("server.project.saved_routes").into(),
                        "remove-instance" => Text::from_server(&value["presentation"])
                            .unwrap_or_else(|| {
                                value["message"].as_str().map_or_else(
                                    || Msg("server.project.removed").into(),
                                    Text::original,
                                )
                            }),
                        "preview" => Msg("server.project.preview").into(),
                        "project-version" if value["available"] == true => {
                            Msg("server.project.available").into()
                        }
                        "project-version" => Msg("server.project.checked").into(),
                        _ => Msg("server.project.state").into(),
                    };
                    task.completed_with_cleanup(message, value["cleanup_pending"] == true);
                }
                Err(error) => task.failed(error),
            }
        }
        result
    }
    async fn run_project_call(&self, op: &str, data: Value) -> Result<Value> {
        match op {
            "source-files" => {
                self.broker
                    .run(Task::SourceFiles {
                        directory: field(&data, "directory").to_owned(),
                        method: serde_json::from_value(data["method"].clone())?,
                    })
                    .await
            }
            "detect" => {
                let repo = text(&data, "repo")?.to_owned();
                let git_branch = text(&data, "branch")?.to_owned();
                let directory = field(&data, "directory").to_owned();
                check_repo(&repo)?;
                ensure!(
                    branch(&git_branch),
                    crate::language::Msg("server.deploy.check_branch")
                );
                self.broker
                    .run(Task::Detect {
                        repo,
                        branch: git_branch,
                        directory,
                        project: field(&data, "project").to_owned(),
                        access: field(&data, "git_access").to_owned(),
                    })
                    .await
            }
            "bind-domains" => {
                let id = text(&data, "id")?.to_owned();
                let previous = self.deployment(&id).await?;
                let before = crate::timeline::instance(&previous);
                let expected_config = previous.config_version();
                let expected = text(&data, "expected_config")
                    .map_err(|error| Msg("server.deploy.config_version").because(error))?;
                ensure!(expected == expected_config, STALE_CONFIG);
                let direct_running = data
                    .get("direct_running")
                    .map(|v| v.as_bool().ok_or(Msg("server.deploy.direct_running")))
                    .transpose()?;
                if let Some(expected) = direct_running {
                    ensure!(
                        data.get("publish").is_some() && previous.runtime.running == expected,
                        crate::runtime::BIND_STATE
                    );
                    let services = self.services.all.read().await;
                    let sources = self.services.sources.read().await;
                    ensure!(
                        !previous
                            .runtime
                            .targets
                            .iter()
                            .any(|id| crate::services::unknown(
                                id,
                                services.iter().find(|s| &s.id == id),
                                &sources
                            )),
                        crate::runtime::BIND_STATE
                    );
                } else {
                    ensure!(
                        data["direct_public"] != true && !previous.config.direct_public,
                        crate::runtime::BIND_MODE
                    );
                }
                let mut config = previous.config;
                ensure!(
                    data.get("domains").is_some()
                        || data.get("publish").is_some()
                        || data.get("redirect_aliases").is_some(),
                    crate::language::Msg("server.deploy.address")
                );
                if let Some(previous) = data.get("previous_domains") {
                    ensure!(
                        *previous == json!(config.domains),
                        crate::language::Msg("server.deploy.domains_changed")
                    );
                }
                if let Some(domains) = data.get("domains") {
                    let next: Vec<String> = serde_json::from_value(domains.clone())?;
                    config.check_domain_change(&next)?;
                    config.domains = next;
                    if config.domains.len() < 2 {
                        config.redirect_aliases = false;
                    }
                }
                if let Some(value) = data.get("redirect_aliases") {
                    config.redirect_aliases = value
                        .as_bool()
                        .ok_or(crate::language::Msg("server.gateway.redirect_mode"))?;
                }
                if let Some(port) = data.get("publish") {
                    config.publish = serde_json::from_value(port.clone())
                        .map_err(|error| Msg("server.deploy.check_external").because(error))?;
                    config.direct_public = data["direct_public"] == true;
                }
                config.validate()?;
                check_conflicts(&config, &self.deployments().await?)?;
                self.sync_instances
                    .store(self.broker.enabled(), Ordering::Release);
                let item: Deployment = serde_json::from_value(
                    self.broker
                        .run(Task::Bind {
                            id: id.clone(),
                            expected_config,
                            direct_running,
                            domains: config.domains,
                            redirect_aliases: config.redirect_aliases,
                            publish: config.publish,
                            direct_public: config.direct_public,
                        })
                        .await?,
                )?;
                self.save_instance(&item).await?;
                // A direct rebind can replace the process while discovery is
                // sampling it. Never reuse that intermediate "stopped" state
                // on the next project read or restart approval.
                if direct_running == Some(true) {
                    self.services.invalidate();
                }
                let message = if data.get("publish").is_none() {
                    Text {
                        key: "server.deployment.domains",
                        args: json!({"id":id}),
                    }
                } else if config.publish == 0 {
                    Text {
                        key: "server.deployment.close",
                        args: json!({"id":id}),
                    }
                } else {
                    Text {
                        key: "server.deployment.open",
                        args: json!({"id":id,"port":config.publish.to_string()}),
                    }
                };
                self.db
                    .record_change_text(
                        "domain",
                        Some((&id, "owner", "done")),
                        message,
                        crate::timeline::delta(&before, &crate::timeline::instance(&item)),
                    )
                    .await?;
                Ok(item.exposed())
            }
            "project-version" => {
                let item = self.deployment(text(&data, "id")?).await?;
                let mut reply = self
                    .broker
                    .run(Task::ProjectVersion {
                        id: item.config.id(),
                        review: data["review_targets"] == true,
                        skip_template_tags: data["skip_template_tags"] == true,
                    })
                    .await?;
                let inputs = json!(["update", item.config.id(), reply["check"]]);
                bind_review(&mut reply, &inputs)?;
                Ok(reply)
            }
            "dependency-plan" | "dependency-apply" => {
                crate::dependency_update::call(self, op, data).await
            }
            "template-plan" | "template-apply" => {
                let _guard = if op == "template-apply" {
                    Some(
                        self.checks
                            .try_acquire()
                            .map_err(|error| Msg("server.deploy.checking").because(error))?,
                    )
                } else {
                    None
                };
                let item = self.deployment(text(&data, "id")?).await?;
                let id = item.config.id();
                let apply = op == "template-apply";
                let image_tag = data
                    .get("image_tag")
                    .map(|v| {
                        let tag = v.as_str().ok_or(Msg("server.recipe_update.invalid_tag"))?;
                        crate::template_tags::validate_tag(tag)?;
                        Ok::<_, anyhow::Error>(tag.to_owned())
                    })
                    .transpose()?;
                let (recipe, revision) = if image_tag.is_some() {
                    // A catalog refresh must not change an image-only plan.
                    (None, item.config.template_hash.clone())
                } else {
                    let entry = crate::recipes::selected(self, &item.config.template).await?;
                    (
                        serde_json::from_value(entry["recipe"].clone())?,
                        text(&entry, "hash")?.to_owned(),
                    )
                };
                let review_expires = data
                    .get("review_expires")
                    .map(|v| {
                        v.as_i64()
                            .filter(|_| !apply)
                            .ok_or(Msg("server.apps.plan_changed"))
                    })
                    .transpose()?;
                let request =
                    crate::template_update::Request {
                        id: id.clone(),
                        recipe,
                        revision,
                        image_tag,
                        review_expires,
                        values: data
                            .get("values")
                            .cloned()
                            .map(serde_json::from_value)
                            .transpose()?
                            .unwrap_or_default(),
                        approval: if apply {
                            Some(serde_json::from_value(data["approval"].clone()).map_err(
                                |error| Msg("server.deploy.confirm_plan").because(error),
                            )?)
                        } else {
                            None
                        },
                    };
                let action = Task::RecipeUpdate {
                    request: Box::new(request),
                };
                if !apply {
                    return self.broker.run(action).await;
                }
                let task = self
                    .tasks
                    .begin(&item.config, "owner", data["request_id"].as_str());
                self.sync_instances.store(true, Ordering::Release);
                let result = self.broker.run(action).await;
                let installed: Deployment = match result {
                    Ok(v) => serde_json::from_value(v)?,
                    Err(e) => {
                        task.failed(&e);
                        return Err(e);
                    }
                };
                self.persist_deploy(&installed).await?;
                let selection_only = installed.runtime.release == item.runtime.release;
                let version = &installed.config.version;
                let message = Text {
                    key: if selection_only {
                        "server.deployment.tag_saved"
                    } else if installed.config.image_tag.is_some() {
                        "server.deployment.image_updated"
                    } else {
                        "server.deployment.template"
                    },
                    args: json!({"id":id,"version":installed.config.image_tag.as_ref().unwrap_or(version)}),
                };
                self.db
                    .record_change_text(
                        "deploy",
                        Some((&id, "owner", "done")),
                        message.clone(),
                        crate::timeline::delta(
                            &crate::timeline::instance(&item),
                            &crate::timeline::instance(&installed),
                        ),
                    )
                    .await?;
                task.completed(message);
                Ok(
                    json!({"id":id,"version":version,"release":installed.runtime.release,
                        "image_tag":installed.config.image_tag,"selection_only":selection_only,
                        "healthy":installed.runtime.running,"http":!selection_only && !installed.config.health.is_empty()}),
                )
            }
            "deploy" if data.get("update_id").is_some() => {
                let item = self.deployment(text(&data, "update_id")?).await?;
                ensure!(
                    item.config.template.is_empty(),
                    crate::language::Msg("server.deploy.template_comparison")
                );
                let check = data["check"].as_str().map(str::to_owned);
                ensure!(
                    !item.config.repo.is_empty() || check.is_some(),
                    crate::language::Msg("server.deploy.check_versions")
                );
                let reviewed_state = crate::runtime::launch_state::confirm(
                    &data,
                    &json!(["update", item.config.id(), check]),
                )?;
                let guarded = data["guard_launch"] == true || check.is_some();
                ensure!(
                    !guarded || check.is_some(),
                    crate::language::Msg("server.deploy.check_project")
                );
                let mut config = item.update_config();
                if config.repo.is_empty() {
                    config.version.clear();
                }
                self.deploy_locked(
                    config,
                    None,
                    check,
                    None,
                    if guarded {
                        DeployOrigin::Guarded(reviewed_state)
                    } else {
                        DeployOrigin::Manual(None, reviewed_state)
                    },
                    data["request_id"].as_str(),
                )
                .await
            }
            "deploy" | "preview" => {
                let mut config: Config = serde_json::from_value(data["config"].clone())?;
                if let Some(old) = self
                    .db
                    .load::<Deployment>(&format!("instance:{}", config.id()))
                    .await?
                {
                    ensure!(
                        data["edit"] == true,
                        crate::language::Msg("server.deploy.exists")
                    );
                    old.edit_publication(&mut config, &data)?;
                    if !old.config.template.is_empty() {
                        crate::recipes::historical(self, &old, &mut config).await?;
                        ensure!(
                            config.image_tag.is_none() || config.image_tag == old.config.image_tag,
                            Msg("server.deploy.template_comparison")
                        );
                        config.image_tag.clone_from(&old.config.image_tag);
                    }
                    if data["keep_compose"] == true {
                        ensure!(
                            !old.config.compose_yaml.is_empty() && config.compose_yaml.is_empty(),
                            crate::language::Msg("server.deploy.compose_updated")
                        );
                        config.compose_yaml = old.config.compose_yaml;
                    }
                    config.edit_variables(old.config.env, &data)?;
                    config.automatic = old.config.automatic;
                } else {
                    ensure!(
                        data["edit"] != true && data.get("expected_config").is_none(),
                        crate::language::Msg("server.deploy.gone")
                    );
                    ensure!(
                        data["keep_compose"] != true,
                        crate::language::Msg("server.deploy.compose_required")
                    );
                    ensure!(
                        data.get("remove_env")
                            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
                        crate::language::Msg("server.deploy.remove_vars")
                    );
                    config.automatic = false;
                }
                config.validate()?;
                crate::code_profiles::check(&config, &data)?;
                if op == "preview" {
                    check_conflicts(&config, &self.deployments().await?)?;
                    let mut reply = self
                        .broker
                        .run(Task::Preview {
                            config: Box::new(config.clone()),
                            create: data["placement"] == true,
                        })
                        .await?;
                    let inputs = json!([
                        "edit",
                        config,
                        reply["hash"],
                        reply["revision"],
                        reply["build_review"]
                    ]);
                    bind_review(&mut reply, &inputs)?;
                    return Ok(reply);
                }
                let checked = if let Some(revision) = data["reviewed_revision"].as_str() {
                    ensure!(
                        data["edit"] == true && !config.repo.is_empty(),
                        crate::language::Msg("server.deploy.git_revision")
                    );
                    Some(crate::versions::git_check(
                        &self.deployment(&config.id()).await?,
                        revision,
                    ))
                } else {
                    None
                };
                let builds = data["reviewed_builds"].as_str();
                let origin = if data["manual_create"] == true {
                    ensure!(
                        data["edit"] == false
                            && data["delegated"] != true
                            && !config.repo.is_empty()
                            && data["placement_revision"]
                                .as_str()
                                .is_some_and(crate::runtime::commit_id),
                        crate::language::Msg("server.deploy.first_commit")
                    );
                    DeployOrigin::ReviewedCreate(builds)
                } else {
                    let inputs = json!([
                        "edit",
                        config,
                        data["preview"],
                        data["reviewed_revision"],
                        data["reviewed_builds"]
                    ]);
                    DeployOrigin::Manual(
                        builds,
                        crate::runtime::launch_state::confirm(&data, &inputs)?,
                    )
                };
                self.deploy_locked(
                    config,
                    data["preview"].as_str().map(str::to_owned),
                    checked,
                    data["placement_revision"].as_str().map(str::to_owned),
                    origin,
                    data["request_id"].as_str(),
                )
                .await
            }
            "remove-instance" => {
                let id = text(&data, "id")?;
                let item = self.deployment(id).await?;
                ensure!(
                    data["confirmation"] == id,
                    crate::language::Msg("server.deploy.confirm_removal")
                );
                let delete_data = data["delete_data"]
                    .as_bool()
                    .ok_or(crate::language::Msg("server.deploy.data"))?;
                let mut others: Vec<_> = self
                    .deployments()
                    .await?
                    .into_iter()
                    .filter(|s| s.config.project == item.config.project && s.config.id() != id)
                    .map(|s| s.config.instance)
                    .collect();
                others.sort_unstable();
                // Changing a proxy port may keep both release and timestamp.
                // Also never turn an approved instance removal into deletion of
                // the entire project because another tab removed a sibling.
                ensure!(
                    data["expected_release"] == item.runtime.release
                        && data["expected_changed"].as_i64() == Some(item.runtime.changed)
                        && data["expected_publish"] == item.config.publish
                        && data["expected_others"] == json!(others)
                        && data["previous_domains"] == json!(item.config.domains),
                    crate::language::Msg("server.deploy.remove_changed")
                );
                self.sync_instances
                    .store(self.broker.enabled(), Ordering::Release);
                let result = self
                    .broker
                    .run(Task::RemoveInstance {
                        id: id.to_owned(),
                        expected: item.fingerprint()?,
                        delete_data,
                    })
                    .await?;
                ensure!(
                    result["ok"] == true,
                    crate::language::Msg("server.deploy.remove_confirmation")
                );
                self.forget_instance(&item).await?;
                self.sync_instances.store(false, Ordering::Release);
                let pending = result["cleanup_pending"] == true;
                let message: Text = if pending {
                    if result["warning_key"] == "server.removal.pending" {
                        Msg("server.removal.pending").into()
                    } else {
                        result["warning"]
                            .as_str()
                            .map_or_else(|| Msg("server.project.review").into(), Text::original)
                    }
                } else if delete_data {
                    Msg("server.project.purged").into()
                } else {
                    Msg("server.project.retained").into()
                };
                self.db
                    .record_change_text(
                        if pending { "error" } else { "project" },
                        Some((id, "owner", if pending { "failed" } else { "done" })),
                        Text {
                            key: "server.project.result",
                            args: json!({"id":id,"message":message}),
                        },
                        crate::timeline::delta(&crate::timeline::instance(&item), &Value::Null),
                    )
                    .await?;
                // The removal has committed. A failed discovery must not invite
                // the owner to send the same destructive command again.
                if self.refresh_services().await.is_err() {
                    let _ = self
                        .db
                        .record_text("error", None, Msg("server.project.refresh"))
                        .await;
                }
                Ok(json!({"removed":true,"id":id,"delete_data":delete_data,
                    "lineage":item.runtime.lineage(),
                    "cleanup_pending":pending,"message":message.to_string(),"presentation":message}))
            }
            "lifecycle" => {
                let id = text(&data, "id")?;
                let action: Change = serde_json::from_value(data["action"].clone())?;
                let item = self.deployment(id).await?;
                if let Some(old) = data["expected_source"].as_str() {
                    ensure!(
                        crate::placement::identity(&item)? == old,
                        crate::language::Msg("server.deploy.stop_cancelled")
                    );
                }
                if action == Change::Remove {
                    ensure!(
                        item.config.instance != "prod" && !item.runtime.running,
                        crate::language::Msg("server.deploy.stopped_child")
                    );
                    ensure!(
                        self.deployments()
                            .await?
                            .iter()
                            .any(|other| other.config.project == item.config.project
                                && other.config.id() != id),
                        crate::language::Msg("server.deploy.only_instance")
                    );
                }
                let description = match action {
                    Change::Start => Msg("server.deployment.start"),
                    Change::Reconcile => Msg("server.deployment.reconcile"),
                    Change::Stop => Msg("server.deployment.stop"),
                    Change::Restart => Msg("server.deployment.restart"),
                    Change::Remove => Msg("server.deployment.remove"),
                    Change::Rollback => Msg("server.deployment.rollback"),
                };
                self.sync_instances
                    .store(self.broker.enabled(), Ordering::Release);
                let result = match self
                    .broker
                    .run(Task::Lifecycle {
                        id: id.to_owned(),
                        action,
                    })
                    .await
                {
                    Ok(value) => value,
                    Err(error) => {
                        crate::trace::Trace::failure("lifecycle", &error);
                        let unknown = error.is::<crate::broker::MissingMutationReply>();
                        let _ = self
                            .db
                            .record_text(
                                "error",
                                Some((id, "owner", if unknown { "unknown" } else { "failed" })),
                                Text {
                                    key: if unknown {
                                        "server.deployment.unknown"
                                    } else {
                                        "server.deployment.failed"
                                    },
                                    args: json!({"id":id,"action":description.presentation()}),
                                },
                            )
                            .await;
                        return Err(error);
                    }
                };
                let mut next = Value::Null;
                let out = if action == Change::Remove {
                    self.forget_instance(&item).await?;
                    self.sync_instances.store(false, Ordering::Release);
                    self.refresh_services().await?;
                    json!({"removed":true,"lineage":item.runtime.lineage()})
                } else {
                    let item: Deployment = serde_json::from_value(result)?;
                    self.persist_deploy(&item).await?;
                    next = crate::timeline::instance(&item);
                    item.exposed()
                };
                let version = out["version"].as_str().unwrap_or(&item.config.version);
                self.db
                    .record_change_text(
                        "project",
                        Some((id, "owner", "done")),
                        Text{key:"server.deployment.done",args:json!({"id":id,"action":description.presentation(),"version":version})},
                        crate::timeline::delta(&crate::timeline::instance(&item), &next),
                    )
                    .await?;
                Ok(out)
            }
            "save-rule" => {
                let project = text(&data, "project")?.to_string();
                let rule: Rule = serde_json::from_value(data["rule"].clone())?;
                rule.validate()?;
                let all = self.deployments().await?;
                let git = all
                    .iter()
                    .filter(|d| d.config.project == project && !d.config.repo.is_empty());
                ensure!(
                    git.clone().next().is_some(),
                    crate::language::Msg("server.deploy.git_project")
                );
                if rule.mode == "existing" {
                    ensure!(
                        rule.watch
                            .iter()
                            .all(|name| git.clone().any(|d| &d.config.instance == name)),
                        crate::language::Msg("server.deploy.git_instance")
                    );
                }
                let key = format!("hook:{project}");
                let old = self.db.load::<Hook>(&key).await?;
                let rotate = old.is_none() || data["rotate"] == true;
                let hook = match old {
                    Some(old) if !rotate => Hook { rule, ..old },
                    _ => Hook {
                        project,
                        rule,
                        id: random_token(18),
                        key: random_token(32),
                    },
                };
                self.db.save(&key, &hook).await?;
                self.db
                    .record_text("project", None, Msg("server.deployment.rule"))
                    .await?;
                Ok(json!({"id":hook.id,"secret":rotate.then_some(hook.key)}))
            }
            _ => bail!(crate::language::Msg("server.deploy.action")),
        }
    }

    async fn push_locked(
        &self,
        hook: &Hook,
        git_branch: &str,
        source: &str,
        ssh_source: Option<&str>,
        revision: &str,
    ) -> Result<Value> {
        let r = &hook.rule;
        ensure!(
            branch(git_branch),
            crate::language::Msg("server.deploy.branch_name")
        );
        if r.mode == "off" || r.mode == "selected" && !r.branches.iter().any(|b| b == git_branch) {
            return Ok(json!({"updated":0}));
        }
        let all = self.deployments().await?;
        // Reserve names and the creation quota across the project, even when
        // some manual instances use other repositories or local files.
        let project = all.iter().filter(|d| d.config.project == hook.project);
        let sources = project
            .clone()
            .filter(|d| {
                !d.config.repo.is_empty()
                    && git_queue::fingerprint(&d.config.repo)
                        .is_ok_and(|hash| hash == source || ssh_source == Some(&hash))
            })
            .collect::<Vec<_>>();
        ensure!(
            !sources.is_empty(),
            crate::language::Msg("server.deploy.wrong_repo")
        );
        let matches = sources
            .iter()
            .copied()
            .filter(|d| d.config.branch == git_branch)
            .collect::<Vec<_>>();
        let mut updated = 0;
        if !matches.is_empty() {
            if self.broker.enabled() {
                self.refresh_services().await?;
            }
            for d in matches {
                if !d.runtime.running
                    || d.runtime.revision == revision
                    || !(r.watch.contains(&d.config.instance)
                        || (r.mode != "existing" && d.config.automatic))
                {
                    continue;
                }
                // A service may have been stopped outside Arivo since deployment.
                if !d.targets_running(&self.services.all.read().await) {
                    continue;
                }
                let check = crate::versions::git_check(d, revision);
                self.deploy_locked(
                    d.update_config(),
                    None,
                    Some(check),
                    None,
                    DeployOrigin::Push(&d.config.id()),
                    None,
                )
                .await?;
                updated += 1;
            }
        } else if r.mode != "existing"
            && project.clone().filter(|d| d.config.automatic).count() < r.max
        {
            let base = sources
                .iter()
                .find(|d| d.config.instance == "prod")
                .unwrap_or(&sources[0]);
            let mut config = base.config.clone();
            config.instance = git_branch
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .take(32)
                .collect();
            ensure!(
                slug(&config.instance)
                    && !project
                        .clone()
                        .any(|d| d.config.instance == config.instance),
                crate::language::Msg("server.deploy.conflict")
            );
            config.automatic = true;
            config.version.clear();
            config.env.clear();
            config.domains.clear();
            config.redirect_aliases = false;
            config.bind = 0;
            config.publish = 0;
            config.ports.clear();
            config.direct_public = false;
            config.branch = git_branch.into();
            if (config.method == Method::Systemd || config.direct) && config.port > 0 {
                let port = (18080..30000)
                    .find(|p| {
                        !all.iter()
                            .any(|x| x.config.sockets().any(|s| s == (Protocol::Tcp, *p)))
                            && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok()
                    })
                    .ok_or(Msg("server.deploy.no_port"))?;
                if config.method == Method::Systemd {
                    config.port = port;
                } else {
                    config.bind = port;
                }
            }
            if !r.pattern.is_empty() && config.port > 0 {
                config.domains.push(
                    r.pattern
                        .replace("{project}", &config.project)
                        .replace("{instance}", &config.instance),
                );
            }
            self.deploy_locked(
                config,
                None,
                None,
                Some(revision.into()),
                DeployOrigin::Push(&base.config.id()),
                None,
            )
            .await?;
            updated = 1;
        }
        Ok(json!({"updated":updated}))
    }
}

const SIGNATURE_HEADERS: [&str; 9] = [
    "x-github-delivery",
    "x-gitlab-event-uuid",
    "x-gitlab-webhook-uuid",
    "x-gitea-delivery",
    "x-forgejo-delivery",
    "x-github-event",
    "x-hub-signature-256",
    "x-gitlab-event",
    "x-gitlab-token",
];
pub fn forward_push(key: &str, headers: &axum::http::HeaderMap, bytes: &[u8]) -> Value {
    use base64::Engine;
    let mut selected = serde_json::Map::new();
    for k in SIGNATURE_HEADERS {
        if let Some(value) = headers.get(k).and_then(|v| v.to_str().ok()) {
            selected.insert(k.into(), json!(value));
        }
    }
    json!({"key":key,"body":base64::engine::general_purpose::STANDARD.encode(bytes),"headers":selected})
}

impl Node {
    pub async fn forwarded_push(&self, data: &Value) -> Result<Value> {
        use base64::Engine;
        let mut headers = axum::http::HeaderMap::new();
        for k in SIGNATURE_HEADERS {
            if let Some(v) = data["headers"][k].as_str() {
                headers.insert(k, v.parse()?);
            }
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(text(data, "body")?)?;
        self.webhook(text(data, "key")?, &headers, &bytes).await
    }
}
/// A Git push is an authenticated hint. Deploy only the branch and repository
/// already configured by the owner; never run commands taken from the payload.
fn verify_push(
    hook: &Hook,
    headers: &axum::http::HeaderMap,
    body: &[u8],
) -> Result<(String, String, String, Option<String>)> {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let header = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
    };
    let github = header("x-github-event") == "push";
    if github {
        let bytes = header("x-hub-signature-256")
            .strip_prefix("sha256=")
            .ok_or(crate::language::Msg("server.deploy.signature"))?;
        let mut signer = Hmac::<Sha256>::new_from_slice(hook.key.as_bytes())?;
        signer.update(body);
        signer.verify_slice(&data_encoding::HEXLOWER.decode(bytes.as_bytes())?)?;
    } else {
        ensure!(
            header("x-gitlab-event") == "Push Hook"
                && crate::util::secure_eq(header("x-gitlab-token"), &hook.key),
            crate::language::Msg("server.deploy.denied")
        );
    }
    let payload: Value = serde_json::from_slice(body)?;
    let (repo, ssh, project) = if github {
        let r = &payload["repository"];
        (
            text(r, "clone_url")?,
            r["ssh_url"].as_str(),
            r["full_name"].as_str(),
        )
    } else {
        let r = &payload["project"];
        (
            text(r, "git_http_url")?,
            r["git_ssh_url"].as_str(),
            r["path_with_namespace"].as_str(),
        )
    };
    let name = text(&payload, "ref")?
        .strip_prefix("refs/heads/")
        .ok_or(crate::language::Msg("server.deploy.not_branch"))?;
    let revision = text(&payload, "after")?;
    ensure!(
        matches!(revision.len(), 40 | 64)
            && revision.bytes().all(|b| b.is_ascii_hexdigit())
            && !revision.bytes().all(|v| v == b'0')
            && branch(name),
        crate::language::Msg("server.deploy.commit")
    );
    Ok((
        name.into(),
        repo.into(),
        revision.into(),
        git_queue::ssh_alias(repo, ssh, project),
    ))
}

#[path = "git_queue.rs"]
mod git_queue;

#[cfg(test)]
mod tests {
    use super::*;
    fn config(instance: &str, method: &str, source: &str) -> Config {
        serde_json::from_value(json!({"project":"api","instance":instance,"method":method,"source":source,
            "service":"web","repo":"https://example.org/team/project.git","branch":"dev","start":"./run","port":8080})).unwrap()
    }
    #[tokio::test]
    async fn stored_build_evidence_is_separate_from_localized_text_and_survives_reopen()
    -> Result<()> {
        use crate::{broker::download::OVERLAY_ERROR, store::Store};
        let d = tempfile::tempdir()?;
        let path = d.path().join("db");
        let node = Node::new(Store::open(&path)?, d.path().into(), None);
        for (error, log, unknown) in [
            (
                crate::problem::restore("Build fehlgeschlagen", "build_log"),
                true,
                false,
            ),
            (anyhow::Error::msg(OVERLAY_ERROR), true, false),
            (
                crate::language::Msg("server.build.overlay").into(),
                false,
                false,
            ),
            (
                crate::problem::restore(OVERLAY_ERROR, "task_pending"),
                false,
                false,
            ),
            (
                anyhow::Error::msg("untrusted сборка OverlayFS"),
                false,
                false,
            ),
            (
                anyhow::Error::new(crate::broker::MissingMutationReply),
                false,
                true,
            ),
        ] {
            crate::language::resolve("panel", "ru")
                .scope(node.record_failed_deploy("site:prod", "owner", &error))
                .await?;
            let events = node.db.events(None, 1).await?;
            let row = &events[0];
            assert_eq!(row["build_log"], log);
            assert_eq!(row["kind"], "error");
            assert_eq!(row["target"], "site:prod");
            assert_eq!(row["outcome"], if unknown { "unknown" } else { "failed" });
            assert_eq!(
                row["presentation"]["key"],
                if unknown {
                    "deploy.verify_result"
                } else {
                    "deploy.failed"
                }
            );
            assert_eq!(row["presentation"]["args"], json!({"instance":"site:prod"}));
            assert!(row["message"].as_str().unwrap().starts_with("site:prod · "));
            assert!(!row.to_string().contains("untrusted"));
        }
        drop(node);
        let node = Node::new(Store::open(&path)?, d.path().into(), None);
        let timeline = crate::timeline::query(&node, json!({"kind":"error"})).await?;
        let rows = node.db.events(Some("error".into()), 20).await?;
        assert_eq!(rows.len(), 6);
        for (i, row) in rows.iter().enumerate() {
            let event = &timeline["items"][i];
            for key in [
                "id",
                "target",
                "message",
                "presentation",
                "build_log",
                "outcome",
            ] {
                assert_eq!(event[key], row[key]);
            }
        }
        let row = crate::store::with_event_text(
            json!({"kind":"error"}),
            Some(json!({"build_log":"true","private":"hidden"}).to_string()),
        );
        assert_eq!(row["build_log"], false);
        assert!(row.get("private").is_none());
        Ok(())
    }

    #[test]
    fn public_validation_keeps_the_key_and_excludes_private_input() {
        let error = check_repo("private URL with spaces").unwrap_err();
        let label = crate::problem::presentation(&error).unwrap();
        assert_eq!(label.key, "server.deploy.git_link");
        for tag in ["en", "ru", "de"] {
            let text = label.render(crate::language::resolve("panel", tag));
            assert!(!text.contains("private URL") && !text.contains("server.deploy."));
        }
        let mut cfg = config("app", "docker", "image:1");
        assert_eq!(
            crate::problem::presentation(
                &cfg.edit_variables(BTreeMap::new(), &json!({"remove_env":["x",5]}))
                    .unwrap_err()
            )
            .unwrap()
            .key,
            "server.deploy.removed"
        );
    }

    #[test]
    fn log_edits_preserve_legacy_fingerprints_and_need_a_current_review() -> Result<()> {
        let mut item = Deployment {
            config: config("prod", "docker", "Dockerfile"),
            runtime: Runtime::default(),
        };
        let old = digest(
            json!([
                item.config.id(),
                item.runtime.release,
                item.config.method,
                item.config.direct,
                item.config.publication()
            ])
            .to_string(),
        );
        assert_eq!(old, item.config_version());
        let mut desired = item.config.clone();
        let proposal = crate::containers::logs::Rotation {
            size_mib: 9,
            files: 4,
        };
        desired.log_rotation = Some(proposal);
        let mut data = json!({"config":desired});
        assert!(item.edit_publication(&mut desired, &data).is_err());
        data["expected_config"] = json!(old);
        item.edit_publication(&mut desired, &data)?;
        let mut legacy = item.config.clone();
        item.config = desired;
        assert_ne!(old, item.config_version());
        item.edit_publication(&mut legacy, &json!({"config":{}}))?;
        assert!(legacy.log_rotation == Some(proposal));
        assert!(item.edit_publication(&mut legacy, &data).is_err());
        Ok(())
    }

    #[test]
    fn inline_file_is_private_self_contained_and_validated() -> Result<()> {
        let mut cfg = config("prod", "compose", "compose.yaml");
        cfg.compose_yaml="services:\n  web:\n    image: nginx:alpine\n    environment:\n      MARKER: sample-private-value\n".into();
        assert!(cfg.validate().is_err());
        cfg.repo.clear();
        cfg.validate()?;
        let bytes = cfg.compose_yaml.as_bytes();
        let preview = crate::compose::preview(bytes, &cfg)?;
        assert_eq!(preview["hash"], digest(bytes));
        assert!(!preview.to_string().contains("sample-private-value"));
        let item = Deployment {
            config: cfg.clone(),
            runtime: Default::default(),
        };
        assert_eq!(crate::runtime::compose_source(&item)?, bytes);
        assert_eq!(item.exposed()["inline_compose"], true);
        assert!(!item.exposed().to_string().contains("sample-private-value"));
        assert!(item.exposed().get("compose_yaml").is_none());
        cfg.compose_yaml = "services:\n  web:\n    build: .\n".into();
        assert!(
            crate::compose::preview(cfg.compose_yaml.as_bytes(), &cfg)
                .unwrap_err()
                .to_string()
                .contains("build folder")
        );
        cfg.compose_yaml = "a".repeat(256 * 1024 + 1);
        assert!(cfg.validate().is_err());
        Ok(())
    }

    #[test]
    fn legacy_apps_remain_private_and_host_ports_conflict_across_methods() -> Result<()> {
        let mut web = config("prod", "compose", "compose.yaml");
        assert_eq!(web.publish, 0);
        web.publish = 8080;
        web.validate()?; // Container port 8080 is separate from the host.
        let mut other = config("test", "docker", "Dockerfile");
        let all = [Deployment {
            config: web.clone(),
            runtime: Default::default(),
        }];
        check_conflicts(&web, &all)?;
        check_conflicts(&other, &all)?;
        other.bind = 8080;
        assert!(check_conflicts(&other, &all).is_err());
        other.publish = 8080;
        assert!(other.validate().is_err());
        other.bind = 0;
        assert!(check_conflicts(&other, &all).is_err());
        other.method = Method::Systemd;
        assert!(other.validate().is_err());
        other.publish = 0;
        assert!(check_conflicts(&other, &all).is_err());
        web.publish = 443;
        assert!(web.validate().is_err());
        web.publish = 18080;
        web.port = 0;
        assert!(web.validate().is_err());
        Ok(())
    }

    #[test]
    fn variable_edits_merge_by_name_and_reject_ambiguous_deletion() -> Result<()> {
        let saved = BTreeMap::from([
            ("A".into(), "hidden".into()),
            ("B".into(), "old".into()),
            ("C".into(), "stale".into()),
        ]);
        let mut draft = config("prod", "docker", "Dockerfile");
        draft.env = BTreeMap::from([("B".into(), "new".into()), ("D".into(), "extra".into())]);
        let mut updated = draft.clone();
        updated.edit_variables(saved.clone(), &json!({"merge_env":true,"remove_env":["C"]}))?;
        assert_eq!(
            updated.env,
            BTreeMap::from([
                ("A".into(), "hidden".into()),
                ("B".into(), "new".into()),
                ("D".into(), "extra".into())
            ])
        );
        for invalid in [
            json!({"merge_env":true,"remove_env":["B"]}),
            json!({"merge_env":true,"remove_env":["C","C"]}),
            json!({"merge_env":true,"remove_env":["missing"]}),
            json!({"merge_env":true,"replace_env":true}),
            json!({"remove_env":["C"]}),
            json!({"remove_env":"C"}),
        ] {
            assert!(
                draft
                    .clone()
                    .edit_variables(saved.clone(), &invalid)
                    .is_err()
            );
        }
        let mut old = draft.clone();
        old.edit_variables(saved.clone(), &json!({}))?;
        assert_eq!(old.env, saved);
        draft.edit_variables(saved, &json!({"replace_env":true}))?;
        assert_eq!(draft.env.len(), 2);
        Ok(())
    }
    #[test]
    fn same_branch_can_have_three_independent_launch_methods() {
        let mut items = vec![];
        for (i, m, s) in [
            ("prod", "compose", "compose.yaml"),
            ("test", "docker", "Dockerfile"),
            ("experimental", "systemd", "app"),
        ] {
            let c = config(i, m, s);
            c.validate().unwrap();
            assert!(check_conflicts(&c, &items).is_ok());
            items.push(Deployment {
                config: c,
                runtime: Default::default(),
            });
        }
        let ids: BTreeSet<_> = items.iter().map(|d| d.config.runtime()).collect();
        assert_eq!(ids.len(), 3);
        assert!(items.iter().all(|d| d.config.branch == "dev"));
        items[2].config.domains.push("dev.example.org".into());
        let mut same = items[0].config.clone();
        same.domains = items[2].config.domains.clone();
        assert!(check_conflicts(&same, &items).is_err());
    }
    #[test]
    fn api_redacts_secrets_and_rejects_bad_paths_and_refs() {
        let mut c = config("prod", "compose", "compose.yaml");
        let value = random_token(20);
        c.env.insert("API_KEY".into(), value.clone());
        let exposed = Deployment {
            config: c.clone(),
            runtime: Default::default(),
        }
        .exposed();
        assert_eq!(exposed["variables"], json!(["API_KEY"]));
        assert!(!exposed.to_string().contains(&value));
        for s in ["../compose.yaml", "t/../../file", "/tmp/x", "-bad"] {
            c.source = s.into();
            assert!(c.validate().is_err())
        }
        for b in ["", "-x", "..", "dev/./x", "a..b", "a b", "a:", "refs//a"] {
            assert!(!branch(b))
        }
        assert!(branch("feature/my-branch"));
        for url in [
            "http://example.org/p",
            "https://name:password@example.org/p",
            "https://example.org/p?token=x",
            "file:///tmp/test",
        ] {
            assert!(check_repo(url).is_err())
        }
    }
    #[test]
    fn zero_new_instances_is_valid_without_enabling_all_branches() {
        let mut rule = Rule {
            mode: "selected".into(),
            max: 0,
            branches: vec!["dev".into()],
            watch: vec!["test".into()],
            pattern: String::new(),
        };
        assert!(rule.validate().is_ok());
        rule.max = 21;
        assert!(rule.validate().is_err());
        rule.max = 0;
        rule.pattern = "api.example.org".into();
        assert!(rule.validate().is_err());
        rule.pattern = "{project}-{instance}.example.org".into();
        assert!(rule.validate().is_ok());
    }
}
#[cfg(test)]
#[path = "../tests/cases/git_push.rs"]
mod push_tests;

#[cfg(test)]
#[path = "../tests/cases/recovery.rs"]
mod recovery;
