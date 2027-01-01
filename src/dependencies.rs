//! Build-bound dependency inventory. Read only data files on a fresh checkout,
//! before any build command. No package manager, analyzer or project hook runs.
use crate::{
    broker::Task,
    deploy::{Deployment, Method},
    language::{Msg, Text},
    node::Node,
    now, runtime,
    util::{digest, field, text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

// Frozen v1 source identifiers. CI_SOURCE participates in component
// equality and branch eligibility, and NO_BUILD in advisory waiver keys.
// Never derive either value from the active catalog.
const CI_SOURCE: &str = "Отчёт CI";
const NO_BUILD: &str = "Нет данных о сборке";

const REPORT_LIMIT: usize = 640 * 1024;
const MAX_COMPONENTS: usize = 12000;
const LOCKS: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "requirements.txt",
    "poetry.lock",
    "uv.lock",
    "Pipfile.lock",
    "Cargo.lock",
    "packages.lock.json",
    "gradle.lockfile",
    "go.mod",
    "sbom.cdx.json",
    "bom.json",
    "sbom.spdx.json",
    ".arivo/dependencies.json",
];

#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Component {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direct: Option<bool>,
}
#[derive(Clone, Serialize, Deserialize, Default)]
pub(crate) struct Finding {
    pub code: String,
    pub name: String,
    pub version: String,
    pub fixed: String,
    pub severity: String,
    pub state: String,
}
#[derive(Default, Serialize, Deserialize, Clone)]
pub(crate) struct Report {
    pub components: Vec<Component>,
    pub findings: Vec<Finding>,
    pub files: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    warning_labels: Vec<Value>,
}
pub(crate) fn tag(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._+~:-".contains(&c))
        && !value.contains("://")
}
pub(crate) fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.contains("..")
        && !name.starts_with('/')
        && !name.contains("://")
        && !name.trim_start_matches('@').contains('@')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"@./_+:-".contains(&c))
}
impl Report {
    fn warn(&mut self, message: impl Into<Text>) {
        let message = message.into();
        self.warning_labels.resize(self.warnings.len(), Value::Null);
        self.warnings.push(message.english());
        self.warning_labels.push(json!(message));
    }

    fn add(&mut self, eco: &str, name: &str, version: &str, source: &str) {
        if self.components.len() >= MAX_COMPONENTS || !name_ok(name) || !tag(version) {
            return;
        }
        self.components.push(Component {
            ecosystem: if name_ok(eco) { eco } else { "package" }.into(),
            name: name.into(),
            version: version.into(),
            source: source.into(),
            direct: None,
        });
    }
    fn issue(&mut self, id: &str, name: &str, version: &str, fix: &str, level: &str, state: &str) {
        if self.findings.len() >= 1500 || !tag(id) || !name_ok(name) || !tag(version) {
            return;
        }
        let severity = match level.to_ascii_lowercase().as_str() {
            "critical" => "critical",
            "high" => "high",
            "medium" | "moderate" => "medium",
            "low" => "low",
            _ => "unknown",
        };
        self.findings.push(Finding {
            code: id.into(),
            name: name.into(),
            version: version.into(),
            fixed: if tag(fix) { fix } else { "" }.into(),
            severity: severity.into(),
            state: if matches!(
                state,
                "resolved" | "not_affected" | "fixed" | "false_positive"
            ) {
                "resolved"
            } else {
                "review"
            }
            .into(),
        });
    }
    fn normalize(&mut self) {
        self.components.sort();
        // A direct package may also appear below another node_modules.
        // Eligibility is metadata, not part of the component's identity.
        self.components.dedup_by(|next, kept| {
            let same = next.ecosystem == kept.ecosystem
                && next.source == kept.source
                && next.name == kept.name
                && next.version == kept.version;
            if same {
                kept.direct = kept.direct.max(next.direct);
            }
            same
        });
        self.files.sort();
        self.files.dedup();
        if self.components.len() >= MAX_COMPONENTS || self.findings.len() >= 1500 {
            self.warn(Msg("server.evidence.limit"));
        }
    }

    fn manifest(&mut self, doc: &Value, file: &str) -> Result<()> {
        if doc["bomFormat"] == "CycloneDX" {
            let mut refs = BTreeMap::new();
            let mut pending = doc["components"]
                .as_array()
                .ok_or(crate::language::Msg("server.apps.cyclonedx"))?
                .iter()
                .collect::<Vec<_>>();
            while let Some(c) = pending.pop() {
                let name = field(c, "name");
                let version = field(c, "version");
                let eco = field(c, "purl")
                    .strip_prefix("pkg:")
                    .and_then(|v| v.split_once('/'))
                    .map(|(e, _)| e)
                    .unwrap_or("CycloneDX");
                let group = field(c, "group");
                let qualified = match eco {
                    "maven" if !group.is_empty() => format!("{group}:{name}"),
                    "npm" if group.starts_with('@') => format!("{group}/{name}"),
                    _ => name.to_owned(),
                };
                self.add(eco, &qualified, version, file);
                if let Some(key) = c["bom-ref"].as_str() {
                    refs.insert(key, (qualified, version));
                }
                if let Some(inner) = c["components"].as_array() {
                    pending.extend(inner);
                }
            }
            for f in doc["vulnerabilities"].as_array().into_iter().flatten() {
                for a in f["affects"].as_array().into_iter().flatten() {
                    if let Some((name, version)) = refs.get(field(a, "ref")) {
                        let fix = a["versions"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|v| v["status"] == "unaffected")
                            .map(|v| field(v, "version"))
                            .unwrap_or_default();
                        self.issue(
                            field(f, "id"),
                            name,
                            version,
                            fix,
                            field(&f["ratings"][0], "severity"),
                            field(&f["analysis"], "state"),
                        );
                    }
                }
            }
        } else if field(doc, "spdxVersion").starts_with("SPDX-2.") {
            for p in doc["packages"]
                .as_array()
                .ok_or(crate::language::Msg("server.apps.spdx"))?
            {
                self.add("SPDX", field(p, "name"), field(p, "versionInfo"), file)
            }
        } else if doc["format"] == "arivo.ci.v1" {
            for c in doc["components"]
                .as_array()
                .ok_or(crate::language::Msg("server.apps.components"))?
            {
                let name = field(c, "name");
                let version = field(c, "version");
                self.add(field(c, "ecosystem"), name, version, file);
                for issue in c["advisories"].as_array().into_iter().flatten() {
                    self.issue(
                        field(issue, "id"),
                        name,
                        version,
                        field(issue, "fixed"),
                        field(issue, "severity"),
                        field(issue, "state"),
                    );
                }
            }
        } else if doc["SchemaVersion"] == 2 && doc["Results"].is_array() {
            for section in doc["Results"].as_array().unwrap() {
                for entry in section["Packages"].as_array().into_iter().flatten() {
                    self.add(
                        field(section, "Type"),
                        field(entry, "Name"),
                        field(entry, "Version"),
                        file,
                    );
                }
                for v in section["Vulnerabilities"].as_array().into_iter().flatten() {
                    let name = field(v, "PkgName");
                    let version = field(v, "InstalledVersion");
                    self.add(field(section, "Type"), name, version, file);
                    self.issue(
                        field(v, "VulnerabilityID"),
                        name,
                        version,
                        field(v, "FixedVersion"),
                        field(v, "Severity"),
                        "review",
                    );
                }
            }
        } else {
            bail!(crate::language::Msg("server.apps.report_format"));
        }
        Ok(())
    }

    fn locks(&mut self, file: &str, raw: &str) -> Result<()> {
        let start = self.components.len();
        match file {
            "package-lock.json" | "npm-shrinkwrap.json" => {
                let doc: Value = serde_json::from_str(raw)?;
                if let Some(map) = doc["packages"].as_object() {
                    for (path, pkg) in map {
                        if let Some((_, name)) = path.rsplit_once("node_modules/") {
                            let start = self.components.len();
                            self.add(
                                "npm",
                                pkg["name"].as_str().unwrap_or(name),
                                field(pkg, "version"),
                                file,
                            );
                            if let Some(added) = self.components.get_mut(start) {
                                added.direct = Some(
                                    matches!(doc["lockfileVersion"].as_u64(), Some(2 | 3))
                                        && path == &format!("node_modules/{name}")
                                        && added.name == name
                                        && pkg["resolved"]
                                            == crate::dependency_edit::archive(
                                                name,
                                                &added.version,
                                            )
                                        && ["dependencies", "devDependencies"].iter().any(
                                            |group| {
                                                doc["packages"][""][*group][name] == added.version
                                            },
                                        ),
                                );
                            }
                        }
                    }
                } else {
                    let mut todo = vec![&doc];
                    while let Some(root) = todo.pop() {
                        for (name, pkg) in root["dependencies"].as_object().into_iter().flatten() {
                            let start = self.components.len();
                            self.add("npm", name, field(pkg, "version"), file);
                            if let Some(added) = self.components.get_mut(start) {
                                added.direct = Some(false);
                            }
                            todo.push(pkg);
                        }
                    }
                }
            }
            "yarn.lock" => {
                let mut package = "";
                for line in raw.lines() {
                    if !line.starts_with(char::is_whitespace) && line.ends_with(':') {
                        let entry = line
                            .split(',')
                            .next()
                            .unwrap_or("")
                            .trim_matches(['"', ':']);
                        package = entry.rsplit_once('@').map(|(k, _)| k).unwrap_or("");
                    } else if let Some(value) = line
                        .trim()
                        .strip_prefix("version ")
                        .or_else(|| line.trim().strip_prefix("version: "))
                    {
                        self.add("npm", package, value.trim_matches('"'), file);
                    }
                }
            }
            "poetry.lock" | "uv.lock" | "Cargo.lock" => {
                let document: toml::Value = toml::from_str(raw)?;
                for pkg in document
                    .get("package")
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                {
                    if let (Some(name), Some(v)) = (
                        pkg.get("name").and_then(|v| v.as_str()),
                        pkg.get("version").and_then(|v| v.as_str()),
                    ) {
                        self.add(
                            if file == "Cargo.lock" {
                                "cargo"
                            } else {
                                "pypi"
                            },
                            name,
                            v,
                            file,
                        );
                    }
                }
            }
            "Pipfile.lock" => {
                let doc: Value = serde_json::from_str(raw)?;
                for group in ["default", "develop"] {
                    for (name, entry) in doc[group].as_object().into_iter().flatten() {
                        if let Some(v) = field(entry, "version").strip_prefix("==") {
                            self.add("pypi", name, v, file)
                        }
                    }
                }
            }
            "requirements.txt" => {
                for line in raw.lines() {
                    if let Some((k, v)) = line.split_once("==") {
                        let v = v.trim_start();
                        let version = v.split([' ', '\t', ';', '#']).next().unwrap_or("");
                        let start = self.components.len();
                        self.add("pypi", k.trim(), version, file);
                        if let Some(added) = self.components.get_mut(start)
                            && v.split('#').next().unwrap_or("").trim() != version
                        {
                            added.direct = Some(false);
                        }
                    }
                }
            }
            "packages.lock.json" => {
                let doc: Value = serde_json::from_str(raw)?;
                for (_, framework) in doc["dependencies"].as_object().into_iter().flatten() {
                    for (name, p) in framework.as_object().into_iter().flatten() {
                        self.add("nuget", name, field(p, "resolved"), file)
                    }
                }
            }
            "gradle.lockfile" => {
                for line in raw.lines() {
                    if let Some((spec, _)) = line.split_once('=')
                        && let Some((pkg, v)) = spec.rsplit_once(':')
                    {
                        self.add("maven", pkg, v, file)
                    }
                }
            }
            "go.mod" => {
                let mut group = false;
                for line in raw.lines().map(str::trim) {
                    if line == "require (" {
                        group = true;
                        continue;
                    }
                    if line == ")" {
                        group = false;
                        continue;
                    }
                    let line = if group {
                        line
                    } else if let Some(rest) = line.strip_prefix("require ") {
                        rest
                    } else {
                        continue;
                    };
                    let mut parts = line.split_whitespace();
                    if let (Some(pkg), Some(v)) = (parts.next(), parts.next())
                        && v.starts_with('v')
                    {
                        self.add("go", pkg, v, file)
                    }
                }
            }
            _ => self.manifest(&serde_json::from_str(raw)?, file)?,
        }
        if self.components.len() != start {
            self.files.push(file.into());
        }
        Ok(())
    }
}

pub(crate) fn inspect_locks(base: &Path, directory: &str) -> Result<Report> {
    let prefix = match directory {
        "" | "." => "repo".to_owned(),
        v => format!("repo/{v}"),
    };
    let mut report = Report::default();
    let mut budget = 8 * 1024 * 1024;
    for name in LOCKS {
        let path = format!("{prefix}/{name}");
        let Ok(file) = crate::sources::open(base, &path, true) else {
            continue;
        };
        let size = file.metadata()?.len();
        if size > 2 * 1024 * 1024 || size > budget {
            report.warn(Text {
                key: "server.evidence.read_limit",
                args: json!({"name":name}),
            });
            continue;
        }
        let mut bytes = Vec::new();
        file.take(size + 1).read_to_end(&mut bytes)?;
        budget -= size;
        if bytes.len() as u64 != size
            || std::str::from_utf8(&bytes)
                .ok()
                .is_none_or(|s| report.locks(name, s).is_err())
        {
            report.warn(Text {
                key: "server.evidence.invalid",
                args: json!({"name":name}),
            });
        }
    }
    report.normalize();
    bound(&mut report)?;
    Ok(report)
}
pub fn capture(item: &Deployment, dir: &Path) -> Result<()> {
    let report = inspect_locks(&runtime::release_dir(item), &item.config.directory)?;
    write_atomic(
        &dir.join("components.json"),
        serde_json::to_vec(&json!({"revision":item.runtime.revision,"report":report}))?,
        0o600,
    )
}

fn bound(report: &mut Report) -> Result<()> {
    if serde_json::to_vec(&report)?.len() > 490 * 1024 {
        report.warn(Msg("server.evidence.size"));
        while serde_json::to_vec(&report)?.len() > 490 * 1024 {
            if report.components.len() > report.findings.len() {
                report.components.truncate(report.components.len() * 3 / 4);
            } else {
                report.findings.truncate(report.findings.len() * 3 / 4);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
struct Identity {
    label: String,
    artifact: String,
}
#[derive(Default, Serialize, Deserialize)]
struct Sources {
    release: String,
    artifacts: Vec<Identity>,
    report: Report,
}
impl Sources {
    fn add(&mut self, label: &str, artifact: &str) -> Result<()> {
        if artifact.is_empty() {
            return Ok(());
        }
        ensure!(
            versions_ok(artifact),
            crate::language::Msg("server.apps.build_id")
        );
        self.artifacts.push(Identity {
            label: label.into(),
            artifact: artifact.into(),
        });
        Ok(())
    }
}
fn versions_ok(v: &str) -> bool {
    crate::versions::image_id(v)
        || matches!(v.len(), 40 | 64) && v.bytes().all(|c| c.is_ascii_hexdigit())
}

pub async fn executor(root: &Path, id: &str, revision: &str, links: bool) -> Result<Value> {
    let item = runtime::active(root, id)?;
    ensure!(
        item.runtime.release == revision,
        crate::language::Msg("server.apps.release")
    );
    if links {
        return crate::connections::git::update_requests(root, &item.config).await;
    }
    let mut sources = Sources {
        release: revision.into(),
        ..Default::default()
    };
    sources.add("Git", &item.runtime.revision)?;
    let dir = runtime::control_dir(root, &item);
    let captured = dir.join("components.json");
    if captured.try_exists()? {
        let mut data: Value =
            serde_json::from_slice(&runtime::read_limited(&captured, 540 * 1024)?)?;
        ensure!(
            data["revision"] == item.runtime.revision,
            crate::language::Msg("server.apps.report_commit")
        );
        sources.report = serde_json::from_value(data["report"].take())?;
    } else if !item.runtime.revision.is_empty() {
        sources.report.warn(Msg("server.evidence.no_snapshot"));
    }
    if item.config.method == Method::Docker {
        let hash = std::fs::read_to_string(dir.join("image"))?;
        sources.add("Docker", hash.trim())?;
    } else if item.config.method == Method::Compose {
        let pins: BTreeMap<String, String> = serde_json::from_slice(&runtime::read_limited(
            &dir.join("compose-images.json"),
            65536,
        )?)?;
        for (service, hash) in pins {
            sources.add(&service, &hash)?;
        }
    }
    Ok(json!(sources))
}
async fn sources(node: &Node, item: &Deployment) -> Result<Sources> {
    if !node.broker.enabled() {
        let mut data = Sources {
            release: item.runtime.release.clone(),
            ..Default::default()
        };
        data.add("Git", &item.runtime.revision)?;
        return Ok(data);
    }
    Ok(serde_json::from_value(
        node.broker
            .run(Task::Dependencies {
                id: item.config.id(),
                release: item.runtime.release.clone(),
                links: false,
            })
            .await?,
    )?)
}
#[derive(Serialize, Deserialize)]
struct Uploaded {
    artifact: String,
    release: String,
    at: i64,
    report: Report,
}
fn locator(id: &str, artifact: &str) -> String {
    format!("dependencies:{id}:{}", digest(artifact))
}
fn parse_upload(sources: &Sources, data: &Value) -> Result<Uploaded> {
    let artifact = text(data, "artifact")?;
    ensure!(
        sources.release == text(data, "release")?
            && sources.artifacts.iter().any(|a| a.artifact == artifact),
        crate::language::Msg("server.apps.old_build")
    );
    let doc = &data["document"];
    ensure!(
        doc.is_object() && serde_json::to_vec(doc)?.len() <= REPORT_LIMIT,
        crate::language::Msg("server.apps.report_size")
    );
    let claimed = [
        &doc["artifact"],
        &doc["metadata"]["component"]["commit"],
        &doc["Metadata"]["ImageID"],
    ];
    for value in claimed.into_iter().filter_map(Value::as_str) {
        ensure!(
            value == artifact,
            crate::language::Msg("server.apps.wrong_build")
        );
    }
    if let Some(expected) = artifact.strip_prefix("sha256:") {
        for hash in doc["metadata"]["component"]["hashes"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if hash["alg"] == "SHA-256" {
                ensure!(
                    field(hash, "content").eq_ignore_ascii_case(expected),
                    crate::language::Msg("server.apps.report_hash")
                );
            }
        }
    }
    ensure!(
        data["confirm"] == true,
        crate::language::Msg("server.apps.sbom")
    );
    let mut report = Report::default();
    report.manifest(doc, CI_SOURCE)?;
    report.normalize();
    ensure!(
        !report.components.is_empty(),
        crate::language::Msg("server.apps.report_versions")
    );
    bound(&mut report)?;
    Ok(Uploaded {
        artifact: artifact.to_owned(),
        release: sources.release.clone(),
        at: now(),
        report,
    })
}

pub(crate) async fn inventory(
    node: &Node,
    item: &Deployment,
) -> Result<Vec<(String, String, Report, i64)>> {
    let base = sources(node, item).await?;
    let mut result = Vec::new();
    if base.artifacts.is_empty() {
        result.push((String::new(), NO_BUILD.into(), Report::default(), 0));
    }
    let mut seen = BTreeSet::new();
    for target in base.artifacts {
        if !seen.insert(target.artifact.clone()) {
            continue;
        }
        let mut info = Report::default();
        let mut at = 0;
        if target.artifact == item.runtime.revision {
            info = base.report.clone();
            if !info.components.is_empty() {
                at = item.runtime.changed;
            }
        }
        if let Some(extra) = node
            .db
            .load::<Uploaded>(&locator(&item.config.id(), &target.artifact))
            .await?
            && extra.artifact == target.artifact
            && extra.release == base.release
        {
            info.components.extend(extra.report.components);
            info.findings.extend(extra.report.findings);
            info.files.push(CI_SOURCE.into());
            info.warning_labels.resize(info.warnings.len(), Value::Null);
            info.warning_labels.extend(extra.report.warning_labels);
            info.warnings.extend(extra.report.warnings);
            info.normalize();
            at = extra.at;
        }
        result.push((target.artifact, target.label, info, at));
    }
    Ok(result)
}
pub async fn call(node: &Node, action: &str, data: &Value) -> Result<Value> {
    let id = text(data, "id")?;
    let item = node.deployment(id).await?;
    if action == "dependency-requests" {
        return node
            .broker
            .run(Task::Dependencies {
                id: id.into(),
                release: item.runtime.release,
                links: true,
            })
            .await;
    }
    if action == "dependency-attach" {
        let _hold = node.write_slot().await?;
        let current = node.deployment(id).await?;
        let saved = parse_upload(&sources(node, &current).await?, data)?;
        let key = locator(id, &saved.artifact);
        node.db.save(&key, &saved).await?;
        node.db
            .record_text(
                "dependencies",
                Some((id, "user", "done")),
                Text {
                    key: "server.evidence.inventory",
                    args: json!({"id":id,"count":saved.report.components.len()}),
                },
            )
            .await?;
        return Ok(json!({"count":saved.report.components.len(),"at":saved.at}));
    }
    ensure!(
        action == "dependencies",
        crate::language::Msg("server.apps.component_action")
    );
    let reports = inventory(node, &item).await?;
    let chosen = field(data, "artifact");
    let targets = reports
        .iter()
        .map(|(hash, label, report, at)| {
            let mut row =
                json!({"artifact":hash,"label":label,"count":report.components.len(),"at":at});
            if hash.is_empty() {
                row["labels"]["label"] = json!(Msg("server.evidence.no_build").presentation());
            }
            row
        })
        .collect::<Vec<_>>();
    let (artifact, _, report, checked) = reports
        .iter()
        .find(|r| chosen.is_empty() || r.0 == chosen)
        .ok_or(crate::language::Msg("server.apps.choose_build"))?;
    let query = field(data, "query").to_lowercase();
    ensure!(
        query.len() <= 150,
        crate::language::Msg("server.apps.query")
    );
    let matches = report
        .components
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&query))
        .collect::<Vec<_>>();
    let offset = data["offset"].as_u64().unwrap_or_default() as usize;
    let branch_available = !item.config.repo.is_empty()
        && crate::connections::git::branch_url(&item.config.repo).is_ok();
    let rows = matches
        .iter()
        .skip(offset)
        .take(100)
        .map(|p| {
            let mut row = json!(p);
            if let Some(obj) = row.as_object_mut() {
                obj.remove("direct");
            }
            if p.source == CI_SOURCE {
                row["labels"]["source"] = json!(Msg("server.evidence.ci").presentation());
            }
            row["editable"] = json!(
                branch_available
                    && item.config.template.is_empty()
                    && *artifact == item.runtime.revision
                    && p.direct != Some(false)
                    && crate::dependency_edit::supported(&p.source, &p.name, &p.version)
            );
            row["findings"] = json!(
                report
                    .findings
                    .iter()
                    .filter(|f| f.name == p.name && f.version == p.version)
                    .take(8)
                    .collect::<Vec<_>>()
            );
            row
        })
        .collect::<Vec<_>>();
    let file_labels = report
        .files
        .iter()
        .map(|file| (file == CI_SOURCE).then_some(Msg("server.evidence.ci").presentation()))
        .collect::<Vec<_>>();
    Ok(
        json!({"id":id,"release":item.runtime.release,"artifacts":targets,"artifact":artifact,"files":report.files,"file_labels":file_labels,
        "checked":checked,"warnings":report.warnings,"warning_labels":report.warning_labels,
        "has_git":!item.config.repo.is_empty(),"total":matches.len(),"offset":offset,"items":rows,"reported":!report.components.is_empty()}),
    )
}

// Render only a filtered response. Component source, name, artifact,
// version and file IDs are inputs to other clients and remain untouched.
pub(crate) fn present(action: &str, data: &mut Value) {
    if action == "dependency-plan" {
        if let Some(reason) = data["diff"]["reason"].as_str().filter(|s| !s.is_empty()) {
            let message = Text::from_server(&data["diff"]["labels"]["reason"])
                .filter(|t| t.key.starts_with("server.dep_update."))
                .unwrap_or_else(|| Text::original(reason));
            data["diff"]["reason"] = json!(message.to_string());
            data["diff"]["labels"] = json!({"reason":message});
        }
        return;
    }
    if action == "template-plan" {
        if let Some(reasons) = data["blocked"].as_array() {
            let labels = reasons
                .iter()
                .enumerate()
                .map(|(i, reason)| {
                    Text::from_server(&data["blocked_labels"][i])
                        .unwrap_or_else(|| Text::original(reason.as_str().unwrap_or_default()))
                })
                .collect::<Vec<_>>();
            data["blocked"] = json!(labels.iter().map(Text::to_string).collect::<Vec<_>>());
            data["blocked_labels"] = json!(labels);
        }
        return;
    }
    if !matches!(action, "dependencies" | "advisories") {
        return;
    }
    fn label(value: &Value) -> Option<Text> {
        Text::from_server(value).filter(|v| v.key.starts_with("server.evidence."))
    }
    fn display(row: &mut Value, fields: &[&str]) {
        for field in fields {
            if let Some(value) = label(&row["labels"][*field]) {
                if !row["display"].is_object() {
                    row["display"] = json!({});
                }
                row["display"][*field] = json!(value.to_string());
            }
        }
    }
    if let Some(warnings) = data["warnings"].as_array() {
        let mut output = Vec::with_capacity(warnings.len());
        let mut captions = Vec::with_capacity(warnings.len());
        for (index, original) in warnings.iter().enumerate() {
            let text = label(&data["warning_labels"][index])
                .unwrap_or_else(|| Text::original(original.as_str().unwrap_or_default()));
            output.push(text.to_string());
            captions.push(text);
        }
        data["warnings"] = json!(output);
        data["warning_labels"] = json!(captions);
    }
    if let Some(text) = label(&data["labels"]["vendor_error"]) {
        data["vendor_error"] = json!(text.to_string());
    }
    for row in data
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        display(row, &["code", "source", "name"]);
    }
    if action == "dependencies" {
        for row in data
            .get_mut("artifacts")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            display(row, &["label"]);
        }
        if let Some(files) = data["files"].as_array() {
            let names = files
                .iter()
                .enumerate()
                .map(|(i, original)| {
                    label(&data["file_labels"][i])
                        .map_or_else(|| original.clone(), |v| json!(v.to_string()))
                })
                .collect::<Vec<_>>();
            data["display"] = json!({"files":names});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn warnings_preserve_legacy_text_file_names_and_artifact_eligibility() -> Result<()> {
        let mut report: Report = serde_json::from_value(
            json!({"files":[],"components":[],"findings":[],"warnings":["legacy diagnostic"]}),
        )?;
        let source = json!(report.clone());
        assert!(source.get("warning_labels").is_none());
        report.warn(Text {
            key: "server.evidence.invalid",
            args: json!({"name":"Cargo.lock"}),
        });
        report.normalize();
        let data = json!(report);
        for (tag, known) in [
            ("en", "could not read"),
            ("de", "nicht gelesen"),
            ("ru", "не удалось прочитать"),
        ] {
            let mut view = data.clone();
            crate::language::resolve("panel", tag)
                .scope(async { present("dependencies", &mut view) })
                .await;
            assert_eq!(
                view["warning_labels"][0]["args"]["text"],
                "legacy diagnostic"
            );
            assert!(view["warnings"][1].as_str().unwrap().contains(known));
            assert!(view["warnings"][1].as_str().unwrap().contains("Cargo.lock"));
            assert_eq!(view["warning_labels"][1], data["warning_labels"][1]);
        }
        Ok(())
    }

    #[test]
    fn editable_rows_keep_distinct_versions_but_not_duplicate_install_paths() -> Result<()> {
        let mut report = Report::default();
        report.locks("package-lock.json",r#"{"lockfileVersion":3,"packages":{
            "":{"dependencies":{"example":"1.0.0"}},
            "node_modules/example":{"version":"1.0.0","resolved":"https://registry.npmjs.org/example/-/example-1.0.0.tgz"},
            "node_modules/sub/node_modules/example":{"version":"1.0.0"},
            "node_modules/other/node_modules/example":{"version":"2.0.0"}
        }}"#)?;
        report.locks(
            "requirements.txt",
            "example == 3.2.1  # note\nconditional==3.1.1 ; python_version=='3.10'",
        )?;
        report.normalize();
        assert_eq!(report.components.len(), 4);
        assert!(
            report
                .components
                .iter()
                .any(|c| c.version == "1.0.0" && c.direct == Some(true))
        );
        assert!(
            report
                .components
                .iter()
                .any(|c| c.version == "2.0.0" && c.direct == Some(false))
        );
        assert!(
            report
                .components
                .iter()
                .any(|c| c.version == "3.2.1" && c.direct.is_none())
        );
        assert!(
            report
                .components
                .iter()
                .any(|c| c.version == "3.1.1" && c.direct == Some(false))
        );
        Ok(())
    }
    #[test]
    fn reads_declarative_locks_without_exporting_urls_or_scripts() -> Result<()> {
        let mut r = Report::default();
        for (file, src) in [
            (
                "package-lock.json",
                r#"{"packages":{"node_modules/react":{"version":"1.0","resolved":"https://user:token@example.org/x"}},"scripts":{"install":"do not run"}}"#,
            ),
            (
                "npm-shrinkwrap.json",
                r#"{"dependencies":{"alpha":{"version":"3.1","dependencies":{"beta":{"version":"2"}}}}}"#,
            ),
            ("yarn.lock", "\"@team/tool@^7\":\n  version \"7.3.2\""),
            (
                "requirements.txt",
                "requests==2.32.0\n-e https://private.invalid\nunbounded>2",
            ),
            (
                "poetry.lock",
                "[[package]]\nname='click'\nversion='8.1.0'\n",
            ),
            ("uv.lock", "[[package]]\nname='flask'\nversion='3.0.0'\n"),
            (
                "Pipfile.lock",
                r#"{"default":{"anyio":{"version":"==3.1"}}}"#,
            ),
            ("Cargo.lock", "[[package]]\nname='serde'\nversion='1.0.0'"),
            (
                "packages.lock.json",
                r#"{"dependencies":{"net10.0":{"sample":{"resolved":"2.0.1"}}}}"#,
            ),
            ("gradle.lockfile", "com.example:module:1.0=compile,runtime"),
            (
                "go.mod",
                "module example.org/me\nrequire example.org/pkg v1.2.3\nrequire (\n example.org/other v0.2.1 // indirect\n)",
            ),
            (
                "bom.json",
                r#"{"bomFormat":"CycloneDX","components":[{"name":"other","version":"4","bom-ref":"pkg1"}],"vulnerabilities":[{"id":"GHSA-123","affects":[{"ref":"pkg1","versions":[{"version":"5","status":"unaffected"}]}]}]}"#,
            ),
            (
                "sbom.spdx.json",
                r#"{"spdxVersion":"SPDX-2.3","packages":[{"name":"other","versionInfo":"4"}]}"#,
            ),
        ] {
            r.locks(file, src)?;
        }
        r.normalize();
        let data = serde_json::to_string(&r)?;
        assert_eq!(r.files.len(), 13);
        assert!(
            data.contains("example.org/other")
                && data.contains("com.example:module")
                && data.contains("@team/tool")
        );
        for blocked in ["token", "do not run", "unbounded", "private.invalid"] {
            assert!(!data.contains(blocked))
        }
        assert_eq!(r.findings[0].fixed, "5");
        Ok(())
    }
    #[test]
    fn binds_reports_to_an_exact_release_and_rejects_another_digest() -> Result<()> {
        let mut base = Sources {
            release: "active".into(),
            ..Default::default()
        };
        let sha = format!("sha256:{}", "1".repeat(64));
        base.add("app", &sha)?;
        let mut input = json!({"confirm":true,"release":"active","artifact":sha,"document":{"SchemaVersion":2,
            "Metadata":{"ImageID":sha},"Results":[{"Type":"npm","Vulnerabilities":[{"VulnerabilityID":"CVE-2025-0000","PkgName":"x","InstalledVersion":"1","FixedVersion":"2","Severity":"HIGH"}]}]}});
        let parsed = parse_upload(&base, &input)?;
        assert_eq!(parsed.report.findings[0].fixed, "2");
        assert_eq!(parsed.report.findings[0].severity, "high");
        input["document"]["Metadata"]["ImageID"] = json!("another");
        assert!(parse_upload(&base, &input).is_err());
        input["document"] = json!({"format":"arivo.ci.v1","components":[{"name":"pkg","version":"2.5","advisories":[{"id":"ADV-9","state":"not_affected"}]}]});
        assert_eq!(
            parse_upload(&base, &input)?.report.findings[0].state,
            "resolved"
        );
        input["release"] = json!("old");
        assert!(parse_upload(&base, &input).is_err());
        Ok(())
    }
}
