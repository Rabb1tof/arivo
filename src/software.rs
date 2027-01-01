//! Local package metadata and running components. No packages are installed or
//! refreshed, and no scripts or commands from the UI are executed.
use crate::language::{Labels, Msg, Text};
use crate::{
    broker::{output, program},
    now,
    util::field,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default, Serialize, Deserialize)]
pub struct Scan {
    os: String,
    kernel: String,
    arch: String,
    manager: String,
    packages: Vec<(String, String, String)>,
    candidates: BTreeMap<String, (String, String)>,
    runtime: BTreeMap<String, String>,
    containers: Vec<(String, String)>,
    warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    warning_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_available: Option<bool>,
    metadata: i64,
    reboot: bool,
    checked: i64,
}

// Old hubs only recognize this precise warning in the scan payload.
// Keep it on that wire. New hubs use the explicit availability flag.
const LEGACY_CACHE: &str = "Недоступен кэш обновлений пакетного менеджера";
impl Scan {
    fn warn(&mut self, label: Msg) {
        self.warnings.push(label.english());
        self.warning_keys.push(label.0.into());
    }
}

async fn read(file: &str, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(
        output(program(file).args(args), 30, 4 * 1024 * 1024).await?,
    )?)
}

fn packages(source: &str, deb: bool) -> Vec<(String, String, String)> {
    source
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            if deb && !parts.next()?.ends_with("i ") {
                return None;
            }
            let (name, version, arch) = (parts.next()?, parts.next()?, parts.next()?);
            if name.is_empty() || name.len() > 180 || version.len() > 180 || arch.len() > 32 {
                return None;
            }
            Some((name.into(), version.into(), arch.into()))
        })
        .collect()
}
fn candidates(source: &str, deb: bool) -> BTreeMap<String, (String, String)> {
    let mut result = BTreeMap::new();
    for line in source.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        if deb {
            let Some((package, repo)) = name.split_once('/') else {
                continue;
            };
            let (Some(version), Some(arch)) = (fields.next(), fields.next()) else {
                continue;
            };
            result.insert(
                format!("{package}:{arch}"),
                (version.to_owned(), repo.to_owned()),
            );
        } else if let (Some(version), Some(arch), Some(repo)) =
            (fields.next(), fields.next(), fields.next())
        {
            result.insert(
                format!("{name}:{arch}"),
                (version.to_owned(), repo.to_owned()),
            );
        }
    }
    result
}

fn modified(folder: &str) -> i64 {
    std::fs::read_dir(folder)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            if !meta.is_file() || meta.len() == 0 {
                return None;
            }
            Some(
                meta.modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_secs() as i64,
            )
        })
        .max()
        .unwrap_or_default()
}

pub async fn scan(system: bool) -> Result<Scan> {
    let mut report = Scan {
        os: std::fs::read_to_string("/etc/os-release")
            .unwrap_or_default()
            .lines()
            .find_map(|s| s.strip_prefix("PRETTY_NAME="))
            .unwrap_or("Linux")
            .trim_matches('"')
            .to_owned(),
        kernel: std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .into(),
        arch: std::env::consts::ARCH.into(),
        checked: now(),
        reboot: Path::new("/run/reboot-required").exists(),
        ..Scan::default()
    };
    let deb = Path::new("/usr/bin/dpkg-query").is_file();
    if deb || Path::new("/usr/bin/rpm").is_file() {
        let (tool, args, updates, opts): (&str, &[&str], &str, &[&str]) = if deb {
            report.manager = "APT".into();
            report.metadata = modified("/var/lib/apt/lists");
            (
                "/usr/bin/dpkg-query",
                &[
                    "-W",
                    r"-f=${db:Status-Abbrev}\t${Package}\t${Version}\t${Architecture}\n",
                ],
                "/usr/bin/apt",
                &["-o", "Debug::NoLocking=true", "list", "--upgradable"],
            )
        } else {
            report.manager = "DNF".into();
            (
                "/usr/bin/rpm",
                &["-qa", "--qf", r"%{NAME}\t%{EVR}\t%{ARCH}\n"],
                "/usr/bin/dnf",
                &[
                    "--cacheonly",
                    "--quiet",
                    "repoquery",
                    "--upgrades",
                    "--qf",
                    "%{name} %{evr} %{arch} %{repoid}",
                ],
            )
        };
        match read(tool, args).await {
            Ok(rows) => {
                if deb
                    && rows.lines().any(|line| {
                        matches!(
                            line.as_bytes(),
                            [_, b'U' | b'F' | b'H' | b't' | b'W', ..] | [_, _, b'R', ..]
                        )
                    })
                {
                    report.warn(Msg("server.inventory.pending"));
                }
                report.packages = packages(&rows, deb);
            }
            Err(_) => report.warn(Msg("server.inventory.installed")),
        }
        match read(updates, opts).await {
            Ok(raw) => {
                report.cache_available = Some(true);
                report.candidates = candidates(&raw, deb);
            }
            Err(_) => {
                report.cache_available = Some(false);
                report.warnings.push(LEGACY_CACHE.into());
                report.warning_keys.push("server.inventory.cache".into());
            }
        }
        if report.metadata == 0 || report.checked - report.metadata > 3 * 86400 {
            report.warn(Msg("server.inventory.age"));
        }
    } else {
        report.warn(Msg("server.inventory.manager"));
    }
    for (name, file, args) in [
        ("systemd", "/usr/bin/systemctl", &["--version"][..]),
        (
            "Docker Engine",
            "/usr/bin/docker",
            &["version", "--format", "{{.Server.Version}}"],
        ),
        (
            "Docker Compose",
            "/usr/bin/docker",
            &["compose", "version", "--short"],
        ),
        ("Docker Buildx", "/usr/bin/docker", &["buildx", "version"]),
        ("Caddy", "/usr/local/lib/arivo/caddy", &["version"]),
        ("Traefik", "/usr/local/lib/arivo/traefik", &["version"]),
    ] {
        if !Path::new(file).is_file() || (!system && file.ends_with("/docker")) {
            continue;
        }
        let value = read(file, args)
            .await
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(180)
            .collect();
        report.runtime.insert(name.to_owned(), value);
    }
    if system && Path::new("/usr/bin/docker").is_file() {
        if let Ok(rows) = read(
            "/usr/bin/docker",
            &[
                "ps",
                "-a",
                "--no-trunc",
                "--format",
                "{{.Names}}\t{{.Image}}",
            ],
        )
        .await
        {
            report.containers = rows
                .lines()
                .take(1024)
                .filter_map(|r| r.split_once('\t'))
                .filter(|(name, image)| name.len() <= 150 && image.len() <= 240)
                .map(|(n, i)| (n.to_owned(), i.to_owned()))
                .collect()
        } else {
            report.warn(Msg("server.inventory.containers"));
        }
    }
    if report.packages.len() > 8000 || serde_json::to_vec(&report)?.len() > 850_000 {
        report.warn(Msg("server.inventory.limit"));
        report.packages.truncate(8000);
        while serde_json::to_vec(&report)?.len() > 850_000 {
            let n = report.packages.len();
            if n == 0 {
                break;
            }
            report.packages.truncate(n * 3 / 4);
            let keys: BTreeSet<_> = report
                .packages
                .iter()
                .map(|(name, _, arch)| format!("{name}:{arch}"))
                .collect();
            report.candidates.retain(|key, _| keys.contains(key));
        }
    }
    Ok(report)
}

// Keep the same repository identity for update reminders and SQL volume
// checks. Only Docker Hub's implicit registry and library namespace expand.
pub(crate) fn canonical_repository(image: &str) -> String {
    let repo = crate::template_update::repository(image.trim());
    match repo.split_once('/') {
        None => format!("docker.io/library/{repo}"),
        Some(("docker.io" | "index.docker.io", path)) if !path.contains('/') => {
            format!("docker.io/library/{path}")
        }
        Some(("index.docker.io", path)) => format!("docker.io/{path}"),
        Some((host, _)) if host != "localhost" && !host.contains(['.', ':']) => {
            format!("docker.io/{repo}")
        }
        _ => repo.to_owned(),
    }
}

// A former built-in recipe may be available only to the executor. Even
// without an explicit tag, its version cannot identify the running app.
// Older agents lack image metadata altogether and keep their original view.
pub(crate) fn template_app_version(app: &Value, supports_tags: bool) -> Option<&str> {
    let meta = &app["template_images"];
    let frozen = supports_tags
        && meta.is_null()
        && !matches!(field(app, "template"), "" | "plainstats")
        && !field(app, "template_hash").is_empty()
        && !field(&app["runtime"], "release").is_empty();
    if !frozen && meta["enabled"] != true && !app["image_tag"].is_string() {
        return None;
    }
    let version = field(meta, "app_version");
    if version.len() > 90 || version.chars().any(char::is_control) {
        return Some("");
    }
    Some(version.trim())
}

pub(crate) fn app_version(app: &Value, supports_tags: bool) -> &str {
    template_app_version(app, supports_tags).unwrap_or_else(|| field(app, "version"))
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Component {
    pub kind: String,
    pub name: String,
    pub version: String,
    /// App versions (including unknown) are independent of the recipe.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub independent_app_version: bool,
    pub source: String,
    pub arch: String,
    pub service: String,
    pub project: String,
    pub managed: bool,
    pub available: String,
    pub status: String,
    pub detail: String,
    pub important: bool,
    pub restart: bool,
    pub link: String,
    pub major: String,
    pub next_tag: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub template_image_tags: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tags_incomplete: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub digest_incomplete: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub image_offer_service: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub image_offer_current: String,
    /// Separate verification time for rows not refreshed by this inventory scan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub deployment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_revision: Option<u64>,
    #[serde(skip_serializing_if = "Labels::is_empty")]
    pub labels: Labels,
}
impl Component {
    pub(crate) fn set_app_version(&mut self, version: &str) {
        version.clone_into(&mut self.version);
        self.independent_app_version = self.kind == "app";
        match self.status.as_str() {
            "observed" if version.is_empty() => self.status = "unknown".into(),
            "unknown" if !version.is_empty() && self.checked != Some(0) => {
                self.status = "observed".into()
            }
            _ => {}
        }
    }

    pub fn describe(&mut self, message: impl Into<Text>) {
        self.detail = self.labels.set("detail", message);
    }

    pub fn additional(&mut self, message: Msg) {
        if self.detail.is_empty() {
            self.describe(message);
            return;
        }
        self.describe(Text{key:"server.detail.also",args:json!({"first":self.labels.read("detail",&self.detail),"second":message.presentation()})});
    }

    pub fn value(&self, field: &str, original: &str) -> Text {
        self.labels
            .get(field)
            .unwrap_or_else(|| Text::literal(original))
    }

    // Names and offered versions participate in v1 keys and reminders.
    // Present a copy and leave the values used to select an action intact.
    pub fn display(&self, view: &mut Value) {
        for (field, raw) in [
            ("name", &self.name),
            ("version", &self.version),
            ("source", &self.source),
            ("available", &self.available),
            ("detail", &self.detail),
        ] {
            if raw.is_empty() {
                continue;
            }
            if let Some(text) = self
                .labels
                .get(field)
                .or_else(|| (field == "detail").then(|| Text::original(raw)))
            {
                view["display"][field] = json!(text.to_string());
                view["labels"][field] = json!(text);
            }
        }
    }

    pub fn new(kind: &str, name: &str, version: &str, source: &str) -> Self {
        Self {
            kind: kind.into(),
            name: name.into(),
            version: version.into(),
            source: source.into(),
            status: if version.is_empty() {
                "unknown"
            } else {
                "observed"
            }
            .into(),
            ..Self::default()
        }
    }
    pub fn key(&self) -> String {
        let base = format!("{}:{}:{}:{}", self.kind, self.name, self.arch, self.project);
        // The signed legacy and network catalogs can share a display
        // label. A reminder must target exactly the reviewed revision.
        if self.kind == "catalog"
            && let Some(revision) = self.catalog_revision
        {
            return format!("{base}#{revision}");
        }
        if self.kind != "image" {
            return base;
        }
        // Unversioned keys from earlier releases do not prove which registry
        // was checked. The service and repository survive a normal redeploy.
        let canonical = canonical_repository(&self.source);
        let source = crate::util::digest(format!("{}\n{canonical}", self.service));
        format!("{base}:{source}")
    }
    pub fn candidate(&mut self, version: &str) {
        self.available = version.into();
        self.status = "available".into();
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Inventory {
    pub checked: i64,
    pub metadata: i64,
    pub apps_checked: i64,
    pub manager: String,
    pub node: String,
    pub arch: String,
    pub os: String,
    pub reboot: bool,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warning_keys: Vec<String>,
    #[serde(deserialize_with = "read_rows")]
    pub rows: Vec<Component>,
}

// An offline snapshot has no project response to reconcile against. Only
// a tagged image row is evidence of this workflow on an older snapshot.
fn read_rows<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<Component>, D::Error> {
    let mut rows = Vec::<Component>::deserialize(input)?;
    let tagged = rows
        .iter()
        .filter(|r| r.kind == "image" && r.template_image_tags)
        .map(|r| r.project.clone())
        .collect::<BTreeSet<_>>();
    if tagged.is_empty() {
        return Ok(rows);
    }
    let mut links = BTreeSet::new();
    for row in &mut rows {
        if row.kind == "app"
            && !row.independent_app_version
            && !row.version.is_empty()
            && tagged.contains(&row.project)
        {
            links.insert(row.key());
            row.set_app_version("");
        }
    }
    for row in &mut rows {
        if row.kind == "service" && links.contains(&row.link) {
            row.set_app_version("");
        }
    }
    Ok(rows)
}

impl Inventory {
    pub fn warn(&mut self, label: Msg) {
        self.warning_keys.resize(self.warnings.len(), String::new());
        self.warnings.push(label.english());
        self.warning_keys.push(label.0.into());
    }

    pub fn displayed_warnings(&self) -> Vec<String> {
        self.warnings
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                self.warning_keys
                    .get(i)
                    .filter(|k| k.starts_with("server.inventory."))
                    .and_then(|key| Msg::known(key))
                    .map_or_else(|| raw.clone(), |label| label.to_string())
            })
            .collect()
    }

    pub fn build(server: &Value, scan: Scan, services: &Value, apps: &Value) -> Result<Self> {
        let available = scan
            .cache_available
            .unwrap_or_else(|| !scan.warnings.iter().any(|w| w == LEGACY_CACHE));
        let mut warnings = scan.warnings;
        let warning_keys = warnings
            .iter_mut()
            .enumerate()
            .map(|(i, raw)| {
                scan.warning_keys
                    .get(i)
                    .filter(|key| key.starts_with("server.inventory."))
                    .and_then(|key| Msg::known(key))
                    .map(|msg| {
                        *raw = msg.english();
                        msg.0.to_owned()
                    })
                    .unwrap_or_default()
            })
            .collect();
        let mut inv = Self {
            checked: scan.checked,
            metadata: scan.metadata,
            manager: scan.manager.clone(),
            node: field(server, "id").into(),
            arch: scan.arch,
            os: scan.os,
            reboot: scan.reboot,
            warnings,
            warning_keys,
            ..Self::default()
        };
        // Keep these original names byte-for-byte for stored keys. They are
        // assigned only to known built-ins, never inferred from a project name.
        let mut panel = Component::new(
            "panel",
            if server["local"] == true {
                "Arivo"
            } else {
                "Агент Arivo"
            },
            field(server, "version"),
            "Arivo",
        );
        if server["local"] != true {
            panel.labels.set("name", Msg("server.versions.agent"));
        }
        panel.managed = true;
        inv.rows.push(panel);
        for (name, version, source, key) in [
            (
                "Операционная система",
                inv.os.as_str(),
                "/etc/os-release",
                "server.versions.system",
            ),
            (
                "Запущенное ядро",
                scan.kernel.as_str(),
                "Linux",
                "server.versions.kernel",
            ),
        ] {
            let mut item = Component::new("system", name, version, source);
            item.labels.set("name", Msg(key));
            inv.rows.push(item);
        }
        for (name, version) in scan.runtime {
            let mut item = Component::new("runtime", &name, &version, "");
            item.source = item.labels.set("source", Msg("server.versions.runtime"));
            item.managed = matches!(name.as_str(), "Caddy" | "Traefik");
            inv.rows.push(item);
        }
        let items = services["items"].as_array().cloned().unwrap_or_default();
        let mut linked = BTreeMap::new();
        for service in &items {
            let id = field(service, "id");
            if let Some(unit) = id.strip_prefix("systemd:") {
                let name = unit.trim_end_matches(".service");
                let mut row = Component::new("service", name, "", "systemd");
                row.service = id.into();
                row.managed = service["managed_by"].is_string();
                row.project = field(service, "managed_by").into();
                linked.insert(name.to_owned(), id.to_owned());
                inv.rows.push(row);
            }
        }
        for (name, image) in scan.containers {
            let mut item = Component::new("container", &name, &image, "Docker");
            let id = format!("docker:{name}");
            item.service = id.clone();
            if let Some(service) = items.iter().find(|r| r["id"] == id) {
                item.project = field(service, "managed_by").into();
                item.managed = !item.project.is_empty();
            }
            if image.contains('@') {
                item.status = "pinned".into()
            }
            inv.rows.push(item);
        }
        for app in apps
            .as_array()
            .ok_or(crate::language::Msg("server.automation.apps"))?
        {
            let id = field(app, "id");
            let version = template_app_version(app, server["template_image_tags"] == true);
            let mut row = Component::new(
                "app",
                id,
                version.unwrap_or_else(|| field(app, "version")),
                if !field(app, "repo").is_empty() {
                    "Git"
                } else {
                    "Arivo"
                },
            );
            row.project = id.into();
            row.managed = true;
            row.independent_app_version = version.is_some();
            inv.rows.push(row);
            if let Some(template) = app["template"].as_str() {
                let mut row = Component::new("template", template, field(app, "version"), "");
                row.source = row.labels.set("source", Msg("server.versions.embedded"));
                row.project = id.into();
                row.managed = true;
                inv.rows.push(row);
            }
        }
        for (name, version, arch) in scan.packages {
            let mut item = Component::new("package", &name, &version, &scan.manager);
            if let Some(unit) = linked.get(&name) {
                item.service = unit.clone();
                item.describe(Msg("server.versions.service"));
            }
            item.arch = arch.clone();
            if let Some((version, repo)) = scan.candidates.get(&format!("{name}:{arch}")) {
                item.source = format!("{} · {repo}", scan.manager);
                item.important = repo.contains("security");
                item.candidate(version);
                item.restart = !item.service.is_empty()
                    || name.starts_with("linux-image")
                    || name.starts_with("kernel");
                if item.restart {
                    item.describe(Msg("server.versions.restart"));
                }
            } else if scan.metadata == 0 || scan.checked - scan.metadata > 3 * 86400 || !available {
                item.status = "unknown".into();
            } else {
                item.status = "unchanged".into();
            }
            inv.rows.push(item);
        }
        for row in &mut inv.rows {
            if row.arch.is_empty() {
                row.arch = inv.arch.clone()
            }
        }
        ensure!(
            inv.rows.len() <= 20000,
            crate::language::Msg("server.automation.server_components")
        );
        Ok(inv)
    }
}

pub async fn collect(node: &crate::node::Node) -> Result<Value> {
    if node.broker.enabled() {
        node.broker.run(crate::broker::Task::Software).await
    } else {
        Ok(json!(scan(false).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_selections_and_recipe_versions_are_separate_inventory_rows() -> Result<()> {
        let apps = json!([
            {"id":"a:prod","template":"it-tools","image_tag":"latest","version":"catalog-7"},
            {"id":"b:prod","template":"it-tools","version":"catalog-7",
             "template_images":{"enabled":true,"selected_tag":"1.0.4"}},
            {"id":"c:prod","template":"it-tools","version":"catalog-7",
             "template_images":{"enabled":true,"app_version":"1.0.4"}},
            {"id":"d:prod","template":"plainstats","version":"3.1.0","template_images":{"enabled":false}},
            {"id":"e:prod","repo":"git","version":"abc123"},
            {"id":"f:prod","template":"it-tools","template_hash":"previous","version":"catalog-7",
             "runtime":{"release":"initial"}}
        ]);
        let inventory = |tags| {
            Inventory::build(
                &json!({"id":"local","template_image_tags":tags}),
                Scan::default(),
                &json!({}),
                &apps,
            )
        };
        let inv = inventory(true)?;
        let row = |id: &str, kind: &str| {
            inv.rows
                .iter()
                .find(|r| r.project == id && r.kind == kind)
                .unwrap()
        };
        for id in ["a:prod", "b:prod", "f:prod"] {
            assert_eq!(row(id, "app").version, "");
            assert_eq!(row(id, "app").status, "unknown");
            assert_eq!(row(id, "template").version, "catalog-7");
        }
        assert_eq!(row("c:prod", "app").version, "1.0.4");
        assert_eq!(row("c:prod", "template").version, "catalog-7");
        assert_eq!(row("d:prod", "app").version, "3.1.0");
        assert_eq!(row("e:prod", "app").version, "abc123");
        let legacy = inventory(false)?;
        let old = legacy
            .rows
            .iter()
            .find(|r| r.project == "f:prod" && r.kind == "app")
            .unwrap();
        assert_eq!(old.version, "catalog-7");
        Ok(())
    }

    #[test]
    fn canonical_hub_aliases_preserve_existing_update_reminder_keys() {
        let mut row = Component::new("image", "db", "17", "postgres:17");
        row.service = "store".into();
        row.arch = "amd64".into();
        row.project = "shop:prod".into();
        let previous = format!(
            "image:db:amd64:shop:prod:{}",
            crate::util::digest("store\ndocker.io/library/postgres")
        );
        for alias in [
            "postgres:17",
            "library/postgres:18",
            "docker.io/postgres",
            "index.docker.io/library/postgres@sha256:aabbcc",
        ] {
            row.source = alias.into();
            assert_eq!(row.key(), previous);
        }
        row.source = "registry.example:5000/library/postgres:17".into();
        assert_ne!(row.key(), previous);
    }

    #[test]
    fn only_installed_packages_and_exact_architectures_are_compared() -> Result<()> {
        let packages = packages(
            "ii \tapp\t1:2.0\tamd64\nrc \tremoved\t1\tall\nhi \tother\t3\tall\niU \tunpacked\t2\tamd64\nit \ttrigger\t2\tamd64\niiR\tbroken\t2\tamd64",
            true,
        );
        assert_eq!(packages.len(), 2);
        let candidates = candidates(
            "Listing...\napp/distribution-security 1:2.1 amd64 [upgradable from: 1:2.0]\nother/edge 4 arm64",
            true,
        );
        let checked = 1_800_000_000;
        // Do not depend on the age of the runner's APT lists or pending updates.
        for (metadata, status) in [
            (0, "unknown"),
            (checked - 3 * 86400 - 1, "unknown"),
            (checked - 3 * 86400, "unchanged"),
        ] {
            let scan = Scan {
                packages: packages.clone(),
                candidates: candidates.clone(),
                manager: "APT".into(),
                checked,
                metadata,
                ..Scan::default()
            };
            let report = Inventory::build(
                &json!({"id":"local","local":true}),
                scan,
                &json!({"items":[{"id":"systemd:app.service"}]}),
                &json!([]),
            )?;
            let package = |name| {
                report
                    .rows
                    .iter()
                    .find(|r| r.kind == "package" && r.name == name)
                    .unwrap()
            };
            let item = package("app");
            assert_eq!(item.available, "1:2.1");
            assert!(item.important && item.restart);
            assert_eq!(item.service, "systemd:app.service");
            assert_eq!(package("other").status, status);
        }
        Ok(())
    }
    #[tokio::test]
    async fn a_remote_scan_preserves_warning_order_and_language_across_readers() -> Result<()> {
        let mut scan = Scan::default();
        let age = Msg("server.inventory.age");
        let engine = Msg("server.inventory.containers");
        crate::language::resolve("panel", "de")
            .scope(async {
                scan.warn(age);
                scan.warn(engine);
            })
            .await;
        let wire = json!(scan);
        assert_eq!(wire["warnings"], json!([age.english(), engine.english()]));
        assert_eq!(wire["warning_keys"], json!([age.0, engine.0]));
        let view = Inventory::build(
            &json!({"id":"remote"}),
            serde_json::from_value(wire)?,
            &json!({"items":[]}),
            &json!([]),
        )?;
        for tag in ["en", "ru", "de"] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let warnings = view.displayed_warnings();
                    assert_eq!(warnings[0], age.to_string());
                    assert_eq!(warnings[1], engine.to_string());
                })
                .await;
        }
        Ok(())
    }
    #[tokio::test]
    async fn cache_status_does_not_depend_on_the_language_of_a_warning() -> Result<()> {
        let marker = Msg("server.inventory.cache");
        for (explicit, warning, key, expected) in [
            (Some(false), "no cache", marker.0, "unknown"),
            (Some(true), LEGACY_CACHE, "", "unchanged"),
            (
                Some(true),
                "new warning",
                "server.apps.release_size",
                "unchanged",
            ),
            (None, LEGACY_CACHE, "", "unknown"),
            (None, "other · кэш обновлений", "", "unchanged"),
        ] {
            let input = Scan {
                manager: "APT".into(),
                checked: 100,
                metadata: 100,
                packages: vec![("app".into(), "1".into(), "amd64".into())],
                cache_available: explicit,
                warnings: vec![warning.to_owned()],
                warning_keys: vec![key.to_owned()],
                ..Default::default()
            };
            let wire = json!(input);
            assert_eq!(wire.get("cache_available").is_some(), explicit.is_some());
            let mut inv = Inventory::build(
                &json!({"id":"local","local":true}),
                serde_json::from_value(wire)?,
                &json!({"items":[]}),
                &json!([]),
            )?;
            inv.warn(Msg("server.inventory.channel"));
            let stored = json!(inv);
            for tag in ["en", "ru", "de"] {
                crate::language::resolve("panel", tag)
                    .scope(async {
                        let copy: Inventory = serde_json::from_value(stored.clone())?;
                        let package = copy.rows.iter().find(|r| r.kind == "package").unwrap();
                        assert_eq!(package.status, expected);
                        let labels = copy.displayed_warnings();
                        assert_eq!(
                            labels[0],
                            if key == marker.0 {
                                marker.to_string()
                            } else {
                                warning.to_owned()
                            }
                        );
                        assert_eq!(labels[1], Msg("server.inventory.channel").to_string());
                        assert_eq!(json!(copy), stored);
                        Ok::<_, anyhow::Error>(())
                    })
                    .await?;
            }
        }
        Ok(())
    }

    #[test]
    fn dnf_compares_vendor_release_verbatim() {
        assert_eq!(
            candidates("curl 0:8.6.1-9.el9 x86_64 updates", false)["curl:x86_64"].0,
            "0:8.6.1-9.el9"
        );
    }
}
