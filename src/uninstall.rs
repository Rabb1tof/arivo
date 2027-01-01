//! Host-local removal. Never infer ownership from a display name or from the
//! unprivileged panel database. The root-owned deployment manifests and engine
//! labels must agree before the installer removes a workload.
use crate::{
    broker::{output, program},
    deploy::{Config, Deployment, Method},
    runtime::{APPS, read_limited, workload_id},
    util::{ident, print_line, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, IsTerminal, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[path = "removal_recovery.rs"]
pub(crate) mod recovery;
const ROOT: &str = "/var/lib/arivo-executor";
const CONFIG: &str = "/etc/arivo";
const HOME: &str = "/var/lib/arivo";
const SYSTEM: &str = "/etc/systemd/system";
const BINARY: &str = "/usr/local/bin/arivo";
const RETAINED: &str = "/var/lib/arivo-executor/kept-apps";
const UNITS: [(&str, &str); 8] = [
    (
        "arivo-ssh-config-recover.service",
        "Description=Arivo SSH configuration rollback on startup",
    ),
    (
        "arivo-network-recover.service",
        "Description=Arivo network rollback on startup",
    ),
    (
        "arivo-cert.timer",
        "Description=Daily Arivo certificate check",
    ),
    (
        "arivo-cert.service",
        "Description=Renew Arivo IP certificate",
    ),
    ("arivo.service", "Description=Arivo panel"),
    ("arivo-agent.service", "Description=Arivo agent"),
    (
        "arivo-broker.socket",
        "Description=Arivo local operation socket",
    ),
    (
        "arivo-broker@.service",
        "Description=Arivo single operation",
    ),
];

#[derive(Default)]
struct App {
    label: String,
    native: bool,
    docker: bool,
    compose: bool,
    volumes: BTreeSet<String>,
    networks: BTreeSet<String>,
    tags: BTreeSet<String>,
    images: BTreeMap<String, String>,
    releases: BTreeSet<String>,
    network_configs: BTreeMap<String, &'static str>,
    kept_work: BTreeSet<String>,
    kept_volumes: BTreeMap<String, String>,
    clones: BTreeSet<String>,
    copies: BTreeSet<String>,
    created_uid: Option<u32>,
}

// Keep only enough ownership information for a later explicit reinstall
// or purge. Never put env, command lines, Git credentials or keys here.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained {
    id: String,
    method: Method,
    template: String,
    uid: Option<u32>,
    work: BTreeSet<String>,
    volumes: BTreeMap<String, String>,
    pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    template_data: Option<TemplateData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removal: Option<recovery::Receipt>,
}

// Retained volumes still belong to the exact images that last used them.
// Keep only the selected tag, the immutable image IDs and a recipe digest.
// Never retain rendered variables, command lines or application keys.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TemplateData {
    tag: String,
    storage: String,
    #[serde(default)]
    images: BTreeMap<String, String>,
}

const RETAINED_DATA: crate::language::Msg = crate::language::Msg("server.installer.template_data");
const RETAINED_IMAGES: crate::language::Msg =
    crate::language::Msg("server.installer.reinstall_images");

impl TemplateData {
    // Releases predating retained.json kept the rendered Compose model.
    // A previous and proposed stack with no volumes cannot reuse app data.
    fn no_volumes(model: &Value) -> bool {
        model
            .get("volumes")
            .is_none_or(|v| v.as_object().is_some_and(serde_json::Map::is_empty))
            && model["services"].as_object().is_some_and(|services| {
                services.contains_key("app")
                    && services.values().all(|service| {
                        service
                            .get("image")
                            .and_then(Value::as_str)
                            .is_some_and(crate::deploy::image)
                            && service.get("volumes_from").is_none()
                            && service
                                .get("volumes")
                                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
                    })
            })
    }

    fn identity(cfg: &Config, source: &[u8]) -> Result<(String, String)> {
        let template = &cfg.template;
        let mut model: Value = serde_saphyr::from_slice(source)?;
        if let Some(tag) = &cfg.image_tag {
            crate::template_tags::apply(template, &mut model, tag)?;
        }
        crate::template_tags::check_group(template, &model)?;
        model
            .as_object_mut()
            .ok_or(RETAINED_DATA)?
            .remove("x-arivo");
        // Compare the unrendered recipe, including database images, PGDATA
        // and startup arguments. A manual reinstall has no verified upgrade
        // backup, even if a newer tag would otherwise be compatible.
        let meta = crate::template_tags::metadata(template, source, cfg.image_tag.as_deref())?;
        let tag = crate::util::text(&meta, "selected_tag")?;
        crate::template_tags::validate_tag(tag)?;
        Ok((
            tag.to_owned(),
            crate::util::digest(serde_json::to_vec(&model)?),
        ))
    }

    fn capture(root: &Path, item: &Deployment) -> Result<Self> {
        let source = crate::runtime::frozen_compose(root, item)?;
        let (tag, storage) = Self::identity(&item.config, &source)?;
        let images = crate::template_update::saved_images(root, item)?;
        Ok(Self {
            tag,
            storage,
            images,
        })
    }

    fn check(&self, cfg: &Config) -> Result<()> {
        ensure!(!self.images.is_empty(), RETAINED_DATA);
        let (tag, storage) = Self::identity(cfg, &crate::recipes::bytes(cfg)?)?;
        crate::template_tags::validate_tag(&self.tag)?;
        ensure!(
            self.tag == tag,
            crate::language::Text {
                key: "server.installer.reinstall_tag",
                args: serde_json::json!({"tag":self.tag}),
            }
        );
        ensure!(self.storage == storage, RETAINED_DATA);
        Ok(())
    }

    pub(crate) fn check_pins(&self, pins: &[crate::template_update::Pin]) -> Result<()> {
        ensure!(
            self.images.len() == pins.len()
                && pins.iter().all(|pin| self
                    .images
                    .get(&pin.service)
                    .is_some_and(|id| pin.target(id) == id)),
            RETAINED_IMAGES
        );
        Ok(())
    }

    pub(crate) fn check_images(&self, images: &BTreeMap<String, String>) -> Result<()> {
        ensure!(
            !self.images.is_empty() && self.images == *images,
            RETAINED_IMAGES
        );
        Ok(())
    }
}

pub(crate) fn retained_compatible_with_legacy(root: &Path, id: &str) -> Result<bool> {
    let path = crate::runtime::state_dir(root, id).join("retained.json");
    Ok(!regular(&path)?
        || Retained::read(&path, &workload_id(id))?
            .template_data
            .is_none())
}

impl Retained {
    fn read(path: &Path, key: &str) -> Result<Self> {
        let kept: Self = serde_json::from_slice(&read_limited(path, 1024 * 1024)?)?;
        let prefix = format!("{key}_");
        ensure!(
            workload_id(&kept.id) == key
                && kept.uid != Some(0)
                && kept.work.iter().all(|rel| release_name(rel))
                && (kept.method == Method::Compose || kept.volumes.is_empty())
                && kept.volumes.iter().all(|(name, stamp)| name
                    .strip_prefix(&prefix)
                    .is_some_and(|n| ident(n).is_ok())
                    && stamp.len() == 64
                    && stamp.bytes().all(|b| b.is_ascii_hexdigit())),
            crate::language::Msg("server.installer.data_owner")
        );
        Ok(kept)
    }

    fn compatible(&self, cfg: &Config, automatic: bool) -> Result<()> {
        ensure!(
            !self.pending,
            crate::language::Msg("server.installer.cleanup")
        );
        ensure!(
            !automatic
                && !cfg.automatic
                && cfg.id() == self.id
                && cfg.method == self.method
                && cfg.template == self.template,
            crate::language::Msg("server.installer.retained")
        );
        if !self.volumes.is_empty()
            && (self.template_data.is_some()
                || crate::template_tags::catalog_only(&self.template).is_none())
        {
            self.template_data
                .as_ref()
                .ok_or(RETAINED_DATA)?
                .check(cfg)?;
        }
        Ok(())
    }
}

pub(crate) fn check_reuse(
    root: &Path,
    cfg: &Config,
    automatic: bool,
) -> Result<Option<TemplateData>> {
    let dir = crate::runtime::state_dir(root, &cfg.id());
    require_reconciled(&dir)?;
    ensure!(
        !dir.join(crate::runtime::native_activation::PENDING)
            .try_exists()?,
        crate::language::Msg("server.installer.check_interrupted")
    );
    if dir.join("active.json").try_exists()? {
        return Ok(None);
    }
    let mut retained: Option<TemplateData> = None;
    let path = dir.join("retained.json");
    if regular(&path)? {
        let kept = Retained::read(&path, &cfg.runtime())?;
        kept.compatible(cfg, automatic)?;
        retained = kept.template_data;
        if let Some(uid) = kept.uid {
            ensure!(
                account(&cfg.runtime(), "/nonexistent")? == Some(uid),
                crate::language::Msg("server.installer.changed_owner")
            );
            let native = native_path(&cfg.runtime());
            if cfg.method == Method::Systemd && (native.is_symlink() || native.try_exists()?) {
                check_tree(&native)?;
                ensure!(
                    fs::symlink_metadata(native)?.uid() == uid,
                    crate::language::Msg("server.installer.changed_directory")
                );
            }
        }
    } else if regular(&dir.join("removed"))? {
        // Earlier versions kept entire release manifests after a removal.
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path().join("manifest.json");
            if regular(&path)? {
                let old: Deployment = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)?;
                ensure!(
                    !automatic
                        && !cfg.automatic
                        && old.config.id() == cfg.id()
                        && old.config.method == cfg.method
                        && old.config.template == cfg.template,
                    crate::language::Msg("server.installer.name")
                );
                if crate::template_tags::catalog_only(&old.config.template).is_none() {
                    ensure!(
                        release_name(&old.runtime.release)
                            && entry.file_name() == old.runtime.release.as_str(),
                        RETAINED_DATA
                    );
                    let model = entry.path().join("compose.json");
                    if regular(&model)?
                        && TemplateData::no_volumes(&serde_json::from_slice(&read_limited(
                            &model,
                            1024 * 1024,
                        )?)?)
                        && TemplateData::no_volumes(&serde_saphyr::from_slice(
                            &crate::recipes::bytes(cfg)?,
                        )?)
                    {
                        continue;
                    }
                    ensure!(
                        !old.config.template_hash.is_empty()
                            || entry.path().join("template.yaml").try_exists()?,
                        RETAINED_DATA
                    );
                    let proof =
                        TemplateData::capture(root, &old).map_err(|e| RETAINED_DATA.because(e))?;
                    proof.check(cfg)?;
                    if let Some(first) = &retained {
                        first.check_images(&proof.images)?;
                    }
                    retained = Some(proof);
                }
            }
        }
    }
    Ok(retained)
}

fn release_name(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) async fn check_retained_volumes(root: &Path, cfg: &Config) -> Result<()> {
    let path = crate::runtime::state_dir(root, &cfg.id()).join("retained.json");
    if regular(&path)? {
        let key = cfg.runtime();
        let kept = Retained::read(&path, &key)?;
        for (name, stamp) in kept.volumes {
            ensure!(
                volume_stamp(&key, &name).await?.0 == stamp,
                crate::language::Text {
                    key: "server.removal.saved",
                    args: serde_json::json!({"name":name})
                }
            );
        }
    }
    Ok(())
}

fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(
                m.is_file(),
                crate::language::Text {
                    key: "server.removal.regular",
                    args: serde_json::json!({"path":path.display().to_string()})
                }
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn root_directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0,
        crate::language::Text {
            key: "server.removal.owner",
            args: serde_json::json!({"path":path.display().to_string()})
        }
    );
    Ok(())
}

fn generated_name(name: &str) -> bool {
    name.strip_prefix("arivo-")
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn unit_owned(path: &Path, marker: &str) -> Result<bool> {
    if !regular(path)? {
        return Ok(false);
    }
    let m = fs::metadata(path)?;
    ensure!(
        m.uid() == 0
            && m.mode() & 0o022 == 0
            && fs::read_to_string(path)?.lines().any(|v| v == marker),
        crate::language::Text {
            key: "server.removal.unit",
            args: serde_json::json!({"path":path.display().to_string()})
        }
    );
    Ok(true)
}

impl App {
    fn register(&mut self, key: &str, cfg: &Config, release: &str) -> Result<()> {
        ensure!(
            generated_name(key)
                && cfg.runtime() == key
                && self.label == cfg.id()
                && release.len() == 32
                && release.bytes().all(|b| b.is_ascii_hexdigit()),
            crate::language::Text {
                key: "server.removal.manifest",
                args: serde_json::json!({"key":key})
            }
        );
        match cfg.method {
            Method::Systemd => self.native = true,
            Method::Docker => {
                self.docker = true;
                self.tags.insert(format!("{key}:{}", &release[..12]));
            }
            Method::Compose => self.compose = true,
        }
        if cfg.method == Method::Systemd && cfg.repo.is_empty() {
            self.copies.insert(release.into());
        } else if cfg.method != Method::Systemd && !cfg.repo.is_empty() {
            self.clones.insert(release.into());
        }
        Ok(())
    }
    fn compose_assets(&mut self, key: &str, rel: &str, model: &Value) -> Result<()> {
        ensure!(
            rel.len() == 32 && rel.bytes().all(|b| b.is_ascii_hexdigit()),
            crate::language::Msg("server.installer.invalid_release")
        );
        let services = model["services"]
            .as_object()
            .ok_or(crate::language::Msg("server.installer.compose"))?;
        for (service, value) in services {
            ident(service)?;
            let tag = format!("{key}-{}:{}", service.to_lowercase(), &rel[..12]);
            ensure!(
                value["image"] == tag
                    && value["labels"]["io.arivo.instance"] == key
                    && value["labels"]["io.arivo.release"] == rel[..12],
                crate::language::Text {
                    key: "server.removal.service",
                    args: serde_json::json!({"service":service})
                }
            );
            self.tags.insert(tag);
        }
        // Authorize only the generated file mounted by this exact release.
        // A failed Compose start may not have an active manifest yet.
        let mount = &model["services"]["dns"]["configs"][0];
        if model["services"]["app"]["network_mode"] == "service:dns"
            && mount["target"] == "/etc/coredns/Corefile"
            && let Some(source) = mount["source"].as_str()
            && model["configs"][source]["file"] == "./Corefile"
        {
            self.network_configs.insert(rel.into(), "Corefile");
        }
        let mount = &model["services"]["app"]["configs"][0];
        if services.len() == 1
            && mount["target"] == "/etc/headscale/config.yaml"
            && let Some(source) = mount["source"].as_str()
            && model["configs"][source]["file"] == "./headscale.yaml"
        {
            self.network_configs.insert(rel.into(), "headscale.yaml");
        }
        if let Some(volumes) = model["volumes"].as_object() {
            for (name, options) in volumes {
                ident(name)?;
                ensure!(
                    options.is_null() || options.as_object().is_some_and(|o| o.is_empty()),
                    crate::language::Msg("server.installer.foreign_volume")
                );
                self.volumes.insert(format!("{key}_{name}"));
            }
        }
        self.networks.insert(format!("{key}_default"));
        if let Some(networks) = model["networks"].as_object() {
            for (name, options) in networks {
                ident(name)?;
                ensure!(
                    options.is_null() || options.as_object().is_some_and(|o| o.is_empty()),
                    crate::language::Msg("server.installer.foreign_network")
                );
                self.networks.insert(format!("{key}_{name}"));
            }
        }
        self.compose = true;
        Ok(())
    }
}

fn inventory(base: &Path, only: Option<&str>) -> Result<BTreeMap<String, App>> {
    let mut apps = BTreeMap::new();
    if !base.is_symlink() && !base.try_exists()? {
        return Ok(apps);
    }
    root_directory(base)?;
    for item in fs::read_dir(base)? {
        let item = item?;
        let key = item.file_name().to_string_lossy().to_string();
        if only.is_some_and(|target| target != key) {
            continue;
        }
        ensure!(
            generated_name(&key) && item.file_type()?.is_dir(),
            crate::language::Msg("server.installer.unknown")
        );
        let dir = item.path();
        root_directory(&dir)?;
        let mut app = App::default();
        let kept = dir.join("retained.json");
        if regular(&kept)? {
            let retained = Retained::read(&kept, &key)?;
            app.label = retained.id;
            app.kept_work = retained.work;
            app.volumes.extend(retained.volumes.keys().cloned());
            app.kept_volumes = retained.volumes;
            match retained.method {
                Method::Systemd => app.native = true,
                Method::Docker => app.docker = true,
                Method::Compose => app.compose = true,
            }
        }
        let account_file = dir.join("account.uid");
        if regular(&account_file)? {
            let uid = String::from_utf8(read_limited(&account_file, 32)?)?.parse::<u32>()?;
            ensure!(uid > 0, crate::language::Msg("server.installer.app_owner"));
            app.created_uid = Some(uid);
        }
        let receipt = dir.join("owner");
        if regular(&receipt)? {
            let text = String::from_utf8(read_limited(&receipt, 256)?)?;
            let (id, kind) = text
                .split_once('\n')
                .ok_or(crate::language::Msg("server.installer.instance"))?;
            ensure!(
                workload_id(id) == key
                    && id.split_once(':').is_some_and(
                        |(project, instance)| ident(project).is_ok() && ident(instance).is_ok()
                    ),
                crate::language::Text {
                    key: "server.removal.wrong_owner",
                    args: serde_json::json!({"key":key})
                }
            );
            ensure!(
                app.label.is_empty() || app.label == id,
                crate::language::Msg("server.installer.retained_owner")
            );
            app.label = id.to_owned();
            match kind {
                "systemd" => app.native = true,
                "docker" => app.docker = true,
                "compose" => app.compose = true,
                _ => bail!(crate::language::Text {
                    key: "server.removal.method",
                    args: serde_json::json!({"key":key})
                }),
            }
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let rel = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let manifest = if rel == "active.json" {
                path.clone()
            } else if entry.file_type()?.is_dir() {
                ensure!(
                    release_name(&rel),
                    crate::language::Text {
                        key: "server.removal.release",
                        args: serde_json::json!({"key":key})
                    }
                );
                root_directory(&path)?;
                app.releases.insert(rel.clone());
                app.images
                    .extend(crate::containers::release_images(&path, &key, &rel)?);
                let compose = path.join("compose.json");
                if regular(&compose)? {
                    app.compose_assets(
                        &key,
                        &rel,
                        &serde_json::from_slice(&read_limited(&compose, 1024 * 1024)?)?,
                    )?;
                }
                path.join("manifest.json")
            } else if matches!(
                rel.as_str(),
                "owner" | "removed" | "retained.json" | "account.uid" | "outline-identity.json"
            ) && regular(&path)?
            {
                continue;
            } else {
                bail!(crate::language::Text {
                    key: "server.removal.file",
                    args: serde_json::json!({"path":dir.display().to_string()})
                })
            };
            if !regular(&manifest)? {
                continue;
            }
            let d: Deployment = serde_json::from_slice(&read_limited(&manifest, 1024 * 1024)?)?;
            ident(&d.config.project)?;
            ident(&d.config.instance)?;
            if rel != "active.json" {
                ensure!(
                    d.runtime.release == rel,
                    crate::language::Text {
                        key: "server.removal.release_path",
                        args: serde_json::json!({"key":key})
                    }
                )
            }
            if app.label.is_empty() {
                app.label = d.config.id()
            }
            app.register(&key, &d.config, &d.runtime.release)?;
        }
        if app.label.is_empty() && app.releases.is_empty() && regular(&dir.join("removed"))? {
            // A tombstone is only for reconciliation with the panel.
            continue;
        }
        // Old failed builds without a manifest have no verified identity.
        // Leave the label empty until display, never use translated text as an ID.
        apps.insert(key, app);
    }
    Ok(apps)
}

async fn docker(args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(
        output(program("/usr/bin/docker").args(args), 90, 2 * 1024 * 1024)
            .await
            .map_err(|e| crate::language::Msg("server.installer.docker_reply").because(e))?,
    )?)
}

#[derive(Default)]
struct Objects {
    containers: Vec<String>,
    running: Vec<String>,
    networks: BTreeMap<String, String>,
    volumes: Vec<String>,
    volume_stamps: BTreeMap<String, String>,
    mountpoints: Vec<PathBuf>,
    tags: BTreeMap<String, String>,
}

fn check_container(
    item: &Deployment,
    app: &App,
    name: &str,
    owner: &str,
    project: &str,
    details: &str,
) -> Result<bool> {
    let key = item.config.runtime();
    ensure!(
        owner == key
            && item
                .runtime
                .targets
                .iter()
                .any(|target| target.strip_prefix("docker:") == Some(name)),
        crate::language::Msg("server.installer.container_owner")
    );
    let cols = details.trim().split('|').collect::<Vec<_>>();
    let [image, service, release, running] = cols.as_slice() else {
        bail!(crate::language::Msg("server.installer.description"));
    };
    let version = item
        .runtime
        .release
        .get(..12)
        .ok_or(crate::language::Msg("server.ops.invalid_release"))?;
    let tag = match item.config.method {
        Method::Docker if name == key => format!("{key}:{version}"),
        Method::Compose if project == key && *release == version => {
            ident(service)?;
            format!("{key}-{}:{version}", service.to_ascii_lowercase())
        }
        _ => bail!(crate::language::Msg("server.installer.mismatch")),
    };
    ensure!(
        app.tags.contains(&tag) && app.images.get(&tag).is_some_and(|id| id == image),
        crate::language::Msg("server.installer.manifest")
    );
    Ok(running.parse()?)
}

fn compose_label(value: &Value, key: &str, name: &str, kind: &str) -> Result<()> {
    let suffix = name
        .strip_prefix(&format!("{key}_"))
        .ok_or(crate::language::Msg("server.installer.resource"))?;
    ident(suffix)?;
    ensure!(
        value["Name"] == name
            && value["Labels"]["com.docker.compose.project"] == key
            && value["Labels"][format!("com.docker.compose.{kind}")] == suffix,
        crate::language::Text {
            key: "server.removal.docker",
            args: serde_json::json!({"name":name})
        }
    );
    Ok(())
}

pub(crate) fn volume_identity(v: &Value, key: &str, name: &str) -> Result<(String, PathBuf)> {
    compose_label(v, key, name, "volume")?;
    local_volume(v, name)
}
pub(crate) fn local_volume(v: &Value, name: &str) -> Result<(String, PathBuf)> {
    ensure!(
        v["Name"] == name
            && v["Driver"] == "local"
            && v["Scope"] == "local"
            && (v["Options"].is_null() || v["Options"].as_object().is_some_and(|o| o.is_empty())),
        crate::language::Text {
            key: "server.removal.storage",
            args: serde_json::json!({"name":name})
        }
    );
    let path = Path::new(crate::util::text(v, "Mountpoint")?);
    ensure!(
        path.is_absolute()
            && path.file_name().is_some_and(|n| n == "_data")
            && path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n == name)
            && v["CreatedAt"].as_str().is_some_and(|ts| !ts.is_empty()),
        crate::language::Text {
            key: "server.removal.volume_path",
            args: serde_json::json!({"name":name})
        }
    );
    let stamp = crate::util::digest(serde_json::to_vec(&(
        &v["Name"],
        &v["CreatedAt"],
        &v["Mountpoint"],
        &v["Labels"],
    ))?);
    Ok((stamp, path.to_owned()))
}

pub(crate) async fn volume_stamp(key: &str, name: &str) -> Result<(String, PathBuf)> {
    let raw = docker(&["volume", "inspect", "--format", "{{json .}}", name]).await?;
    let (stamp, path) = volume_identity(&serde_json::from_str(&raw)?, key, name)?;
    ensure!(
        path.canonicalize()? == path,
        crate::language::Text {
            key: "server.removal.redirect",
            args: serde_json::json!({"name":name})
        }
    );
    check_tree(&path)?;
    Ok((stamp, path))
}

impl Objects {
    async fn discover(
        apps: &BTreeMap<String, App>,
        selected: Option<(&Deployment, bool)>,
    ) -> Result<Self> {
        let mut out = Self::default();
        if !apps.values().any(|a| a.docker || a.compose) {
            return Ok(out);
        }
        // Include unlabelled containers: a replacement with an expected
        // name is an ownership conflict, not evidence that the old one left.
        let format = "{{.ID}}|{{.Names}}|{{.Label \"io.arivo.instance\"}}|{{.Label \"com.docker.compose.project\"}}";
        let items = if selected.is_some() {
            docker(&["ps", "--all", "--no-trunc", "--format", format]).await?
        } else {
            docker(&[
                "ps",
                "--all",
                "--no-trunc",
                "--filter",
                "label=io.arivo.instance",
                "--format",
                format,
            ])
            .await?
        };
        for row in items.lines() {
            let cols = row.split('|').collect::<Vec<_>>();
            let [id, name, key, compose] = cols.as_slice() else {
                bail!(crate::language::Msg("server.installer.inventory"))
            };
            if let Some((item, _)) = selected {
                let expected = item.config.runtime();
                if *key == expected
                    || *compose == expected
                    || *name == expected
                    || item
                        .runtime
                        .targets
                        .iter()
                        .any(|t| t.strip_prefix("docker:") == Some(*name))
                {
                    ensure!(
                        *key == expected,
                        crate::language::Msg("server.installer.container")
                    );
                }
            }
            let Some(app) = apps.get(*key) else { continue };
            ensure!(
                id.len() == 64
                    && id.bytes().all(|c| c.is_ascii_hexdigit())
                    && (app.docker && name == key || app.compose && compose == key),
                crate::language::Text {
                    key: "server.removal.container",
                    args: serde_json::json!({"name":name})
                }
            );
            if let Some((item, _)) = selected {
                let details=docker(&["container","inspect","--format",
                    r#"{{.Image}}|{{index .Config.Labels "com.docker.compose.service"}}|{{index .Config.Labels "io.arivo.release"}}|{{.State.Running}}"#,id]).await?;
                if check_container(item, app, name, key, compose, &details)? {
                    out.running.push((*id).into());
                }
            }
            out.containers.push((*id).into());
        }
        let images = docker(&[
            "image",
            "ls",
            "--no-trunc",
            "--format",
            "{{.Repository}}:{{.Tag}} {{.ID}}",
        ])
        .await?;
        for (key, app) in apps {
            for (tag, id) in images.lines().filter_map(|line| line.split_once(' ')) {
                if app.tags.contains(tag)
                    && app.images.get(tag).is_some_and(|expected| expected == id)
                {
                    out.tags.insert(tag.into(), id.into());
                }
            }
            if app.compose {
                let filter = format!("label=com.docker.compose.project={key}");
                let list = if selected.is_some() {
                    docker(&["volume", "ls", "--format", "{{.Name}}"]).await?
                } else {
                    docker(&["volume", "ls", "--filter", &filter, "--format", "{{.Name}}"]).await?
                };
                for name in list.lines().filter(|v| app.volumes.contains(*v)) {
                    if selected.is_some() || app.kept_volumes.contains_key(name) {
                        let (stamp, mount) = volume_stamp(key, name).await?;
                        ensure!(
                            app.kept_volumes.get(name).is_none_or(|old| old == &stamp),
                            crate::language::Text {
                                key: "server.removal.replaced",
                                args: serde_json::json!({"name":name})
                            }
                        );
                        out.volume_stamps.insert(name.into(), stamp);
                        if selected.is_some_and(|(_, purge)| !purge) {
                            out.volumes.push(name.into());
                            continue;
                        }
                        out.mountpoints.push(mount);
                    }
                    let users = docker(&[
                        "ps",
                        "--all",
                        "--no-trunc",
                        "--filter",
                        &format!("volume={name}"),
                        "--quiet",
                    ])
                    .await?;
                    ensure!(
                        users
                            .lines()
                            .all(|id| out.containers.iter().any(|ours| ours == id)),
                        crate::language::Text {
                            key: "server.removal.shared_volume",
                            args: serde_json::json!({"name":name})
                        }
                    );
                    out.volumes.push(name.into());
                }
                let networks = if selected.is_some() {
                    docker(&["network", "ls", "--format", "{{.Name}}"]).await?
                } else {
                    docker(&[
                        "network",
                        "ls",
                        "--filter",
                        &filter,
                        "--format",
                        "{{.Name}}",
                    ])
                    .await?
                };
                for name in networks.lines().filter(|v| app.networks.contains(*v)) {
                    if let Some((_, purge)) = selected {
                        let raw =
                            docker(&["network", "inspect", "--format", "{{json .}}", name]).await?;
                        let v: Value = serde_json::from_str(&raw)?;
                        compose_label(&v, key, name, "network")?;
                        ensure!(
                            v["Driver"] == "bridge" && v["Scope"] == "local",
                            crate::language::Msg("server.installer.network")
                        );
                        if v["Containers"]
                            .as_object()
                            .is_some_and(|m| m.keys().any(|id| !out.containers.contains(id)))
                        {
                            ensure!(
                                !purge,
                                crate::language::Text {
                                    key: "server.removal.network",
                                    args: serde_json::json!({"name":name})
                                }
                            );
                            continue;
                        }
                        let id = crate::util::text(&v, "Id")?;
                        ensure!(
                            id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
                            crate::language::Msg("server.installer.network_id")
                        );
                        out.networks.insert(name.into(), id.into());
                        continue;
                    }
                    let members = docker(&[
                        "network",
                        "inspect",
                        "--format",
                        "{{range $id, $_ := .Containers}}{{$id}} {{end}}",
                        name,
                    ])
                    .await?;
                    ensure!(
                        members
                            .split_whitespace()
                            .all(|id| out.containers.iter().any(|ours| ours == id)),
                        crate::language::Text {
                            key: "server.removal.network",
                            args: serde_json::json!({"name":name})
                        }
                    );
                    out.networks.insert(name.into(), name.into());
                }
            }
        }
        Ok(out)
    }
    async fn purge(&self) -> Result<()> {
        for id in &self.containers {
            docker(&["container", "rm", "--force", "--volumes", id]).await?;
        }
        for name in self.networks.values() {
            docker(&["network", "rm", name]).await?;
        }
        for name in &self.volumes {
            docker(&["volume", "rm", name]).await?;
        }
        crate::containers::remove_release_tags(&self.tags).await?;
        Ok(())
    }
}

fn remove_file(path: &Path) -> Result<()> {
    if regular(path)? {
        fs::remove_file(path)?;
    }
    Ok(())
}
pub(crate) fn check_tree(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
        Ok(meta) => {
            ensure!(
                meta.is_dir(),
                crate::language::Text {
                    key: "server.removal.directory",
                    args: serde_json::json!({"path":path.display().to_string()})
                }
            );
            let mounts = fs::read_to_string("/proc/self/mountinfo")?;
            for entry in mounts
                .lines()
                .filter_map(|s| s.split_ascii_whitespace().nth(4))
            {
                let mount = entry
                    .replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\012", "\n")
                    .replace("\\134", "\\");
                ensure!(
                    !Path::new(&mount).starts_with(path),
                    crate::language::Text {
                        key: "server.removal.mount",
                        args: serde_json::json!({"path":path.display().to_string()})
                    }
                );
            }
        }
    }
    Ok(())
}
pub(crate) fn purge_tree(path: &Path) -> Result<()> {
    check_tree(path)?;
    if path.try_exists()? {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}
async fn remove_unit(name: &str) -> Result<()> {
    let path = Path::new(SYSTEM).join(name);
    if !regular(&path)? {
        return Ok(());
    }
    if name != "arivo-broker@.service" {
        let args = if name == "arivo-cert.service" {
            vec!["stop", name]
        } else {
            vec!["disable", "--now", name]
        };
        output(program("/usr/bin/systemctl").args(args), 60, 8192)
            .await
            .map_err(|e| {
                crate::language::Text {
                    key: "server.removal.stop",
                    args: serde_json::json!({"name":name}),
                }
                .because(e)
            })?;
    }
    fs::remove_file(path)?;
    Ok(())
}
fn account(name: &str, home: &str) -> Result<Option<u32>> {
    let users = fs::read_to_string("/etc/passwd")?;
    let Some(entry) = users
        .lines()
        .find(|line| line.starts_with(&format!("{name}:")))
    else {
        return Ok(None);
    };
    let fields = entry.split(':').collect::<Vec<_>>();
    ensure!(
        fields.get(5) == Some(&home) && fields.get(6) == Some(&"/usr/sbin/nologin"),
        crate::language::Text {
            key: "server.removal.account",
            args: serde_json::json!({"name":name})
        }
    );
    let uid: u32 = fields[2].parse()?;
    ensure!(uid != 0, crate::language::Msg("server.installer.app_owner"));
    Ok(Some(uid))
}
async fn remove_user(name: &str, home: &str) -> Result<()> {
    if account(name, home)?.is_some() {
        output(program("/usr/sbin/userdel").args(["--", name]), 30, 8192)
            .await
            .map_err(|e| {
                crate::language::Text {
                    key: "server.removal.delete_user",
                    args: serde_json::json!({"name":name}),
                }
                .because(e)
            })?;
    }
    Ok(())
}
fn native_path(key: &str) -> PathBuf {
    Path::new("/var/lib").join(key)
}
fn preflight(apps: &BTreeMap<String, App>) -> Result<()> {
    if Path::new(APPS).is_symlink() || Path::new(APPS).try_exists()? {
        root_directory(Path::new(APPS))?
    }
    for (key, app) in apps {
        let unit = Path::new(SYSTEM).join(format!("{key}.service"));
        if unit_owned(&unit, "# Managed by Arivo")? {
            let text = fs::read_to_string(&unit)?;
            ensure!(
                app.native && text.lines().any(|line| line == format!("User={key}")),
                crate::language::Text {
                    key: "server.removal.foreign",
                    args: serde_json::json!({"key":key})
                }
            );
        }
        let work = Path::new(APPS).join(key);
        if work.is_symlink() || work.try_exists()? {
            root_directory(&work)?;
            check_tree(&work)?;
        }
        let data = native_path(key);
        let uid = account(key, "/nonexistent")?;
        if data.is_symlink() || data.try_exists()? {
            check_tree(&data)?;
            ensure!(
                app.native && uid == Some(fs::symlink_metadata(&data)?.uid()),
                crate::language::Text {
                    key: "server.removal.data",
                    args: serde_json::json!({"path":data.display().to_string()})
                }
            );
        }
    }
    Ok(())
}
// A per-instance removal must not infer ownership of arbitrary children in
// the application root. The workload may write inside its release only.
fn work_data(work: &Path, app: &App, uid: Option<u32>) -> Result<BTreeSet<String>> {
    let mut keep = BTreeSet::new();
    if !work.try_exists()? {
        return Ok(keep);
    }
    for entry in fs::read_dir(work)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if let Some(rel) = name.strip_suffix(".sh") {
            ensure!(
                app.native
                    && app.releases.contains(rel)
                    && meta.is_file()
                    && meta.uid() == 0
                    && meta.mode() & 0o022 == 0,
                crate::language::Msg("server.installer.launch_file")
            );
            continue;
        }
        ensure!(
            meta.is_dir()
                && (app.releases.contains(&name) || app.kept_work.contains(&name))
                && uid == Some(meta.uid()),
            crate::language::Msg("server.installer.work_owner")
        );
        // A container's Git checkout is build input, not a bind mount. A
        // native service can also keep its own files in its working tree.
        for file in fs::read_dir(&path)? {
            let file = file?;
            if app.clones.contains(&name)
                && file.file_name() == "repo"
                && file.file_type()?.is_dir()
            {
                continue;
            }
            if app.copies.contains(&name)
                && file.file_name() == "app"
                && file.file_type()?.is_file()
                && file.metadata()?.mode() & 0o777 == 0o500
            {
                continue;
            }
            keep.insert(name.clone());
            break;
        }
    }
    Ok(keep)
}

fn check_control(dir: &Path, app: &App) -> Result<()> {
    check_tree(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            for file in fs::read_dir(entry.path())? {
                let file = file?;
                let meta = file.metadata()?;
                ensure!(
                    (matches!(
                        file.file_name().to_str(),
                        Some(
                            "manifest.json"
                                | "command"
                                | "environment"
                                | "env"
                                | "image"
                                | "compose-images.json"
                                | "template.yaml"
                                | "compose-source.yaml"
                                | "components.json"
                                | "compose.json"
                                | "outline.crt"
                                | "outline.key"
                        )
                    ) || (entry
                        .file_name()
                        .to_str()
                        .and_then(|rel| app.network_configs.get(rel))
                        .is_some_and(|name| file.file_name() == *name)
                        && meta.mode() & 0o777 == 0o444))
                        && meta.is_file()
                        && meta.uid() == 0
                        && meta.mode() & 0o022 == 0,
                    crate::language::Msg("server.installer.foreign_file")
                );
            }
        } else {
            let meta = entry.metadata()?;
            ensure!(
                meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
                crate::language::Msg("server.installer.instance_files")
            );
        }
    }
    ensure!(
        !app.releases.is_empty(),
        crate::language::Msg("server.installer.release_files")
    );
    Ok(())
}

// A bind into another container lives in its mount namespace, outside
// /proc/self/mountinfo. Check both direct binds and named volume sources.
fn check_sources(paths: &[PathBuf], mounts: &Value) -> Result<()> {
    if mounts.is_null() {
        return Ok(());
    }
    for mount in mounts
        .as_array()
        .ok_or(crate::language::Msg("server.installer.mounts"))?
    {
        let Some(source) = mount["Source"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        check_source(paths, Path::new(source))?;
    }
    Ok(())
}

fn check_source(paths: &[PathBuf], source: &Path) -> Result<()> {
    let canonical = source.canonicalize().unwrap_or_else(|_| source.to_owned());
    for candidate in [source, &canonical] {
        ensure!(
            paths
                .iter()
                .all(|p| !candidate.starts_with(p) && !p.starts_with(candidate)),
            crate::language::Msg("server.installer.shared")
        );
    }
    Ok(())
}

fn check_peer(objects: &mut Objects, paths: &[PathBuf], purge: bool, peer: &Value) -> Result<()> {
    check_sources(paths, &peer["mounts"])?;
    // Docker network inspect only reports live endpoints. An exited or
    // never-started container can still need that network on its next start.
    let attached = peer["networks"].as_object();
    ensure!(
        attached.is_some() || peer["networks"].is_null(),
        crate::language::Msg("server.installer.networks")
    );
    let mode = peer["mode"].as_str().unwrap_or_default();
    let shared = |name: &str, id: &str| {
        mode == name
            || mode == id
            || attached.is_some_and(|networks| {
                networks.contains_key(name) || networks.values().any(|net| net["NetworkID"] == id)
            })
    };
    if purge {
        ensure!(
            !objects.networks.iter().any(|(name, id)| shared(name, id)),
            crate::language::Msg("server.installer.needed")
        );
    } else {
        objects.networks.retain(|name, id| !shared(name, id));
    }
    Ok(())
}

async fn check_foreign_mounts(objects: &mut Objects, paths: &[PathBuf], purge: bool) -> Result<()> {
    if objects.networks.is_empty()
        && objects.containers.is_empty()
        && objects.mountpoints.is_empty()
        && !Path::new("/var/run/docker.sock").try_exists()?
    {
        return Ok(());
    }
    let rows = docker(&["ps", "--all", "--quiet", "--no-trunc"]).await?;
    let ids: Vec<_> = rows
        .lines()
        .filter(|id| !objects.containers.iter().any(|ours| ours == id))
        .collect();
    for batch in ids.chunks(64) {
        ensure!(
            batch
                .iter()
                .all(|id| id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit())),
            crate::language::Msg("server.installer.unknown_container")
        );
        let mut args = vec![
            "container",
            "inspect",
            "--format",
            r#"{"mounts":{{json .Mounts}},"networks":{{json .NetworkSettings.Networks}},"mode":{{json .HostConfig.NetworkMode}}}"#,
        ];
        args.extend_from_slice(batch);
        let mounts = docker(&args).await?;
        ensure!(
            mounts.lines().count() == batch.len(),
            crate::language::Msg("server.installer.container_list")
        );
        for line in mounts.lines() {
            check_peer(objects, paths, purge, &serde_json::from_str(line)?)?;
        }
    }
    // The local volume driver can mount a host directory at its own _data.
    // Mounts.Source then hides the original path, including for stopped peers.
    // Only project local paths; never fetch option strings or network devices.
    let names = docker(&["volume", "ls", "--filter", "driver=local", "--quiet"]).await?;
    let names: Vec<_> = names.lines().collect();
    for batch in names.chunks(64) {
        ensure!(
            batch
                .iter()
                .all(|s| s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)),
            crate::language::Msg("server.installer.volume")
        );
        let mut args = vec![
            "volume",
            "inspect",
            "--format",
            r#"{{with .Options}}{{with index . "device"}}{{if and (eq (slice . 0 1) "/") (or (eq (len .) 1) (ne (slice . 0 2) "//"))}}{{json .}}{{end}}{{end}}{{end}}"#,
        ];
        args.extend_from_slice(batch);
        check_volume_devices(paths, &docker(&args).await?)?;
    }
    Ok(())
}

fn check_volume_devices(paths: &[PathBuf], devices: &str) -> Result<()> {
    for value in devices.lines().filter(|s| !s.trim().is_empty()) {
        let path: PathBuf = serde_json::from_str(value)
            .map_err(|e| crate::language::Msg("server.installer.volume_source").because(e))?;
        ensure!(
            path.is_absolute(),
            crate::language::Msg("server.installer.volume_path")
        );
        check_source(paths, &path)?;
    }
    Ok(())
}

struct Removal {
    key: String,
    dir: PathBuf,
    app: App,
    objects: Objects,
    unit: Option<(bool, bool)>,
    retained: Retained,
    purge: bool,
}

impl Removal {
    async fn prepare(root: &Path, item: &Deployment, purge: bool) -> Result<Self> {
        root_directory(root)?;
        let key = item.config.runtime();
        let base = root.join("instances");
        let dir = base.join(&key);
        let mut apps = inventory(&base, Some(&key))?;
        let app = apps
            .get(&key)
            .ok_or(crate::language::Msg("server.installer.owner_info"))?;
        let method = item.config.method;
        ensure!(
            app.label == item.config.id()
                && app.releases.contains(&item.runtime.release)
                && app.native == (method == Method::Systemd)
                && app.docker == (method == Method::Docker)
                && app.compose == (method == Method::Compose),
            crate::language::Msg("server.installer.invalid_owner")
        );
        check_control(&dir, app)?;
        let control = dir.join(&item.runtime.release);
        ensure!(
            regular(&control.join("manifest.json"))?
                && (!app.compose || regular(&control.join("compose.json"))?),
            crate::language::Msg("server.installer.incomplete")
        );
        if regular(&dir.join("outline-identity.json"))? {
            ensure!(
                item.config.template == "outline",
                crate::language::Msg("server.installer.keys")
            );
        }
        preflight(&apps)?;
        let log = root.join(format!("{key}.build.log"));
        if regular(&log)? {
            ensure!(
                fs::metadata(log)?.uid() == 0,
                crate::language::Msg("server.installer.build_file")
            );
        }
        let uid = account(&key, "/nonexistent")?;
        ensure!(
            app.created_uid.is_none() || app.created_uid == uid,
            crate::language::Msg("server.installer.user")
        );
        let work = work_data(&Path::new(APPS).join(&key), app, uid)?;
        let unit = if app.native {
            let name = format!("{key}.service");
            let path = Path::new(SYSTEM).join(&name);
            if regular(&path)? {
                let contents = fs::read_to_string(&path)?;
                let rel = &item.runtime.release;
                ensure!(
                    contents
                        .lines()
                        .any(|l| l == format!("ExecStart=/bin/sh {APPS}/{key}/{rel}.sh"))
                        && contents
                            .lines()
                            .any(|l| l == format!("StateDirectory={key}")),
                    crate::language::Msg("server.installer.modified")
                );
                let status = output(
                    program("/usr/bin/systemctl").args([
                        "show",
                        "--property=FragmentPath",
                        "--property=DropInPaths",
                        "--property=ActiveState",
                        "--property=UnitFileState",
                        &name,
                    ]),
                    8,
                    16384,
                )
                .await?;
                let status = std::str::from_utf8(&status)?;
                ensure!(
                    status
                        .lines()
                        .any(|l| l == format!("FragmentPath={}", path.display()))
                        && !status
                            .lines()
                            .any(|l| l.starts_with("DropInPaths=") && l != "DropInPaths="),
                    crate::language::Msg("server.installer.overrides")
                );
                Some((
                    status.lines().any(|l| l == "UnitFileState=enabled"),
                    status.lines().any(|l| {
                        matches!(
                            l,
                            "ActiveState=active"
                                | "ActiveState=activating"
                                | "ActiveState=reloading"
                        )
                    }),
                ))
            } else {
                ensure!(
                    !item.runtime.running,
                    crate::language::Msg("server.installer.file_missing")
                );
                None
            }
        } else {
            None
        };
        let objects = Objects::discover(&apps, Some((item, purge))).await?;
        let template_data = if !purge
            && !objects.volume_stamps.is_empty()
            && crate::template_tags::catalog_only(&item.config.template).is_none()
            && (!item.config.template_hash.is_empty()
                || control.join("template.yaml").try_exists()?)
        {
            Some(TemplateData::capture(root, item)?)
        } else {
            None
        };
        let retained = Retained {
            id: item.config.id(),
            method,
            template: item.config.template.clone(),
            uid,
            work,
            volumes: objects.volume_stamps.clone(),
            template_data,
            pending: true,
            removal: None,
        };
        let mut plan = Self {
            app: apps.remove(&key).unwrap(),
            objects,
            key,
            dir,
            unit,
            retained,
            purge,
        };
        let protected = plan.removal_paths(
            root,
            &Path::new(APPS).join(&plan.key),
            &native_path(&plan.key),
        )?;
        check_foreign_mounts(&mut plan.objects, &protected, purge).await?;
        plan.retained.removal = Some(recovery::Receipt::capture(
            &plan,
            item,
            plan.recovery_files(root)?,
        ));
        ensure!(
            serde_json::to_vec(&plan.retained)?.len() <= 1024 * 1024,
            crate::language::Msg("server.installer.object_limit")
        );
        Ok(plan)
    }

    fn removal_paths(&self, root: &Path, work: &Path, native: &Path) -> Result<Vec<PathBuf>> {
        let mut paths = vec![
            self.dir.clone(),
            root.join(format!("{}.build.log", self.key)),
        ];
        if self.purge || self.retained.work.is_empty() {
            paths.push(work.to_owned());
        } else {
            for rel in self.app.releases.union(&self.app.kept_work) {
                if !self.retained.work.contains(rel) {
                    paths.push(work.join(rel));
                }
                if self.app.native && self.app.releases.contains(rel) {
                    paths.push(work.join(format!("{rel}.sh")));
                }
            }
        }
        if self.app.native
            && (self.purge || (native.try_exists()? && fs::read_dir(native)?.next().is_none()))
        {
            paths.push(native.to_owned());
        }
        if self.purge {
            paths.extend_from_slice(&self.objects.mountpoints);
        }
        Ok(paths)
    }

    async fn stop(&self) -> Result<()> {
        if self.unit.is_some() {
            output(
                program("/usr/bin/systemctl").args([
                    "disable",
                    "--now",
                    &format!("{}.service", self.key),
                ]),
                60,
                8192,
            )
            .await?;
        }
        for id in &self.objects.running {
            docker(&["stop", "--time", "12", id]).await?;
        }
        Ok(())
    }

    async fn resume(
        &self,
        item: &Deployment,
        start: impl AsyncFn(&str) -> Result<()>,
        resolve: impl AsyncFn(&mut Deployment) -> Result<()>,
    ) -> Result<Option<Deployment>> {
        let mut restored = true;
        if let Some((enabled, running)) = self.unit {
            for (needed, op) in [(enabled, "enable"), (running, "start")] {
                if needed {
                    restored &= output(
                        program("/usr/bin/systemctl").args([op, &format!("{}.service", self.key)]),
                        60,
                        8192,
                    )
                    .await
                    .is_ok();
                }
            }
        }
        for id in &self.objects.running {
            restored &= start(id).await.is_ok();
        }
        ensure!(restored, crate::language::Msg("server.installer.restart"));
        // A stopped worker does not make the running web service's previous
        // address safe. Resolve the actual endpoints on partial stacks too.
        if item.runtime.running && item.config.method != Method::Systemd {
            ensure!(
                !self.objects.running.is_empty(),
                crate::language::Msg("server.installer.running")
            );
            let mut active = item.clone();
            resolve(&mut active).await?;
            return Ok(Some(active));
        }
        Ok(None)
    }

    fn detach(&self) -> Result<()> {
        let marker = self.dir.join("retained.json");
        let tombstone = self.dir.join("removed");
        let previous = regular(&marker)?
            .then(|| read_limited(&marker, 1024 * 1024))
            .transpose()?;
        let existed = regular(&tombstone)?;
        let commit = (|| -> Result<()> {
            write_atomic(&marker, serde_json::to_vec(&self.retained)?, 0o600)?;
            write_atomic(&tombstone, &self.retained.id, 0o600)?;
            // This unlink is the last fallible step in the route-table commit.
            // After it a lost response must reconcile SQLite from the tombstone.
            fs::remove_file(self.dir.join("active.json"))?;
            Ok(())
        })();
        if commit.is_err() {
            if let Some(data) = previous {
                write_atomic(&marker, data, 0o600)?;
            } else {
                remove_file(&marker)?;
            }
            if !existed {
                remove_file(&tombstone)?;
            }
        }
        commit
    }

    async fn cleanup(&mut self, root: &Path) -> Result<()> {
        fs::File::open(&self.dir)?.sync_all()?;
        let key = &self.key;
        if self.unit.is_some() {
            let path = Path::new(SYSTEM).join(format!("{key}.service"));
            if unit_owned(&path, "# Managed by Arivo")? {
                fs::remove_file(&path)?;
            }
            output(program("/usr/bin/systemctl").arg("daemon-reload"), 25, 4096).await?;
        }
        for id in &self.objects.containers {
            docker(&["container", "rm", id]).await?;
        }
        for network in self.objects.networks.values() {
            docker(&["network", "rm", network]).await?;
        }
        if self.purge {
            for (name, stamp) in &self.objects.volume_stamps {
                ensure!(
                    volume_stamp(key, name).await?.0 == *stamp,
                    crate::language::Msg("server.installer.volume_changed")
                );
                docker(&["volume", "rm", name]).await?;
            }
            self.retained.volumes.clear();
        }
        crate::containers::remove_release_tags(&self.objects.tags).await?;
        let work = Path::new(APPS).join(key);
        if work.try_exists()? {
            root_directory(&work)?;
        }
        let native = native_path(key);
        self.checkpoint(recovery::Phase::Files, false)?;
        self.cleanup_files(root, &work, &native).await
    }

    async fn cleanup_files(&mut self, root: &Path, work: &Path, native: &Path) -> Result<()> {
        let uid = self.retained.uid;
        let mut has_data = false;
        if work.try_exists()? {
            check_tree(work)?;
            self.retained.work = work_data(work, &self.app, uid)?;
            if self.purge {
                self.retained.work.clear();
            }
            for rel in self.app.releases.union(&self.app.kept_work) {
                if self.app.native && self.app.releases.contains(rel) {
                    remove_file(&work.join(format!("{rel}.sh")))?;
                }
                let path = work.join(rel);
                if !self.retained.work.contains(rel) && path.try_exists()? {
                    ensure!(
                        Some(fs::symlink_metadata(&path)?.uid()) == uid,
                        crate::language::Msg("server.deploy.owner")
                    );
                    purge_tree(&path)?;
                }
            }
            if self.retained.work.is_empty() {
                fs::remove_dir(work)?;
            } else {
                has_data = true;
            }
        } else {
            self.retained.work.clear();
        }
        if self.app.native && native.try_exists()? {
            check_tree(native)?;
            ensure!(
                uid == Some(fs::symlink_metadata(native)?.uid()),
                crate::language::Msg("server.installer.data_changed")
            );
            if self.purge {
                purge_tree(native)?;
            } else if fs::read_dir(native)?.next().is_none() {
                fs::remove_dir(native)?;
            } else {
                has_data = true;
            }
        }
        self.checkpoint(recovery::Phase::Metadata, has_data)?;
        self.finish_files(root, has_data).await
    }

    async fn finish_files(&mut self, root: &Path, has_data: bool) -> Result<()> {
        let key = &self.key;
        if !has_data {
            if let Some(expected) = self.app.created_uid
                && let Some(uid) = account(key, "/nonexistent")?
            {
                ensure!(
                    uid == expected,
                    crate::language::Msg("server.installer.account")
                );
                remove_user(key, "/nonexistent").await?;
            }
            remove_file(&self.dir.join("account.uid"))?;
            self.retained.uid = None;
        }
        if self.retained.template != "outline"
            || !self.retained.volumes.contains_key(&format!("{key}_state"))
        {
            remove_file(&self.dir.join("outline-identity.json"))?;
        }
        remove_file(&root.join(format!("{key}.build.log")))?;
        for rel in &self.app.releases {
            purge_tree(&self.dir.join(rel))?;
        }
        if has_data || !self.retained.volumes.is_empty() {
            self.retained.pending = false;
            self.retained.removal = None;
            write_atomic(
                &self.dir.join("retained.json"),
                serde_json::to_vec(&self.retained)?,
                0o600,
            )?;
        } else {
            remove_file(&self.dir.join("owner"))?;
            remove_file(&self.dir.join("retained.json"))?;
        }
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

/// Caller holds the deployment lock and has checked the exact active manifest.
pub(crate) async fn remove_instance(
    root: &Path,
    item: &Deployment,
    delete_data: Option<bool>,
) -> Result<Value> {
    require_reconciled(&crate::runtime::state_dir(root, &item.config.id()))?;
    if !delete_data.unwrap_or(false) {
        crate::template_update::check_immich_storage(root, item)?;
    }
    let mut plan = Removal::prepare(root, item, delete_data.unwrap_or(false)).await?;
    if delete_data.is_none() {
        ensure!(
            plan.objects.running.is_empty() && !plan.unit.is_some_and(|(_, live)| live),
            crate::language::Msg("server.deploy.stop_child")
        );
    }
    if item.config.method != Method::Systemd {
        crate::routes::suspend_for_removal(root, &item.config.id(), crate::routes::apply).await?;
    }
    let removal = async {
        plan.stop().await?;
        crate::routes::remove_instance(root, &item.config.id(), || plan.detach()).await
    }
    .await;
    if let Err(error) = removal {
        if let Some(active) = plan
            .resume(
                item,
                async |id| docker(&["start", id]).await.map(|_| ()),
                crate::containers::resolve_endpoints,
            )
            .await
            .map_err(|e| crate::language::Msg("server.installer.restore_app").because(e))?
        {
            // Even an unchanged endpoint must be re-enabled after suspension.
            crate::routes::update(root, &active, || crate::runtime::save(root, &active))
                .await
                .map_err(|e| crate::language::Msg("server.installer.routes").because(e))?;
        }
        return Err(error);
    }
    let result = plan.cleanup(root).await;
    Ok(cleanup_result(&plan.key, result))
}

fn cleanup_result(key: &str, result: Result<()>) -> Value {
    if let Err(error) = result {
        eprintln!(
            "Arivo: {} · {error}",
            crate::language::Text {
                key: "server.removal.cleanup",
                args: serde_json::json!({"key":key})
            }
        );
        let warning = crate::language::Msg("server.removal.pending");
        return serde_json::json!({"ok":true,"cleanup_pending":true,"warning":warning,"warning_key":warning.0});
    }
    serde_json::json!({"ok":true})
}

fn check_gateway() -> Result<()> {
    crate::traefik::check_removal()?;
    crate::route_guard::check_removal()?;
    for (name, desc) in [
        (
            crate::gateway_tls::SERVICE,
            "Description=Arivo managed gateway certificate renewal",
        ),
        (
            crate::gateway_tls::TIMER,
            "Description=Arivo gateway certificate renewal schedule",
        ),
    ] {
        unit_owned(Path::new(name), desc)?;
    }
    let helper = Path::new(crate::gateway_tls::RENEW_BIN);
    if regular(helper)? {
        root_directory(
            helper
                .parent()
                .ok_or(crate::language::Msg("server.installer.renewal_dir"))?,
        )?;
        let receipt = Path::new(ROOT).join("renew.sha256");
        ensure!(
            regular(&receipt)?
                && [helper, receipt.as_path()].into_iter().all(|path| {
                    fs::symlink_metadata(path).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0)
                })
                && fs::read_to_string(receipt)? == crate::util::digest(fs::read(helper)?),
            crate::language::Msg("server.installer.renewal_owner")
        );
    }
    if !crate::routes::owned_unit() {
        return Ok(());
    }
    unit_owned(
        &Path::new(SYSTEM).join("arivo-caddy.service"),
        "Description=Arivo managed HTTPS gateway",
    )?;
    for (base, file) in [
        ("/etc/arivo-caddy", "Caddyfile"),
        ("/usr/local/lib/arivo", "caddy"),
    ] {
        let dir = Path::new(base);
        if dir.is_symlink() || dir.try_exists()? {
            root_directory(dir)?;
            regular(&dir.join(file))?;
        }
    }
    let path = Path::new("/var/lib/arivo-caddy");
    if path.is_symlink() {
        ensure!(
            matches!(
                fs::read_link(path)?.to_str(),
                Some("private/arivo-caddy" | "/var/lib/private/arivo-caddy")
            ),
            crate::language::Text {
                key: "server.removal.symlink",
                args: serde_json::json!({"path":path.display().to_string()})
            }
        );
    } else {
        check_tree(path)?;
    }
    check_tree(Path::new("/var/lib/private/arivo-caddy"))
}

// Keep the helper and its receipt until installation has succeeded and
// systemd has switched back to the installed executable.
pub(crate) fn retained_lock() -> Result<Option<fs::File>> {
    let marker = Path::new(RETAINED);
    if !regular(marker)? {
        return Ok(None);
    }
    let root = Path::new(ROOT);
    root_directory(root)?;
    let lock = crate::runtime::lock(root)?;
    let meta = fs::symlink_metadata(marker)?;
    ensure!(
        meta.is_file()
            && meta.uid() == 0
            && meta.mode() & 0o077 == 0
            && fs::read_to_string(marker)?.trim() == "Arivo",
        crate::language::Msg("server.installer.kept_apps")
    );
    check_gateway()?;
    Ok(Some(lock))
}

pub(crate) async fn finish_reinstall() -> Result<()> {
    use crate::gateway_tls::{RENEW_BIN, SERVICE, TIMER, schedule};
    let helper = Path::new(RENEW_BIN);
    if regular(helper)? || regular(Path::new(SERVICE))? || regular(Path::new(TIMER))? {
        check_gateway()?;
        schedule(false)
            .await
            .map_err(|e| crate::language::Msg("server.installer.renewal").because(e))?;
    }
    remove_file(helper)?;
    remove_file(&Path::new(ROOT).join("renew.sha256"))?;
    remove_file(Path::new(RETAINED))
}

// A rejected candidate can leave a verified binary before any service exists.
// Never infer ownership from a filename or remove a replaced executable.
fn remove_candidate(root: &Path, binary: &Path, unit: &Path) -> Result<()> {
    if unit.is_symlink() || unit.try_exists()? || !binary.try_exists()? || binary.is_symlink() {
        return Ok(());
    }
    if crate::routes::recorded_binary(root, binary)? {
        fs::remove_file(binary)?;
    }
    Ok(())
}

async fn remove_gateway(keep: bool, root: &Path) -> Result<()> {
    remove_candidate(
        root,
        Path::new(crate::routes::PROXY),
        Path::new(crate::routes::UNIT),
    )?;
    remove_candidate(
        root,
        Path::new(crate::traefik::PROXY),
        Path::new(crate::traefik::UNIT),
    )?;
    if keep && crate::routes::preserve_apps(root).await? {
        crate::route_guard::remove().await?;
        if Path::new(crate::gateway_tls::SERVICE).is_file() {
            crate::gateway_tls::schedule(true).await?;
        }
        return Ok(());
    }
    remove_unit("arivo-gateway-renew.timer").await?;
    remove_unit("arivo-gateway-renew.service").await?;
    remove_file(Path::new(crate::gateway_tls::RENEW_BIN))?;
    crate::traefik::remove().await?;
    crate::route_guard::remove().await?;
    if !crate::routes::owned_unit() {
        return Ok(());
    }
    remove_unit("arivo-caddy.service").await?;
    remove_file(Path::new("/etc/arivo-caddy/Caddyfile"))?;
    remove_file(Path::new("/usr/local/lib/arivo/caddy"))?;
    let path = Path::new("/var/lib/arivo-caddy");
    if path.is_symlink() {
        let target = fs::read_link(path)?;
        ensure!(
            matches!(
                target.to_str(),
                Some("private/arivo-caddy" | "/var/lib/private/arivo-caddy")
            ),
            crate::language::Text {
                key: "server.removal.symlink",
                args: serde_json::json!({"path":path.display().to_string()})
            }
        );
        fs::remove_file(path)?;
    } else {
        purge_tree(path)?;
    }
    purge_tree(Path::new("/var/lib/private/arivo-caddy"))?;
    for p in ["/etc/arivo-caddy", "/usr/local/lib/arivo"] {
        let _ = fs::remove_dir(p);
    }
    Ok(())
}

async fn panel_container(action: &str) -> Result<()> {
    if regular(&Path::new(CONFIG).join("container-id"))? {
        output(
            program("/bin/sh")
                .env("ARIVO_LANGUAGE", crate::language::current().tag())
                .args([
                    "-ec",
                    include_str!(concat!(env!("OUT_DIR"), "/panel-container.sh")),
                    "arivo-panel",
                    action,
                ]),
            45,
            8192,
        )
        .await
        .map_err(|e| crate::language::Msg("server.installer.panel_container").because(e))?;
    }
    Ok(())
}

fn require_reconciled(dir: &Path) -> Result<()> {
    let path = dir.join(crate::backups::migration::PENDING);
    ensure!(
        !regular(&path)?,
        crate::language::Text {
            key: "server.removal.migration",
            args: serde_json::json!({"path":path.display().to_string()})
        }
    );
    Ok(())
}

// Both uninstall modes would remove the only receipt of a trial project.
// While a receipt is outstanding even --keep-apps must leave the panel intact.
fn unresolved_data(root: &Path, dry_run: bool) -> Result<bool> {
    let trials = crate::backups::trials_on_disk(root)?;
    let mut blocked = !trials.is_empty();
    for trial in trials {
        print_line(crate::language::Text {
            key: "cli.removal.trial",
            args: serde_json::json!({"id":crate::util::text(&trial, "id")?,"key":crate::util::text(&trial, "key")?}),
        })?;
    }
    let instances = root.join("instances");
    if instances.try_exists()? {
        ensure!(
            fs::symlink_metadata(&instances)?.is_dir(),
            crate::language::Msg("server.installer.instances")
        );
        for item in fs::read_dir(instances)? {
            let item = item?;
            if item.file_type()?.is_dir() && generated_name(&item.file_name().to_string_lossy()) {
                let path = item.path().join(crate::backups::migration::PENDING);
                if regular(&path)? {
                    print_line(crate::language::Text {
                        key: "cli.removal.check",
                        args: serde_json::json!({"path":path.display().to_string()}),
                    })?;
                    blocked = true;
                }
            }
        }
    }
    if blocked {
        let message = crate::language::Msg("cli.removal.blocked");
        ensure!(dry_run, message);
        print_line(message)?;
    }
    Ok(blocked)
}

pub async fn uninstall(keep: bool, dry_run: bool, yes: bool) -> Result<()> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.installer.remove_sudo")
    );
    let root = Path::new(ROOT);
    let config = Path::new(CONFIG);
    let role = config.join("role");
    let installed = regular(&role)?;
    let retained = regular(Path::new(RETAINED))?;
    if !installed && !retained {
        print_line(crate::language::Msg("cli.removal.absent"))?;
        return Ok(());
    }
    root_directory(root)?;
    crate::netchange::guard(root)?;
    crate::ssh_config::guard(root)?;
    check_tree(root)?;
    check_gateway()?;
    if installed {
        root_directory(config)?;
        let role = fs::read_to_string(role)?;
        ensure!(
            matches!(role.trim(), "panel" | "agent"),
            crate::language::Msg("server.installer.arivo_role")
        );
        ensure!(
            regular(Path::new(BINARY))?,
            crate::language::Msg("server.installer.binary")
        );
        check_tree(config)?;
        panel_container("check").await?;
        check_tree(Path::new(HOME))?;
        let uid = account("arivo", HOME)?;
        if regular(&config.join("reader-created"))? {
            account("arivo-reader", "/nonexistent")?;
        }
        if Path::new(HOME).try_exists()? {
            ensure!(
                uid == Some(fs::symlink_metadata(HOME)?.uid()),
                crate::language::Msg("server.installer.directory_owner")
            );
        }
        for (name, marker) in UNITS {
            unit_owned(&Path::new(SYSTEM).join(name), marker)?;
        }
    }
    // Hold the same lock as deploy/cleanup/upgrade. A preview never creates it.
    let path = root.join("deployment.lock");
    let _guard = if regular(&path)? || !dry_run {
        let file = fs::OpenOptions::new()
            .append(true)
            .create(!dry_run)
            .open(path)?;
        file.try_lock()
            .map_err(|e| crate::language::Msg("server.installer.busy").because(e))?;
        Some(file)
    } else {
        None
    };
    crate::netchange::guard(root)?;
    crate::ssh_config::guard(root)?;
    if unresolved_data(root, dry_run)? {
        return Ok(());
    }
    let apps = inventory(&root.join("instances"), None)?;
    let panel_rules = installed
        && (regular(&config.join("ufw-https"))?
            || regular(&config.join("ufw-http"))?
            || regular(&config.join("ufw-acme"))?
            || crate::routes::firewall::has_receipts(config));
    let keep_gateway = keep
        && (!apps.is_empty()
            || crate::routes::list(root)?
                .values()
                .any(crate::bindings::custom));
    if !keep {
        preflight(&apps)?;
    }
    let objects = if keep {
        Objects::default()
    } else {
        Objects::discover(&apps, None).await?
    };
    print_line(crate::language::Msg("cli.removal.heading"))?;
    if panel_rules {
        print_line(if keep_gateway {
            crate::language::Msg("cli.removal.preserve_sites")
        } else {
            crate::language::Msg("cli.removal.remove_rules")
        })?;
    }
    if installed {
        print_line(crate::language::Msg("cli.removal.system"))?;
    }
    print_line(if keep {
        crate::language::Msg("cli.removal.keep")
    } else {
        crate::language::Msg("cli.removal.purge")
    })?;
    for (key, app) in &apps {
        if app.label.is_empty() {
            print_line(format!(
                "  {}",
                crate::language::Text {
                    key: "cli.removal.unfinished",
                    args: serde_json::json!({"key":key})
                }
            ))?;
        } else {
            print_line(format!("  {} · {key}", app.label))?;
        }
    }
    if !keep {
        print_line(crate::language::Text {
            key: "cli.removal.resources",
            args: serde_json::json!({"containers":objects.containers.len(),"networks":objects.networks.len(),"volumes":objects.volumes.len(),"tags":objects.tags.len()}),
        })?;
        for vol in &objects.volumes {
            print_line(crate::language::Text {
                key: "cli.removal.volume",
                args: serde_json::json!({"vol":vol}),
            })?;
        }
    }
    print_line(crate::language::Msg("cli.removal.untouched"))?;
    if dry_run {
        return Ok(());
    }
    if !yes {
        ensure!(
            io::stdin().is_terminal(),
            crate::language::Msg("server.installer.terminal")
        );
        const CONFIRMATION: &str = "DELETE";
        write!(
            io::stdout(),
            "{}",
            crate::language::Text {
                key: "cli.removal.confirm",
                args: serde_json::json!({"confirmation":CONFIRMATION})
            }
        )?;
        io::stdout().flush()?;
        let mut reply = String::new();
        io::stdin().read_line(&mut reply)?;
        if reply.trim() != CONFIRMATION {
            print_line(crate::language::Msg("cli.removal.cancelled"))?;
            return Ok(());
        }
    }

    if panel_rules {
        let report = output(
            program("/bin/sh").env("ARIVO_LANGUAGE", crate::language::current().tag()).args([
                "-ec",
                concat!(
                    include_str!(concat!(env!("OUT_DIR"), "/ufw.sh")),
                    "\narivo_ufw_remove https\narivo_ufw_remove http\nif [ \"$1\" = purge ];then arivo_ufw_remove acme; arivo_ufw_prune;fi"
                ),
                "arivo-ufw",
                if keep_gateway { "keep" } else { "purge" },
            ]),
            30,
            128 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.installer.ufw").because(e))?;
        let report = String::from_utf8_lossy(&report);
        if !report.trim().is_empty() {
            print_line(report.trim())?;
        }
    }
    if installed {
        for (name, _) in UNITS {
            remove_unit(name).await?;
        }
        panel_container("clean").await?;
    }
    // Never leave a running redirect without the state needed to manage it.
    remove_gateway(keep_gateway, root).await?;
    if !keep {
        objects.purge().await?;
        for (key, app) in &apps {
            if app.native {
                remove_unit(&format!("{key}.service")).await?;
                purge_tree(&native_path(key))?;
            }
            purge_tree(&Path::new(APPS).join(key))?;
            if app.native || app.docker || app.compose {
                remove_user(key, "/nonexistent").await?;
            }
        }
        let _ = fs::remove_dir(APPS);
    }
    output(program("/usr/bin/systemctl").arg("daemon-reload"), 30, 8192).await?;
    if installed {
        purge_tree(Path::new(HOME))?;
        remove_user("arivo", HOME).await?;
        if Path::new("/etc/arivo/reader-created").exists() {
            remove_user("arivo-reader", "/nonexistent").await?;
        }
    }
    if keep_gateway {
        write_atomic(Path::new(RETAINED), "Arivo\n", 0o600)?;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !matches!(
                entry.file_name().to_str(),
                Some(
                    "instances"
                        | "routes.json"
                        | "kept-apps"
                        | "gateway"
                        | "gateway-ca"
                        | "gateway-local"
                        | "gateway-public"
                        | "served"
                        | "renew.sha256"
                        | "management"
                )
            ) {
                if entry.file_type()?.is_dir() {
                    purge_tree(&entry.path())?;
                } else {
                    fs::remove_file(entry.path())?;
                }
            }
        }
    } else {
        purge_tree(root)?;
    }
    if installed {
        purge_tree(config)?;
        remove_file(Path::new(BINARY))?;
    }
    let _ = fs::remove_dir(crate::runtime::SOURCES);
    let _ = fs::remove_dir("/srv/arivo");
    print_line(if keep {
        crate::language::Msg("cli.removal.kept")
    } else {
        crate::language::Msg("cli.removal.removed")
    })?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/removal.rs"]
mod removal_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn both_removal_modes_require_trial_cleanup_and_migration_review() -> Result<()> {
        crate::language::resolve("cli", "en")
            .scope(async {
                let temp = tempfile::tempdir()?;
                let root = temp.path();
                assert!(!unresolved_data(root, true)?);
                assert!(!root.join("recovery").exists());
                let key = format!("arivo-check-{}", "a".repeat(32));
                let work = root.join("recovery").join(&key);
                fs::create_dir_all(&work)?;
                let trial = json!({"key":key,"id":"shop:prod","snapshot":"c".repeat(64),"created":1,
            "tags":[format!("{key}:service0")],"volumes":[format!("{key}_data")]});
                write_atomic(&work.join("trial.json"), serde_json::to_vec(&trial)?, 0o600)?;
                let foreign = root.join("unrelated");
                fs::write(&foreign, "leave alone")?;
                assert!(unresolved_data(root, true)?);
                assert!(unresolved_data(root, false).is_err());
                assert!(work.join("trial.json").is_file());
                assert_eq!(fs::read_to_string(&foreign)?, "leave alone");
                fs::remove_dir_all(&work)?;
                let dir = crate::runtime::state_dir(root, "shop:prod");
                fs::create_dir_all(&dir)?;
                let pending = dir.join(crate::backups::migration::PENDING);
                fs::write(&pending, "receipt")?;
                assert!(require_reconciled(&dir).is_err());
                assert!(unresolved_data(root, true)?);
                assert!(unresolved_data(root, false).is_err());
                fs::rename(&pending, root.join("reviewed"))?;
                assert!(!unresolved_data(root, false)?);
                require_reconciled(&dir)
            })
            .await
    }

    #[test]
    fn only_manifest_derived_names_and_private_tags_are_owned() -> Result<()> {
        let mut cfg: Config = serde_json::from_value(json!({
            "project":"site", "instance":"prod","method":"docker", "source":"owner/app:latest"
        }))?;
        let key = cfg.runtime();
        let release = "abcdef0123456789abcdef0123456789";
        let mut app = App {
            label: cfg.id(),
            ..Default::default()
        };
        assert!(!generated_name("arivo-reader"));
        assert!(!generated_name("arivo-../../var/lib/other"));
        assert!(
            app.register("arivo-0000000000000000", &cfg, release)
                .is_err()
        );
        assert!(app.register(&key, &cfg, "../release").is_err());
        app.register(&key, &cfg, release)?;
        assert_eq!(app.tags, BTreeSet::from([format!("{key}:abcdef012345")]));
        assert!(!app.tags.contains("owner/app:latest"));
        cfg.repo = "https://example.test/owner/app".into();
        app.register(&key, &cfg, release)?;
        assert_eq!(app.tags, BTreeSet::from([format!("{key}:abcdef012345")]));
        let mut model = json!({
            "services":{"web":{"image":format!("{key}-web:abcdef012345"),
                "labels":{"io.arivo.instance":key,"io.arivo.release":"abcdef012345"}}},
            "volumes":{"data":{}},"networks":{"internal":{}}
        });
        app.compose_assets(&key, release, &model)?;
        assert_eq!(app.volumes, BTreeSet::from([format!("{key}_data")]));
        assert!(app.networks.contains(&format!("{key}_internal")));
        assert!(app.networks.contains(&format!("{key}_default")));
        model["services"]["web"]["image"] = json!("owner/app:latest");
        assert!(app.compose_assets(&key, release, &model).is_err());
        assert!(!app.tags.contains("owner/app:latest"));
        model["services"]["web"]["image"] = json!(format!("{key}-web:abcdef012345"));
        model["services"]["web"]["labels"]["io.arivo.instance"] = json!("another");
        assert!(app.compose_assets(&key, release, &model).is_err());
        Ok(())
    }

    #[test]
    fn remove_only_the_recorded_candidate_without_a_unit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        let stage = root.join("stage");
        let dest = root.join("traefik");
        let unit = root.join("arivo-traefik.service");
        write_atomic(&stage, "signed executable", 0o755)?;
        crate::routes::publish_binary(root, &stage, &dest)?;
        assert!(crate::routes::publish_binary(root, &stage, &dest).is_err());
        fs::write(&unit, "installed")?;
        remove_candidate(root, &dest, &unit)?;
        assert!(dest.exists());
        fs::remove_file(&unit)?;
        remove_candidate(root, &dest, &unit)?;
        assert!(!dest.exists());

        crate::routes::publish_binary(root, &stage, &dest)?;
        write_atomic(&dest, "signed executable", 0o755)?;
        remove_candidate(root, &dest, &unit)?;
        assert_eq!(fs::read_to_string(&dest)?, "signed executable");
        fs::remove_file(&dest)?;
        std::os::unix::fs::symlink(&stage, &dest)?;
        remove_candidate(root, &dest, &unit)?;
        assert!(dest.is_symlink() && stage.exists());
        Ok(())
    }

    #[test]
    fn refuse_symlinks_and_mounts_before_removing_anything() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("unrelated");
        fs::write(&file, b"keep")?;
        let alias = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &alias)?;
        assert!(regular(&alias).is_err());
        assert!(remove_file(&alias).is_err());
        assert!(purge_tree(&alias).is_err());
        assert!(check_tree(Path::new("/proc")).is_err());
        assert!(check_tree(Path::new("/")).is_err());
        assert_eq!(fs::read(&file)?, b"keep");
        Ok(())
    }
}
