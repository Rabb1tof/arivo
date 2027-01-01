//! Preflight always uses a frozen Compose definition, exact image identities,
//! and actual volume ownership. No environment values are sent during review.
use super::super::*;
use crate::{
    deploy::{Config, ContainerPort, Protocol},
    versions,
};
use serde::Deserialize;

const MIN_SPACE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub id: String,
    pub target: String,
    pub bind: u16,
    pub moving: bool,
    #[serde(default)]
    pub protected: bool,
}

impl Request {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.protected,
            crate::language::Msg("server.backup.volume_versions")
        );
        valid_id(&self.id)?;
        valid_id(&self.target)?;
        ensure!(
            self.id.split(':').next() == self.target.split(':').next(),
            crate::language::Msg("server.backup.project_name")
        );
        ensure!(
            self.bind == 0 || self.bind >= 1024 && !matches!(self.bind,8731..=8733 | 28731..=28732),
            crate::language::Msg("server.backup.port")
        );
        Ok(())
    }

    pub(super) fn private_config(&self, original: &Config, source: &[u8]) -> Result<Config> {
        self.validate()?;
        ensure!(
            original.dns.is_none()
                && !matches!(original.template.as_str(), "adguard-home" | "headscale"),
            crate::language::Msg("server.backup.network")
        );
        ensure!(
            original.id() == self.id && original.method == Method::Compose,
            crate::language::Msg("server.backup.compose_volumes")
        );
        let mut cfg = original.clone();
        cfg.instance = self
            .target
            .split_once(':')
            .ok_or(crate::language::Msg("server.backup.name"))?
            .1
            .to_owned();
        cfg.connections = Default::default();
        cfg.repo.clear();
        cfg.branch.clear();
        cfg.directory.clear();
        cfg.start.clear();
        cfg.build.clear();
        cfg.automatic = false;
        cfg.direct = false;
        cfg.direct_public = false;
        cfg.publish = 0;
        cfg.domains.clear();
        cfg.paths.clear();
        cfg.redirect_aliases = false;
        if cfg.template.is_empty() {
            cfg.compose_yaml = std::str::from_utf8(source)?.to_owned();
            cfg.source = "compose.yaml".into();
            cfg.ports.clear();
        } else {
            ensure!(
                cfg.ports.is_empty()
                    || matches!(cfg.template.as_str(), "postgres" | "mariadb" | "redis"),
                crate::language::Msg("server.backup.ports")
            );
            ensure!(
                crate::recipes::bytes(&cfg)?.as_ref() == source
                    && cfg.template_hash == digest(source),
                crate::language::Msg("server.backup.template")
            );
            for port in &mut cfg.ports {
                port.public = false;
            }
        }
        cfg.bind = if cfg.port > 0 { self.bind } else { 0 };
        if cfg.port == 0 && self.bind > 0 {
            let port = cfg
                .ports
                .first_mut()
                .ok_or(crate::language::Msg("server.backup.worker"))?;
            port.host = self.bind;
        }
        runtime::validate_received(&cfg)
            .map_err(|e| crate::language::Msg("server.backup.special_template").because(e))?;
        let plan = crate::compose::plan(source, &cfg, "migration")?;
        ensure!(
            plan.builds.is_empty() && plan.missing.is_empty(),
            crate::language::Msg("server.backup.self_contained")
        );
        Ok(cfg)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Image {
    id: String,
    fetch: String,
    bytes: u64,
}

// Immich changed its PostgreSQL mount in 0.20. A signed recipe travels
// with the instance, but a built-in must match the receiving executable.
fn builtin_revision(cfg: &Config) -> Option<String> {
    (cfg.template == "immich" && cfg.recipe.is_none()).then(|| cfg.template_hash.clone())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    pub request: Request,
    pub running: bool,
    pub version: String,
    pub arch: String,
    pub docker: String,
    pub compose: String,
    pub restic: String,
    pub service: String,
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) builtin_revision: Option<String>,
    // Keep both fields private to the transfer. Compatible untagged
    // installations still use the original wire format with older peers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::template_update::read_tag"
    )]
    pub image_tag: Option<String>,
    pub vars: Vec<String>,
    pub domains: Vec<String>,
    pub original_ports: Vec<ContainerPort>,
    pub publish: u16,
    pub port: u16,
    pub local_port: u16,
    pub health: String,
    pub git: bool,
    pub registries: usize,
    pub volumes: BTreeMap<String, u64>,
    pub bytes: u64,
    pub free: u64,
    pub databases: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_logging: bool,
    // Absent on previous executors. A long non-database service alongside
    // a short database is safe only when the source has checked both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_exports: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    registry_manifests: BTreeMap<String, String>,
    pub release: String,
    pub identity: String,
    pub stamp: String,
    pub archive_hash: String,
    images: BTreeMap<String, Image>,
}
impl Source {
    pub(crate) fn requires_v2(&self) -> bool {
        self.image_tag.is_some()
            || self.builtin_revision.is_some()
            || self.long_exports == Some(true)
            || !self.registry_manifests.is_empty()
    }

    pub(crate) fn destination_payload(&self) -> Result<Value> {
        ensure!(
            self.long_exports.is_some()
                || !self.running
                || self.request.moving
                || self.databases == 0
                || !self.images.keys().any(|name| may_exceed_limit(name)),
            crate::language::Msg("server.backup.dump_versions")
        );
        let mut payload = serde_json::to_value(self)?;
        // A checked short export still uses the original destination format.
        if self.long_exports == Some(false) {
            payload
                .as_object_mut()
                .ok_or(crate::language::Msg("server.backup.prepare"))?
                .remove("long_exports");
        }
        Ok(payload)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.request.validate()?;
        if let Some(revision) = &self.builtin_revision {
            ensure!(
                self.template == "immich" && valid_hash(revision),
                Msg("server.backup.template")
            );
        }
        if let Some(tag) = &self.image_tag {
            crate::template_tags::validate_tag(tag)?;
            ensure!(
                !self.template.is_empty() && self.images.contains_key("app"),
                Msg("server.backup.template")
            );
        }
        ensure!(
            matches!(self.arch.as_str(), "x86_64" | "aarch64"),
            crate::language::Msg("server.backup.architecture")
        );
        ensure!(
            self.release.len() == 32
                && self.release.bytes().all(|c| c.is_ascii_hexdigit())
                && valid_hash(&self.identity)
                && valid_hash(&self.stamp)
                && valid_hash(&self.archive_hash),
            crate::language::Msg("server.backup.version")
        );
        ensure!(
            !self.volumes.is_empty()
                && self.volumes.len() <= 128
                && self
                    .volumes
                    .values()
                    .try_fold(0u64, |acc, n| acc.checked_add(*n))
                    == Some(self.bytes),
            crate::language::Msg("server.backup.volume_size")
        );
        for name in self.volumes.keys() {
            ident(name)?;
        }
        ensure!(
            !self.images.is_empty() && self.images.len() <= 128,
            crate::language::Msg("server.backup.image_list")
        );
        for (service, img) in &self.images {
            ident(service)?;
            ensure!(
                versions::image_id(&img.id),
                crate::language::Text {
                    key: "server.checks.image",
                    args: serde_json::json!({"service": service.to_string()})
                }
            );
            if !img.fetch.is_empty() {
                ensure!(
                    digest_ref(&img.fetch),
                    crate::language::Msg("server.backup.immutable")
                );
            }
        }
        ensure!(
            self.registry_manifests
                .iter()
                .all(|(name, manifest)| self.images.contains_key(name)
                    && versions::image_id(manifest)),
            crate::language::Msg("server.backup.manifests")
        );
        Ok(())
    }

    fn validate_destination(&self) -> Result<()> {
        self.validate()?;
        if let Some(revision) = &self.builtin_revision {
            ensure!(
                revision == &digest(crate::templates::source(&self.template)?),
                Msg("server.backup.template")
            );
        }
        ensure!(
            self.arch == std::env::consts::ARCH,
            Msg("server.backup.arch_mismatch")
        );
        Ok(())
    }

    pub(super) fn validate_payload(
        &self,
        item: &Deployment,
        yaml: &[u8],
        images: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>> {
        ensure!(
            self.request.id == item.config.id()
                && self.template == item.config.template
                && (self.builtin_revision.is_none()
                    || self.builtin_revision == builtin_revision(&item.config))
                && self.image_tag == item.config.image_tag
                && self.release == item.runtime.release
                && self.archive_hash == payload_hash(&item.config, yaml, images)?
                && self.images.len() == images.len()
                && self
                    .images
                    .iter()
                    .all(|(k, img)| images.get(k) == Some(&img.id)),
            crate::language::Msg("server.backup.app_mismatch")
        );
        // Even old senders include the deployment fingerprint in the encrypted
        // ticket. Accept receipts only for the exact checked source and pins.
        let manifests = if item.runtime.registry_manifests.is_empty() {
            BTreeMap::new()
        } else {
            let plan = crate::compose::plan(yaml, &item.config, "migration")?;
            registry_manifests(item, &plan, images)?
        };
        ensure!(
            self.registry_manifests.is_empty() || self.registry_manifests == manifests,
            crate::language::Msg("server.backup.manifests_changed")
        );
        Ok(manifests)
    }

    pub(super) async fn check_snapshot(&self, dir: &Path, item: &Deployment) -> Result<()> {
        let yaml = regular(dir, "source.yaml", 512 * 1024)?;
        let images = serde_json::from_slice(&regular(dir, "images.json", 65536)?)?;
        self.validate_payload(item, &yaml, &images)?;
        let mut stamps = BTreeMap::new();
        let key = item.config.runtime();
        for name in self.volumes.keys() {
            let (stamp, _) = crate::uninstall::volume_stamp(&key, &format!("{key}_{name}")).await?;
            stamps.insert(name, stamp);
        }
        ensure!(
            self.stamp
                == digest(serde_json::to_vec(&(
                    &self.archive_hash,
                    &stamps,
                    &self.images
                ))?),
            crate::language::Msg("server.backup.source_changed")
        );
        Ok(())
    }

    pub(crate) fn limit(&self) -> u64 {
        self.bytes.saturating_mul(2).saturating_add(MIN_SPACE)
    }
    pub(crate) fn unchanged(&self, other: &Self) -> Result<()> {
        ensure!(
            self.request.id == other.request.id
                && self.template == other.template
                && self.builtin_revision == other.builtin_revision
                && self.image_tag == other.image_tag
                && self.release == other.release
                && self.images == other.images
                && self.archive_hash == other.archive_hash
                && self.stamp == other.stamp
                && self.identity == other.identity
                && self.request.target == other.request.target
                && self.running == other.running
                && self.custom_logging == other.custom_logging
                && self.long_exports == other.long_exports
                && self.registry_manifests == other.registry_manifests
                && self.arch == other.arch
                && self.compose == other.compose
                && self.docker == other.docker
                && self.restic == other.restic
                && self.request.bind == other.request.bind
                && self.request.moving == other.request.moving,
            crate::language::Msg("server.backup.source_mismatch")
        );
        ensure!(
            other.bytes
                <= self
                    .bytes
                    .saturating_add((self.bytes / 10).max(16 * 1024 * 1024)),
            crate::language::Msg("server.backup.growth")
        );
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    pub arch: String,
    pub docker: String,
    pub compose: String,
    pub restic: String,
    pub missing: usize,
    pub free: u64,
    pub required: u64,
    pub bind: u16,
    pub proxy: String,
    #[serde(default)]
    pub protected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transfer_v2: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transfer_v3: bool,
}

pub(crate) fn check_target(a: &Target, b: &Target) -> Result<()> {
    ensure!(
        a.protected
            && b.protected
            && a.transfer_v2 == b.transfer_v2
            && a.transfer_v3 == b.transfer_v3
            && a.arch == b.arch
            && a.docker == b.docker
            && a.compose == b.compose
            && a.restic == b.restic
            && a.bind == b.bind
            && a.proxy == b.proxy
            && b.missing <= a.missing,
        crate::language::Msg("server.backup.target_changed")
    );
    Ok(())
}

fn payload_hash(cfg: &Config, yaml: &[u8], images: &BTreeMap<String, String>) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(cfg, digest(yaml), images))?))
}

// PostgreSQL has the longer of the two supported SQL suffixes.
fn may_exceed_limit(service: &str) -> bool {
    ident(&format!("{service}-postgres.sql")).is_err()
}

fn long_exports(
    request: &Request,
    model: &Value,
    running: &BTreeMap<String, String>,
) -> Result<Option<bool>> {
    if request.moving || !running.keys().any(|name| may_exceed_limit(name)) {
        return Ok(None);
    }
    let mut result = None;
    for service in running.keys() {
        if let Some(db) = data::database(field(&model["services"][service], "image")) {
            let name = data::dump_name(service, db)?;
            if ident(&name).is_err() {
                return Ok(Some(true));
            }
            result = Some(false);
        }
    }
    Ok(result)
}

pub(super) fn registry_manifests(
    app: &Deployment,
    plan: &crate::compose::Plan,
    images: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    let mut manifests = BTreeMap::new();
    for (name, digest) in &app.runtime.registry_manifests {
        let reference = field(&plan.model["services"][name], "image");
        ensure!(
            images.get(name).is_some_and(|id| versions::image_id(id))
                && versions::image_id(digest)
                && crate::deploy::image(reference),
            crate::language::Msg("server.backup.service_mismatch")
        );
        if !matches!(plan.pull.get(name), Some(crate::compose::Pull::Never))
            && !reference.ends_with(":local")
            && !plan.builds.iter().any(|(image, _, _)| image == reference)
        {
            manifests.insert(name.clone(), digest.clone());
        }
    }
    Ok(manifests)
}

fn digest_ref(v: &str) -> bool {
    // Do not turn a remote receipt into a request to an arbitrary host.
    // Other registries are supported via a preloaded, matching image ID.
    let Some((repo, sha)) = v.split_once('@') else {
        return false;
    };
    crate::deploy::image(v)
        && versions::image_id(sha)
        && !repo.contains(['@', ':'])
        && matches!(
            crate::connections::registry::host(repo),
            "docker.io" | "ghcr.io" | "quay.io" | "registry.k8s.io"
        )
}

fn supported_compose(raw: &str) -> bool {
    // Ubuntu's Compose reports package metadata such as
    // +ds1-0ubuntu1~24.04.1. Only normalize that suffix for SemVer parsing.
    // The full unmodified identifier still binds both sides of the transfer.
    let version = raw.strip_prefix('v').unwrap_or(raw);
    let normalized;
    let version = if let Some((base, build)) = version.split_once('+') {
        normalized = format!("{base}+{}", build.replace('~', "-"));
        &normalized
    } else {
        version
    };
    semver::Version::parse(version).is_ok_and(|v| v.major >= 2)
}

pub(super) async fn tools() -> Result<(String, String, String)> {
    let docker = data::docker(&["version", "--format", "{{.Server.Version}}"])
        .await
        .map_err(|e| crate::language::Msg("server.backup.docker_access").because(e))?;
    let compose = data::docker(&["compose", "version", "--short"])
        .await
        .map_err(|e| crate::language::Msg("server.backup.compose_missing").because(e))?;
    let raw = output(
        program(
            store::restic()
                .to_str()
                .ok_or(crate::language::Msg("server.backup.restic_path"))?,
        )
        .arg("version"),
        10,
        8192,
    )
    .await
    .map_err(|e| crate::language::Msg("server.backup.install_restic").because(e))?;
    let restic = std::str::from_utf8(&raw)?
        .split_whitespace()
        .nth(1)
        .ok_or(crate::language::Msg("server.backup.restic_version"))?
        .to_owned();
    ensure!(
        crate::dependencies::tag(&docker)
            && crate::dependencies::tag(&compose)
            && crate::dependencies::tag(&restic)
            && supported_compose(&compose)
            && semver::Version::parse(&restic).is_ok_and(|v| v >= semver::Version::new(0, 16, 0)),
        crate::language::Msg("server.backup.requirements")
    );
    Ok((docker, compose, restic))
}

fn platform(v: &Value, id: &str) -> Result<()> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    ensure!(
        v["Id"] == id && v["Os"] == "linux" && v["Architecture"] == arch,
        crate::language::Msg("server.backup.image_version")
    );
    Ok(())
}

// An image VOLUME is mounted by Docker even if Compose does not list it.
// A different parent mount is insufficient: a nested anonymous volume wins.
pub(in crate::backups) fn uncovered(
    key: &str,
    service: &Value,
    image: &Value,
    live: Option<&Value>,
) -> Result<Vec<Text>> {
    // Match the old ordering and deduplication independently of the reader.
    #[derive(Ord, PartialOrd, PartialEq, Eq)]
    enum Mount {
        Path(String),
        Pgdata,
        Unverified,
    }
    let mut planned = BTreeMap::new();
    for spec in service["volumes"].as_array().into_iter().flatten() {
        let (name, rest) = spec
            .as_str()
            .and_then(|v| v.split_once(':'))
            .ok_or(crate::language::Msg("server.backup.named_volumes"))?;
        let path = rest.split(':').next().unwrap_or("").trim_end_matches('/');
        ensure!(
            path.starts_with('/')
                && !path.contains("//")
                && !path.split('/').any(|p| matches!(p, "." | ".."))
                && planned
                    .insert(path, format!("{key}_{}", ident(name)?))
                    .is_none(),
            crate::language::Msg("server.backup.separate_volume")
        );
    }
    let mut missing = BTreeSet::new();
    let mut note = |path: &str| {
        let label = if path.starts_with('/')
            && path.len() <= 96
            && path
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        {
            Mount::Path(path.to_owned())
        } else {
            Mount::Unverified
        };
        missing.insert(label);
    };
    let declared = &image["Config"]["Volumes"];
    ensure!(
        image["Config"].is_object() && (declared.is_null() || declared.is_object()),
        crate::language::Msg("server.backup.image_volumes")
    );
    for path in declared.as_object().into_iter().flat_map(|m| m.keys()) {
        if !planned.contains_key(path.trim_end_matches('/')) {
            note(path)
        }
    }
    if data::database(field(service, "image")).is_some() && planned.is_empty() {
        note("");
    }
    if let Some(actual) = live {
        let mut mounted = BTreeSet::new();
        ensure!(
            actual.is_array() || actual.is_null(),
            crate::language::Msg("server.backup.live_mounts")
        );
        for row in actual.as_array().into_iter().flatten() {
            let path = field(row, "Destination").trim_end_matches('/');
            if row["Type"] != "volume"
                || row["Driver"] != "local"
                || !planned.get(path).is_some_and(|name| row["Name"] == *name)
                || !mounted.insert(path)
            {
                note(path);
            }
        }
        for path in planned.keys() {
            if !mounted.contains(path) {
                note(path)
            }
        }
    }
    if data::database(field(service, "image")) == Some("postgres") {
        // A declared named volume can be unused if PGDATA points to a
        // sibling directory. Check literal declarations even for a stopped
        // service or a legacy archive. Interpolation and command overrides
        // are checked against the actual data_directory of a running DB.
        let env = &service["environment"];
        let path = env["PGDATA"].as_str().or_else(|| {
            env.as_array()?.iter().rev().find_map(|value| {
                value
                    .as_str()?
                    .split_once('=')
                    .filter(|(k, _)| *k == "PGDATA")
                    .map(|v| v.1)
            })
        });
        if let Some(path) = path
            && !path.contains('$')
            && data::database_volume(service, path).is_err()
        {
            missing.insert(Mount::Pgdata);
        }
    }
    Ok(missing
        .into_iter()
        .take(6)
        .map(|row| match row {
            Mount::Path(path) => Text::literal(path),
            Mount::Pgdata => Msg("server.transfer.pgdata_mount").presentation(),
            Mount::Unverified => Msg("server.transfer.unverified_mount").presentation(),
        })
        .collect())
}

pub(super) async fn inventory(root: &Path, request: Request) -> Result<Source> {
    request.validate()?;
    let app = runtime::active(root, &request.id)?;
    let cfg = &app.config;
    cfg.validate()?;
    let (yaml, plan, images) = data::frozen(root, &app)?;
    let registry_manifests = registry_manifests(&app, &plan, &images)?;
    let mut model = plan.model;
    let private = request.private_config(cfg, &yaml)?;
    let living = data::live(&app, &model).await?;
    let volume_names = model["volumes"]
        .as_object()
        .ok_or(crate::language::Msg("server.backup.no_named"))?
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        !volume_names.is_empty(),
        crate::language::Msg("server.backup.no_volume")
    );
    let mut pins = BTreeMap::new();
    let mut databases = 0;
    let mut excluded = Vec::new();
    for (name, id) in &images {
        ensure!(
            versions::image_id(id),
            crate::language::Msg("server.backup.saved_image")
        );
        let mounts =
            if let Some(container) = living.get(name) {
                let view = data::docker(&[
                    "container",
                    "inspect",
                    "--format",
                    r#"{{.Image}}|{{json .Mounts}}"#,
                    "--",
                    container,
                ])
                .await?;
                let (current, mounts) = view
                    .split_once('|')
                    .ok_or(crate::language::Msg("server.backup.match_volumes"))?;
                ensure!(current == id, crate::language::Msg("server.backup.pinned"));
                Some(serde_json::from_str::<Value>(mounts).map_err(|e| {
                    crate::language::Msg("server.backup.container_volumes").because(e)
                })?)
            } else {
                None
            };
        let image = versions::inspect("image", id)
            .await
            .map_err(|e| crate::language::Msg("server.backup.docker_image").because(e))?;
        platform(&image, id)?;
        for path in uncovered(
            &cfg.runtime(),
            &model["services"][name],
            &image,
            mounts.as_ref(),
        )? {
            if excluded.len() < 6 {
                excluded.push(Text {
                    key: "server.transfer.service_mount",
                    args: json!({"name":name,"path":path}),
                });
            }
        }
        let raw = field(&model["services"][name], "image");
        if data::database(raw).is_some() {
            databases += 1;
        }
        let fetch = image["RepoDigests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|v| {
                !matches!(plan.pull.get(name), Some(crate::compose::Pull::Never))
                    && digest_ref(v)
                    && crate::connections::registry::host(v)
                        == crate::connections::registry::host(raw)
            })
            .unwrap_or_default()
            .to_owned();
        pins.insert(
            name.to_owned(),
            Image {
                id: id.clone(),
                fetch,
                bytes: image["Size"].as_u64().unwrap_or_default(),
            },
        );
    }
    ensure!(
        excluded.is_empty(),
        crate::language::Text {
            key: "server.transfer.excluded",
            args: json!({"paths":data::mount_list(&excluded)}),
        }
    );
    recovery::quarantine(&mut model, &volume_names, &images)?;
    let (docker, compose, restic) = tools().await?;
    let mut volumes = BTreeMap::new();
    let mut stamps = BTreeMap::new();
    let key = cfg.runtime();
    let mut bytes = 0u64;
    for name in volume_names {
        let full = format!("{key}_{name}");
        let (stamp, path) = crate::uninstall::volume_stamp(&key, &full).await?;
        let size = output(
            program("/usr/bin/du")
                .args(["--summarize", "--bytes", "--one-file-system", "--"])
                .arg(&path),
            60,
            4096,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.estimate").because(e))?;
        let size = std::str::from_utf8(&size)?
            .split_whitespace()
            .next()
            .ok_or(crate::language::Msg("server.backup.no_size"))?
            .parse::<u64>()?;
        bytes = bytes
            .checked_add(size)
            .ok_or(crate::language::Msg("server.backup.too_large"))?;
        volumes.insert(name.clone(), size);
        stamps.insert(name, stamp);
    }
    let identity = crate::placement::identity(&app)?;
    let archive_hash = payload_hash(cfg, &yaml, &images)?;
    let stamp = digest(serde_json::to_vec(&(&archive_hash, &stamps, &pins))?);
    let free = crate::metrics::space(root)?.2;
    ensure!(
        free > bytes.saturating_mul(4).saturating_add(MIN_SPACE),
        crate::language::Msg("server.backup.source_space")
    );
    let info = Source {
        long_exports: long_exports(&request, &model, &living)?,
        registry_manifests,
        request,
        running: app.runtime.running,
        release: app.runtime.release.clone(),
        identity,
        stamp,
        archive_hash,
        version: if crate::dependencies::tag(&cfg.version) {
            cfg.version.clone()
        } else {
            String::new()
        },
        arch: std::env::consts::ARCH.into(),
        docker,
        compose,
        restic,
        service: cfg.service.clone(),
        template: cfg.template.clone(),
        builtin_revision: builtin_revision(cfg),
        image_tag: cfg.image_tag.clone(),
        vars: cfg.env.keys().cloned().collect(),
        domains: cfg.domains.clone(),
        publish: cfg.publish,
        original_ports: cfg.ports.clone(),
        port: cfg.port,
        local_port: private.ports.first().map_or(private.bind, |p| p.host),
        health: cfg.health.clone(),
        git: !cfg.repo.is_empty(),
        registries: cfg.connections.registries.len(),
        volumes,
        bytes,
        free,
        databases,
        custom_logging: cfg.log_rotation.is_some() || !plan.declared_logs.is_empty(),
        images: pins,
    };
    info.validate()?;
    // This same inventory runs when planning and again inside the export
    // lock. Refuse before Stop if a new writer appeared during preparation.
    data::check_live_sources(&key, &model, &living, &data::docker).await?;
    Ok(info)
}

pub(super) async fn ensure_empty(root: &Path, info: &Source) -> Result<u16> {
    let id = &info.request.target;
    let key = runtime::workload_id(id);
    let dir = runtime::state_dir(root, id);
    ensure!(
        !dir.join("active.json").try_exists()?
            && !dir.join("retained.json").try_exists()?
            && !dir.join(super::PENDING).try_exists()?,
        crate::language::Msg("server.backup.taken")
    );
    let names = data::docker(&[
        "volume",
        "ls",
        "--quiet",
        "--filter",
        &format!("name=^{key}_"),
    ])
    .await?;
    ensure!(
        names.is_empty(),
        crate::language::Msg("server.backup.foreign_volume")
    );
    let names = data::docker(&[
        "ps",
        "-aq",
        "--filter",
        &format!("label=com.docker.compose.project={key}"),
    ])
    .await?;
    ensure!(
        names.is_empty(),
        crate::language::Msg("server.backup.docker_project")
    );
    let direct = crate::gateway::engine(root)? == crate::gateway::Engine::None;
    let port = Method::Compose.host_port(info.port, info.local_port, direct);
    if port > 0 {
        ensure!(
            port >= 1024 && !matches!(port,8731..=8733|28731..=28732),
            crate::language::Msg("server.backup.local_port")
        );
        let all = runtime::reservations(root)?;
        ensure!(
            !all.iter().any(|r| r.host == port
                || r.published == port
                || r.ports
                    .iter()
                    .any(|p| p.protocol == Protocol::Tcp && p.host == port)),
            crate::language::Text {
                key: "server.checks.other_port",
                args: serde_json::json!({"port": port.to_string()})
            }
        );
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).map_err(|e| {
            Text {
                key: "server.transfer.busy_port",
                args: json!({"port":port.to_string()}),
            }
            .because(e)
        })?;
    }
    Ok(port)
}

pub(super) async fn destination(root: &Path, info: &Source, pull: bool) -> Result<Target> {
    info.validate_destination()?;
    let (docker, compose, restic) = tools().await?;
    let bind = ensure_empty(root, info).await?;
    let storage = data::docker(&["info", "--format", "{{.DockerRootDir}}"]).await?;
    let storage = Path::new(&storage);
    ensure!(
        storage.is_absolute() && storage.is_dir(),
        crate::language::Msg("server.backup.docker_store")
    );
    let mut free = crate::metrics::space(root)?
        .2
        .min(crate::metrics::space(storage)?.2);
    let mut missing = Vec::new();
    let mut required = info.bytes.saturating_mul(5).saturating_add(MIN_SPACE);
    for (name, img) in &info.images {
        if let Ok(local) = versions::inspect("image", &img.id).await {
            platform(&local, &img.id)?;
            continue;
        }
        ensure!(
            !img.fetch.is_empty(),
            crate::language::Text {
                key: "server.checks.restore_image",
                args: serde_json::json!({"id": &img.id[..19],"name": name.to_string()})
            }
        );
        required = required.saturating_add(img.bytes);
        missing.push(img);
    }
    ensure!(
        free > required,
        crate::language::Text {
            key: "server.checks.capacity",
            args: serde_json::json!({"mib": required / 1024 / 1024 + 1})
        }
    );
    let count = missing.len();
    if pull && !missing.is_empty() {
        for img in missing {
            versions::docker(&["image", "pull", "--quiet", "--", &img.fetch], 480)
                .await
                .map_err(|e| crate::language::Msg("server.backup.image_missing").because(e))?;
            platform(&versions::inspect("image", &img.id).await?, &img.id)?;
        }
        free = crate::metrics::space(root)?
            .2
            .min(crate::metrics::space(storage)?.2);
        ensure!(
            free > info.bytes.saturating_mul(5).saturating_add(MIN_SPACE),
            crate::language::Msg("server.backup.target_space")
        );
    }
    Ok(Target {
        transfer_v2: info.requires_v2(),
        transfer_v3: info.image_tag.is_some() || info.builtin_revision.is_some(),
        arch: std::env::consts::ARCH.into(),
        docker,
        compose,
        restic,
        missing: count,
        free,
        required,
        bind,
        proxy: crate::gateway::engine(root)?.as_str().into(),
        protected: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immich_preflight_requires_the_same_builtin_before_export() -> Result<()> {
        let yaml = crate::templates::source("immich")?;
        let prior = std::str::from_utf8(yaml)?.replace(
            "database:/var/lib/postgresql]",
            "database:/var/lib/postgresql/data]",
        );
        // In the other direction, a 0.19 source has no revision field.
        // Its volume check already excludes the anonymous PG19 mount.
        let pg = json!({"Config":{"Volumes":{"/var/lib/postgresql":{}}}});
        for (recipe, covered) in [(yaml, true), (prior.as_bytes(), false)] {
            let model: Value = serde_saphyr::from_slice(recipe)?;
            let missing = uncovered("site", &model["services"]["database"], &pg, None)?;
            assert_eq!(missing.is_empty(), covered);
        }
        let mut cfg: Config = serde_json::from_value(json!({
            "project":"site","instance":"prod","method":"compose","service":"app",
            "template":"immich","template_hash":digest(yaml),"source":"templates/immich/compose.yaml"
        }))?;
        let reviewed: Source = serde_json::from_value(json!({
            "request":{"id":"site:prod","target":"site:copy","bind":0,"moving":true,"protected":true},
            "running":true,"arch":std::env::consts::ARCH,"docker":"27","compose":"2.32","restic":"0.16",
            "service":"app","template":"immich","version":"4.0.1","builtin_revision":builtin_revision(&cfg),
            "vars":[],"domains":[],"original_ports":[],"publish":0,"port":2283,"local_port":0,"health":"",
            "git":false,"registries":0,"volumes":{"database":10},"bytes":10,"free":999999999u64,
            "databases":1,"release":"a".repeat(32),"identity":"c".repeat(64),"stamp":"d".repeat(64),
            "archive_hash":"e".repeat(64),"images":{"app":{"id":format!("sha256:{}","b".repeat(64)),"fetch":"","bytes":2048}}
        }))?;
        reviewed.validate_destination()?;
        let wire = reviewed.destination_payload()?;
        assert_eq!(wire["builtin_revision"], digest(yaml));
        assert!(wire.get("image_tag").is_none());
        let mut old = reviewed.clone();
        old.builtin_revision = Some(digest(prior));
        let denied = old.validate_destination().unwrap_err();
        assert_eq!(
            crate::problem::presentation(&denied).unwrap().key,
            "server.backup.template"
        );
        assert!(reviewed.unchanged(&old).is_err());
        assert!(old.unchanged(&reviewed).is_err());
        cfg.recipe = Some(crate::recipes::Signed {
            payload: String::new(),
            signature: String::new(),
        });
        old.builtin_revision = builtin_revision(&cfg);
        assert!(old.destination_payload()?.get("builtin_revision").is_none());
        assert!(reviewed.unchanged(&old).is_err());
        Ok(())
    }

    #[test]
    fn a_reviewed_image_selection_must_match_the_source_and_the_archive() -> Result<()> {
        let yaml = crate::templates::source("filebrowser")?;
        let id = format!("sha256:{}", "a".repeat(64));
        let pins = BTreeMap::from([("app".to_owned(), id.clone())]);
        let item: Deployment = serde_json::from_value(json!({
            "config":{"project":"site","instance":"prod","method":"compose","service":"app",
                "template":"filebrowser","template_hash":digest(yaml),"image_tag":"latest",
                "source":"templates/filebrowser/compose.yaml","port":8080},
            "runtime":{"release":"b".repeat(32),"template_image_id":id,
                "targets":["docker:site-app"],"running":true,"changed":42,"revision":""}
        }))?;
        let reviewed: Source = serde_json::from_value(json!({
            "request":{"id":"site:prod","target":"site:copy","bind":0,"moving":true,"protected":true},
            "running":true,"arch":std::env::consts::ARCH,"docker":"27","compose":"2.32","restic":"0.16",
            "service":"app","template":"filebrowser","version":"1","image_tag":"latest","vars":[],
            "domains":[],"original_ports":[],"publish":0,"port":8080,"local_port":0,"health":"",
            "git":false,"registries":0,"volumes":{"files":10},"bytes":10,"free":999999999u64,
            "databases":0,"release":item.runtime.release,"identity":"c".repeat(64),"stamp":"d".repeat(64),
            "archive_hash":payload_hash(&item.config, yaml, &pins)?,
            "images":{"app":{"id":id,"fetch":"","bytes":2048}}
        }))?;
        reviewed.validate()?;
        assert_eq!(reviewed.destination_payload()?["image_tag"], "latest");
        reviewed.validate_payload(&item, yaml, &pins)?;
        let mut stale = reviewed.clone();
        for tag in [None, Some("v2.63.23".to_owned())] {
            stale.image_tag = tag;
            assert!(reviewed.unchanged(&stale).is_err());
            assert!(stale.unchanged(&reviewed).is_err());
            assert!(stale.validate_payload(&item, yaml, &pins).is_err());
        }
        stale.image_tag = None;
        assert!(stale.destination_payload()?.get("image_tag").is_none());
        assert!(!stale.requires_v2());
        let mut changed = item.clone();
        changed.config.image_tag = None;
        assert!(reviewed.validate_payload(&changed, yaml, &pins).is_err());
        let wrong = BTreeMap::from([("app".to_owned(), format!("sha256:{}", "e".repeat(64)))]);
        assert!(reviewed.validate_payload(&item, yaml, &wrong).is_err());
        Ok(())
    }

    #[test]
    fn only_a_live_sql_copy_can_require_extended_dump_names() -> Result<()> {
        let mut request = Request {
            id: "site:prod".into(),
            target: "site:copy".into(),
            bind: 0,
            moving: false,
            protected: true,
        };
        for (engine, last_short) in [("postgres", 51), ("mariadb", 52)] {
            for width in [last_short, last_short + 1, 64] {
                let name = "s".repeat(width);
                let model = json!({"services": {&name:{"image":format!("{engine}:latest")}}});
                let running = BTreeMap::from([(name, "a".repeat(64))]);
                assert_eq!(
                    long_exports(&request, &model, &running)?.unwrap_or(false),
                    width > last_short
                );
                assert_eq!(long_exports(&request, &model, &BTreeMap::new())?, None);
                request.moving = true;
                assert_eq!(long_exports(&request, &model, &running)?, None);
                request.moving = false;
            }
        }
        let name = "w".repeat(64);
        let model =
            json!({"services": {&name:{"image":"site:stable"},"db":{"image":"postgres:17"}}});
        let running = BTreeMap::from([(name, "a".repeat(64)), ("db".into(), "b".repeat(64))]);
        assert_eq!(long_exports(&request, &model, &running)?, Some(false));
        Ok(())
    }

    #[test]
    fn distribution_metadata_does_not_hide_compose_v2_or_bypass_the_minimum_version() {
        for version in ["2.40.3+ds1-0ubuntu1~24.04.1", "v2.39.0", "2.0.0", "v5.0.2"] {
            assert!(supported_compose(version), "{version}");
        }
        for version in [
            "1.29.2+ds1-0ubuntu1~24.04.1",
            "v1.25.0",
            "2",
            "vv2.0.0",
            "2.1.~2",
            "2.0.0+",
            "2.0.0+invalid value",
            "unknown",
        ] {
            assert!(!supported_compose(version), "{version}");
        }
    }

    #[tokio::test]
    async fn moving_rechecks_the_running_database_and_all_volume_writers() -> Result<()> {
        // Compose expands the value on launch. Static mount coverage alone
        // cannot prove that the live cluster is inside the mounted directory.
        let source = b"services:\n  web:\n    image: site:stable\n    volumes: [files:/data]\n  pg:\n    image: library/postgres:17\n    environment:\n      PGDATA: ${DB_DIR:?}\n    volumes: [pages:/var/lib/postgresql/data]\nvolumes:\n  pages: {}\n  files: {}\n";
        let cfg: Config = serde_json::from_value(json!({
            "project":"site","instance":"prod","method":"compose","service":"web","source":"app.yaml",
            "env":{"DB_DIR":"/var/lib/postgresql/data/cluster"}
        }))?;
        let model = crate::compose::plan(source, &cfg, "review")?.model;
        let image = json!({"Config":{"Volumes":{"/var/lib/postgresql/data":{}}}});
        assert!(uncovered("site", &model["services"]["pg"], &image, None)?.is_empty());
        let web = "a".repeat(64);
        let pg = "b".repeat(64);
        let other = "c".repeat(64);
        let living = BTreeMap::from([("web".into(), web.clone()), ("pg".into(), pg.clone())]);
        let nested = "/var/lib/postgresql/data/cluster|12345";
        for (directory, writer, expected, reads) in [
            (nested, &pg, true, 3),
            ("/var/lib/postgresql/data-other|12345", &pg, false, 1),
            (nested, &other, false, 3),
            (nested, &pg, true, 3),
        ] {
            let count = std::cell::Cell::new(0);
            let run = async |args: &[&str]| {
                count.set(count.get() + 1);
                match args {
                    ["exec", id, "sh", "-ec", sql] => {
                        assert_eq!(*id, pg);
                        assert!(sql.contains("pg_control_system()"));
                        Ok(directory.to_owned())
                    }
                    [
                        "ps",
                        "--no-trunc",
                        "--filter",
                        "volume=site_files",
                        "--quiet",
                    ] => Ok(web.clone()),
                    [
                        "ps",
                        "--no-trunc",
                        "--filter",
                        "volume=site_pages",
                        "--quiet",
                    ] => Ok(writer.clone()),
                    _ => bail!("unexpected command in source preflight"),
                }
            };
            let result = data::check_live_sources("site", &model, &living, &run).await;
            assert_eq!(result.is_ok(), expected);
            assert_eq!(count.get(), reads);
            if let Err(error) = result {
                let reason = error.to_string();
                assert!(!reason.contains(directory));
                assert!(reason.contains(if writer == &other {
                    "Another container"
                } else {
                    "data directory"
                }));
            }
        }
        Ok(())
    }

    #[test]
    fn a_named_volume_does_not_cover_a_sibling_pgdata_directory() -> Result<()> {
        let image = json!({"Config":{"Volumes":{"/var/lib/postgresql/data":{}}}});
        let mounted = json!([{"Type":"volume","Name":"project_pages","Driver":"local",
            "Destination":"/var/lib/postgresql/data"}]);
        for spelling in [
            "postgres:17",
            "docker.io/postgres:17",
            "library/postgres:17",
        ] {
            for array in [true, false] {
                for (path, accepted) in [
                    ("/var/lib/postgresql/data", true),
                    ("/var/lib/postgresql/data/cluster", true),
                    ("/var/lib/postgresql/data-other", false),
                    ("/var/lib/postgresql/data/../elsewhere", false),
                    ("/opt/untracked", false),
                ] {
                    let env = if array {
                        json!([format!("PGDATA={path}")])
                    } else {
                        json!({"PGDATA":path})
                    };
                    let service = json!({"image":spelling,"environment":env,
                        "volumes":["pages:/var/lib/postgresql/data:rw"]});
                    for live in [None, Some(&mounted)] {
                        assert_eq!(
                            uncovered("project", &service, &image, live)?.is_empty(),
                            accepted,
                            "image={spelling}, array={array}, path={path}, running={}",
                            live.is_some()
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn missing_mounts_keep_only_safe_paths_and_translate_at_read_time() -> Result<()> {
        let service = json!({"image":"postgres:17","environment":{"PGDATA":"/outside"}});
        let image = json!({"Config":{"Volumes":{"/b":{}, "/a":{}, "/d":{}, "/c":{}, "private-value":{}, "/unsafe <detail>":{}}}});
        let paths = uncovered("project", &service, &image, None)?;
        assert_eq!(paths.len(), 6);
        let rows: Vec<_> = paths
            .iter()
            .map(|path| Text {
                key: "server.transfer.service_mount",
                args: json!({"name":"prod","path":path}),
            })
            .collect();
        for (key, args) in [
            (
                "server.transfer.excluded",
                json!({"paths":data::mount_list(&rows)}),
            ),
            (
                "server.transfer.missing_volumes",
                json!({"name":"prod","paths":data::mount_list(&paths)}),
            ),
        ] {
            let message = Text::from_server(&json!(Text { key, args })).unwrap();
            for (tag, marker) in [
                ("en", "unverified mount point"),
                ("ru", "неподтверждённая точка хранения"),
                ("de", "unbestätigter Einhängepunkt"),
            ] {
                let shown = message.render(crate::language::resolve("panel", tag));
                assert!(
                    shown.contains(marker) && shown.contains("PGDATA") && shown.contains("prod"),
                    "{shown}"
                );
                assert!(shown.find("/a").unwrap() < shown.find("/b").unwrap());
                assert!(
                    !shown.contains("private-value")
                        && !shown.contains("<detail>")
                        && !shown.contains("/outside")
                );
            }
        }
        Ok(())
    }

    #[test]
    fn every_service_must_cover_both_live_mounts_and_dockerfile_volumes() -> Result<()> {
        let pg = json!({"Config":{"Volumes":{"/var/lib/postgresql/data":{}}}});
        let anonymous = json!({"Type":"volume","Name":"unattached","Driver":"local","Destination":"/var/lib/postgresql/data"});
        let db = json!({"image":"postgres:17"});
        let auth = json!({"image":"demo","volumes":["uploads:/files"]});
        let existing = json!([{"Type":"volume","Driver":"local","Name":"project_uploads","Destination":"/files"}]);
        assert!(uncovered("project", &auth, &json!({"Config":{}}), Some(&existing))?.is_empty());
        for actual in [Some(json!([anonymous])), None] {
            let missing = uncovered("project", &db, &pg, actual.as_ref())?;
            assert!(
                missing
                    .iter()
                    .any(|entry| entry.english() == "/var/lib/postgresql/data")
            );
            let parent = json!({"image":"postgres:17","volumes":["data:/var/lib/postgresql"]});
            assert!(!uncovered("project", &parent, &pg, actual.as_ref())?.is_empty());
        }
        let pinned = json!({"image":"postgres:17","volumes":["data:/var/lib/postgresql/data:rw"]});
        let mut mounted = json!([anonymous]);
        assert!(!uncovered("project", &pinned, &pg, Some(&mounted))?.is_empty());
        mounted[0]["Name"] = json!("project_data");
        assert!(uncovered("project", &pinned, &pg, Some(&mounted))?.is_empty());
        assert!(uncovered("project", &pinned, &pg, None)?.is_empty());
        mounted[0]["Type"] = json!("bind");
        assert!(!uncovered("project", &pinned, &pg, Some(&mounted))?.is_empty());
        let stateless = json!({"image":"demo"});
        assert!(
            uncovered(
                "project",
                &stateless,
                &json!({"Config":{}}),
                Some(&Value::Null)
            )?
            .is_empty()
        );
        Ok(())
    }
    #[test]
    fn migrate_one_frozen_compose_without_reusing_publications_or_host_grants() -> Result<()> {
        let cfg: Config = serde_json::from_value(json!({
            "project":"store","instance":"prod","method":"compose","service":"web","source":"app.yaml",
            "repo":"https://git.example.test/team/demo","branch":"main","port":8080,
            "domains":["live.example.test"],"publish":19100,"connections":{"git":"opaque"},
            "env":{"PRIVATE":"must-stay-in-executor"},"ports":[{"host":15432,"target":5432,"public":true,"protocol":"tcp"}]
        }))?;
        let source=b"services:\n  web:\n    image: demo:1\n    volumes: [data:/data]\nvolumes:\n  data: {}\n";
        let mut req = Request {
            id: cfg.id(),
            target: "store:copy".into(),
            bind: 12444,
            moving: false,
            protected: true,
        };
        req.protected = false;
        assert!(req.validate().is_err());
        req.protected = true;
        let candidate = req.private_config(&cfg, source)?;
        assert_eq!(candidate.id(), "store:copy");
        assert_eq!(candidate.compose_yaml.as_bytes(), source);
        assert!(
            candidate.domains.is_empty() && candidate.publish == 0 && candidate.ports.is_empty()
        );
        assert_eq!(candidate.mappings(), ["127.0.0.1:12444:8080"]);
        assert!(candidate.repo.is_empty() && candidate.connections.is_empty());
        assert_eq!(candidate.env, cfg.env);
        let mut with_logs = cfg.clone();
        with_logs.log_rotation = Some(crate::containers::logs::Rotation {
            size_mib: 5,
            files: 7,
        });
        let moved = req.private_config(&with_logs, source)?;
        assert!(moved.log_rotation == with_logs.log_rotation);
        assert!(
            req.private_config(&cfg, b"services:\n  web:\n    build: .\n")
                .is_err()
        );
        for bind in [80, 8731, 28731] {
            req.bind = bind;
            assert!(req.validate().is_err());
        }
        req.bind = 0;
        for target in ["other:prod", "store:../foreign", "store:", "bad"] {
            req.target = target.into();
            assert!(req.validate().is_err());
        }
        let sha = format!("sha256:{}", "1".repeat(64));
        for key in ["app", "team/image", "ghcr.io/a/b", "quay.io/a/b"] {
            assert!(digest_ref(&format!("{key}@{sha}")));
        }
        for key in [
            "team/image:changing",
            "http://no",
            "localhost:8080/unknown",
            "127.0.0.1/app",
            "bad@allowed",
        ] {
            assert!(!digest_ref(&format!("{key}@{sha}")));
        }
        Ok(())
    }

    #[test]
    fn protected_local_database_port_can_be_reassigned_without_new_exposure() -> Result<()> {
        let raw = crate::templates::source("postgres")?;
        let cfg: Config = serde_json::from_value(json!({
            "project":"store","instance":"prod","method":"compose","service":"app","source":"templates/postgres/compose.yaml",
            "template":"postgres","template_hash":digest(raw),"env":{"POSTGRES_PASSWORD":crate::util::random_token(18)},
            "ports":[{"host":5432,"target":5432,"public":false,"protocol":"tcp"}]
        }))?;
        let req = Request {
            id: cfg.id(),
            target: "store:shadow".into(),
            bind: 25432,
            moving: true,
            protected: true,
        };
        let mut candidate = req.private_config(&cfg, raw)?;
        assert_eq!(candidate.mappings(), ["127.0.0.1:25432:5432/tcp"]);
        runtime::validate_received(&candidate)?;
        candidate.ports[0].public = true;
        assert!(runtime::validate_received(&candidate).is_err());
        candidate.ports[0].public = false;
        candidate.ports[0].target = 5433;
        assert!(runtime::validate_received(&candidate).is_err());
        candidate.ports[0].target = 5432;
        candidate.template.clear();
        candidate.template_hash.clear();
        candidate.source = "compose.yaml".into();
        assert!(runtime::validate_received(&candidate).is_err());
        assert!(req.private_config(&cfg, b"other recipe").is_err());
        Ok(())
    }
}
