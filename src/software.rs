//! Local package metadata and running components. No packages are installed or
//! refreshed, and no scripts or commands from the UI are executed.
use crate::{
    broker::{output, program},
    now,
    util::field,
};
use anyhow::{Context, Result, ensure};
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
    metadata: i64,
    reboot: bool,
    checked: i64,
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
                    report.warnings.push(
                        "Есть незавершённые изменения dpkg. Откройте системные пакеты.".into(),
                    );
                }
                report.packages = packages(&rows, deb);
            }
            Err(_) => report
                .warnings
                .push("Не удалось получить установленные пакеты".into()),
        }
        match read(updates, opts).await {
            Ok(raw) => report.candidates = candidates(&raw, deb),
            Err(_) => report
                .warnings
                .push("Недоступен кэш обновлений пакетного менеджера".into()),
        }
        if report.metadata == 0 || report.checked - report.metadata > 3 * 86400 {
            report.warnings.push("Возраст каталога неизвестен или больше трёх суток. Сверьте метаданные пакетного менеджера.".into());
        }
    } else {
        report
            .warnings
            .push("На этом сервере нет поддерживаемого пакетного менеджера APT или DNF".into());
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
            report.warnings.push("Контейнеры Docker недоступны".into());
        }
    }
    if report.packages.len() > 8000 || serde_json::to_vec(&report)?.len() > 850_000 {
        report
            .warnings
            .push("Часть списка не поместилась в ответ агента".into());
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

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Component {
    pub kind: String,
    pub name: String,
    pub version: String,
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
    /// Separate verification time for rows not refreshed by this inventory scan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub deployment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_revision: Option<u64>,
}
impl Component {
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
    pub rows: Vec<Component>,
}

impl Inventory {
    pub fn build(server: &Value, scan: Scan, services: &Value, apps: &Value) -> Result<Self> {
        let mut inv = Self {
            checked: scan.checked,
            metadata: scan.metadata,
            manager: scan.manager.clone(),
            node: field(server, "id").into(),
            arch: scan.arch,
            os: scan.os,
            reboot: scan.reboot,
            warnings: scan.warnings,
            ..Self::default()
        };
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
        panel.managed = true;
        inv.rows.push(panel);
        inv.rows.push(Component::new(
            "system",
            "Операционная система",
            &inv.os,
            "/etc/os-release",
        ));
        inv.rows.push(Component::new(
            "system",
            "Запущенное ядро",
            &scan.kernel,
            "Linux",
        ));
        for (name, version) in scan.runtime {
            let mut item = Component::new("runtime", &name, &version, "Установленный компонент");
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
        for app in apps.as_array().context("Нет данных приложений")? {
            let id = field(app, "id");
            let mut row = Component::new(
                "app",
                id,
                field(app, "version"),
                if !field(app, "repo").is_empty() {
                    "Git"
                } else {
                    "Arivo"
                },
            );
            row.project = id.into();
            row.managed = true;
            inv.rows.push(row);
            if let Some(template) = app["template"].as_str() {
                let mut row = Component::new(
                    "template",
                    template,
                    field(app, "version"),
                    "Встроенный каталог",
                );
                row.project = id.into();
                row.managed = true;
                inv.rows.push(row);
            }
        }
        for (name, version, arch) in scan.packages {
            let mut item = Component::new("package", &name, &version, &scan.manager);
            if let Some(unit) = linked.get(&name) {
                item.service = unit.clone();
                item.detail = "Возможная связь по имени службы".into();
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
                    item.detail = "Возможен перезапуск связанной службы или сервера".into();
                }
            } else if scan.metadata == 0
                || scan.checked - scan.metadata > 3 * 86400
                || inv.warnings.iter().any(|r| r.contains("кэш обновлений"))
            {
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
            "Слишком много компонентов на сервере"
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
    #[test]
    fn dnf_compares_vendor_release_verbatim() {
        assert_eq!(
            candidates("curl 0:8.6.1-9.el9 x86_64 updates", false)["curl:x86_64"].0,
            "0:8.6.1-9.el9"
        );
    }
}
