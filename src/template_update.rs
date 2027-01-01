//! Compare a deployment with a signed recipe. The executor computes the
//! candidate twice, under the deployment lock. No client-supplied Compose or
//! replacement credentials participate in a template update.
use crate::{
    connections::registry::Auth,
    deploy::{Config, Deployment},
    language::{Msg, Text},
    recipes::{self, Signed},
    runtime, templates,
    util::{digest, field},
    versions::{self, Reviewed},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub recipe: Option<Signed>,
    pub revision: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_tag"
    )]
    pub image_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_expires: Option<i64>,
    pub values: BTreeMap<String, String>,
    pub approval: Option<Approval>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub plan: String,
    pub expires: i64,
    pub confirm: bool,
    #[serde(default)]
    pub major: bool,
    #[serde(default)]
    pub reviewed_legacy: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown_version: bool,
}

// Omission selects the legacy catalog workflow. Explicit null is invalid.
pub(crate) fn read_tag<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}
fn version(image: &str) -> &str {
    image
        .split('@')
        .next()
        .unwrap_or("")
        .rsplit_once(':')
        .filter(|(_, tag)| !tag.contains('/'))
        .map(|(_, v)| v)
        .unwrap_or("")
}
fn major(tag: &str) -> Option<u64> {
    tag.trim_start_matches('v')
        .split(['.', '-'])
        .next()?
        .parse()
        .ok()
}
pub(crate) fn repository(image: &str) -> &str {
    let base = image.split('@').next().unwrap_or("");
    base.rsplit_once(':')
        .filter(|(_, tag)| !tag.contains('/'))
        .map(|(repo, _)| repo)
        .unwrap_or(base)
}
fn names(v: &Value) -> BTreeSet<String> {
    v.as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .cloned()
        .collect()
}
fn access(s: &Value) -> BTreeSet<String> {
    let mut list = BTreeSet::new();
    for mode in [
        "cap_add",
        "devices",
        "sysctls",
        "network_mode",
        "privileged",
        "configs",
    ] {
        if let Some(value) = s.get(mode) {
            list.insert(format!("{mode} · {value}"));
        }
    }
    list
}
fn service_delta(old: &Value, new: &Value) -> (Value, bool) {
    let before = field(old, "image");
    let after = field(new, "image");
    let old_tag = version(before);
    let new_tag = version(after);
    let major_change = matches!((major(old_tag),major(new_tag)),(Some(a),Some(b)) if a!=b);
    let mut a = old.clone();
    let mut b = new.clone();
    for obj in [&mut a, &mut b] {
        if let Some(attrs) = obj.as_object_mut() {
            for name in ["image", "labels"] {
                attrs.remove(name);
            }
        }
    }
    let old_env = &a["environment"];
    let new_env = &b["environment"];
    let keys = names(old_env)
        .union(&names(new_env))
        .filter(|k| old_env[*k] != new_env[*k])
        .cloned()
        .collect::<Vec<_>>();
    let kind = if old.is_null() {
        "added"
    } else if new.is_null() {
        "removed"
    } else if repository(before) != repository(after) {
        "source"
    } else if old_tag != new_tag {
        "tag"
    } else if before != after {
        "digest"
    } else if a != b {
        "configuration"
    } else {
        "same"
    };
    (
        json!({"from":before,"to":after,"change":kind,"major":major_change,"configuration":a!=b,
        "variables":keys,"was":access(old),"needs":access(new),"mounts_before":old["volumes"],"mounts_after":new["volumes"]}),
        major_change,
    )
}

struct Proposed {
    cfg: Config,
    before: Value,
    after: Value,
    report: Value,
    reasons: Vec<Text>,
}
fn candidate(item: &Deployment, source: &[u8], req: &Request) -> Result<Proposed> {
    let old = &item.config;
    ensure!(
        !old.template.is_empty() && old.template != "plainstats",
        crate::language::Msg("server.apps.upgrade")
    );
    let mut cfg = old.clone();
    let image_change = req.image_tag.is_some();
    if let Some(tag) = &req.image_tag {
        ensure!(
            req.recipe.is_none() && req.revision == old.template_hash && req.values.is_empty(),
            Msg("server.apps.compare")
        );
        crate::template_tags::validate_tag(tag)?;
        recipes::use_installed(&mut cfg, source)?;
        cfg.image_tag = Some(tag.clone());
    } else {
        cfg.installed_source = None;
        cfg.recipe = req.recipe.clone();
    }
    let bytes = recipes::bytes(&cfg)?.into_owned();
    let revision = digest(&bytes);
    ensure!(
        req.revision == revision || (image_change && old.template_hash.is_empty()),
        Msg("server.apps.compare")
    );
    let meta = templates::metadata(&bytes)?;
    let legacy = old.template_hash.is_empty();
    let mut blockers: Vec<Text> = Vec::new();
    if legacy && templates::metadata(source)?.version != old.version {
        blockers.push(Msg("server.recipe_update.legacy").into());
    }
    if !legacy {
        ensure!(
            digest(source) == old.template_hash,
            crate::language::Msg("server.apps.installation_source")
        );
    }
    let previous = templates::metadata(source)?;
    let mut comparison = old.clone();
    comparison.template.clear();
    comparison.recipe = None;
    let mut before = crate::compose::plan(source, &comparison, "review")?.model;
    templates::configure(&mut before, old)?;
    let mut fields = Vec::new();
    let mut generated = Vec::new();
    let mut retired = Vec::new();
    for key in old.env.keys() {
        if !meta.fields.contains_key(key) && !meta.secrets.contains(key) {
            retired.push(key.clone())
        }
    }
    if !retired.is_empty() {
        blockers.push(crate::language::Text {
            key: "server.recipe_update.retired",
            args: serde_json::json!({"names":retired.join(", ")}),
        });
    }
    for key in &meta.secrets {
        if !cfg.env.contains_key(key) {
            let mut secret = digest(crate::util::random_token(32));
            if key == "TG_SECRET" {
                secret.truncate(32)
            }
            cfg.env.insert(key.clone(), secret);
            generated.push(key.clone());
        }
    }
    for key in req.values.keys() {
        ensure!(
            meta.fields.contains_key(key) && !old.env.contains_key(key),
            crate::language::Msg("server.apps.new_parameters")
        );
    }
    for (key, default) in &meta.fields {
        if cfg.env.contains_key(key) {
            continue;
        }
        let value = req.values.get(key).unwrap_or(default);
        let missing = value.is_empty();
        fields.push(json!({"key":key,"required":default.is_empty()}));
        if missing {
            blockers.push(crate::language::Text {
                key: "server.recipe_update.required",
                args: serde_json::json!({"name":key}),
            });
        } else {
            cfg.env.insert(key.clone(), value.to_owned());
        }
    }
    let keep_custom = matches!(
        cfg.template.as_str(),
        "wg-easy" | "amneziawg" | "outline" | "3x-ui"
    );
    if previous.port != meta.port {
        blockers.push(Msg("server.recipe_update.http").into());
    }
    if cfg.template != "3x-ui" {
        if previous.ports.len() != meta.ports.len() || old.ports.len() != meta.ports.len() {
            blockers.push(Msg("server.recipe_update.ports").into());
        } else {
            for (p, default) in cfg.ports.iter_mut().zip(&meta.ports) {
                if p.protocol != default.protocol {
                    blockers.push(Msg("server.recipe_update.protocol").into());
                }
                if !keep_custom && !image_change {
                    p.target = default.target;
                }
            }
        }
    }
    if image_change {
        ensure!(
            cfg.env == old.env && retired.is_empty(),
            Msg("server.recipe_update.settings")
        );
    } else {
        cfg.version.clone_from(&meta.version);
    }
    cfg.template_hash = revision;
    if let Err(e) = cfg
        .validate()
        .and_then(|_| templates::check_host(&cfg))
        .and_then(|_| templates::check_inputs(&cfg, &bytes))
    {
        blockers.push(
            crate::problem::presentation(&e)
                .unwrap_or_else(|| Msg("server.recipe_update.settings").presentation()),
        );
    }
    let mut raw = cfg.clone();
    raw.template.clear();
    raw.recipe = None;
    let mut after = crate::compose::plan(&bytes, &raw, "review")?.model;
    if cfg.ports.len() == meta.ports.len() || cfg.template == "3x-ui" {
        templates::configure(&mut after, &cfg)?;
    }
    crate::template_tags::check_group(&cfg.template, &after)?;
    let metadata = crate::template_tags::metadata(&old.template, source, old.image_tag.as_deref())?;
    if let Some(tag) = &req.image_tag {
        ensure!(
            metadata["enabled"] == true,
            Msg("server.recipe_update.fixed_tag")
        );
        crate::template_tags::transition(&old.template, field(&metadata, "selected_tag"), tag)?;
        ensure!(
            names(&before["services"]) == names(&after["services"]),
            Msg("server.apps.composition")
        );
    }
    let before_volumes = names(&before["volumes"]);
    let after_volumes = names(&after["volumes"]);
    if !before_volumes.is_subset(&after_volumes) {
        blockers.push(Msg("server.recipe_update.volume").into());
    }
    let report = json!({"id":old.id(),"template":old.template,"current":old.version,"next":meta.version,
        "installed":old.template_hash,"revision":cfg.template_hash,"legacy":legacy,
        "template_images":metadata,"proposed_tag":req.image_tag,
        "selection_changed":cfg.image_tag != old.image_tag,
        "domains":cfg.domains,"port":cfg.port,"bind":cfg.bind,"publish":cfg.publish,"ports":cfg.ports,"defaults":meta.ports,"dns":cfg.dns,
        "retained":old.env.keys().collect::<Vec<_>>(),"added":fields,"generated":generated,"retired":retired,
        "volumes_before":before_volumes,"volumes_after":after_volumes,"disk":meta.disk,"arch":std::env::consts::ARCH});
    Ok(Proposed {
        cfg,
        before,
        after,
        report,
        reasons: blockers,
    })
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    pub(crate) service: String,
    pub(crate) reference: String,
    pub(crate) manifest: String,
    pub(crate) config: String,
}
impl Pin {
    // Docker can expose either immutable ID for the reviewed platform.
    // Preserve the actual local ID for both comparisons and execution.
    pub(crate) fn target<'a>(&'a self, current: &'a str) -> &'a str {
        if !self.manifest.is_empty() && current == self.manifest {
            current
        } else {
            &self.config
        }
    }

    fn checked_id(&self, image: &Value) -> Result<String> {
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let id = field(image, "Id");
        ensure!(
            versions::image_id(id)
                && id == self.target(id)
                && image["Architecture"] == arch
                && image["Os"] == "linux",
            crate::language::Msg("server.apps.platform")
        );
        Ok(id.to_owned())
    }

    pub(crate) async fn resolve(auth: &Auth, service: &str, reference: &str) -> Result<Self> {
        ensure!(
            crate::deploy::image(reference),
            crate::language::Msg("server.apps.image_name")
        );
        let raw = auth
            .run(&["manifest", "inspect", "--verbose", "--", reference], 25)
            .await
            .map_err(|error| {
                Text {
                    key: "server.recipe_update.registry",
                    args: json!({"service":service}),
                }
                .because(error)
            })?;
        let document: Value = serde_json::from_str(&raw)?;
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let (manifest, config) = versions::manifest(&document, arch).ok_or_else(|| Text {
            key: "server.recipe_update.platform",
            args: json!({"service":service,"arch":arch}),
        })?;
        Ok(Self {
            service: service.into(),
            reference: reference.into(),
            manifest: manifest.into(),
            config: config.into(),
        })
    }
    pub(crate) async fn fetch(&self, auth: &Auth) -> Result<String> {
        let image = self.download(auth).await?;
        self.checked_id(&image)
    }

    async fn download(&self, auth: &Auth) -> Result<Value> {
        if self.manifest.is_empty() {
            versions::inspect("image", &self.config).await
        } else {
            let pinned = format!("{}@{}", repository(&self.reference), self.manifest);
            auth.pull(&pinned, 420).await.map_err(|error| {
                anyhow::anyhow!(
                    crate::language::Text{key:"server.detail.approved",args:serde_json::json!({"service": self.service.to_string(),"error": crate::problem::detail(&error)})}
                )
            })?;
            versions::inspect("image", &pinned).await
        }
    }
}

pub(crate) struct Install {
    pub hash: String,
    pub pins: Vec<Pin>,
}

fn install_hash(cfg: &Config, revision: &str, pins: &[Pin]) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        "template-install-v1",
        cfg.id(),
        &cfg.template,
        revision,
        &cfg.image_tag,
        std::env::consts::ARCH,
        pins,
    ))?))
}

/// Both the preview and the locked executor resolve the complete group.
/// A catalog hash alone cannot authorize a pull of a mutable tag.
pub(crate) async fn install(root: &Path, cfg: &Config, source: &[u8]) -> Result<Install> {
    let plan = crate::compose::plan(source, cfg, "review")?;
    crate::template_tags::check_group(&cfg.template, &plan.model)?;
    let services = plan.model["services"]
        .as_object()
        .ok_or(Msg("server.apps.composition"))?;
    ensure!(
        cfg.image_tag.is_some() && plan.builds.is_empty() && services.contains_key("app"),
        Msg("server.recipe_update.fixed_tag")
    );
    let auth = Auth::from_config(root, cfg)?;
    let mut pins = Vec::with_capacity(services.len());
    for (name, spec) in services {
        pins.push(Pin::resolve(&auth, name, field(spec, "image")).await?);
    }
    Ok(Install {
        hash: install_hash(cfg, &digest(source), &pins)?,
        pins,
    })
}

pub(crate) struct Images {
    pub review: Reviewed,
    pub manifests: BTreeMap<String, String>,
}

fn verify_version(cfg: &Config, pin: &Pin, image: &Value) -> Result<()> {
    if pin.manifest.is_empty() {
        return Ok(());
    }
    if matches!(cfg.template.as_str(), "n8n" | "immich")
        && crate::template_tags::coupled(&cfg.template, &pin.service)
        && let Some(label) = image["Config"]["Labels"]["org.opencontainers.image.version"].as_str()
        && !label.is_empty()
    {
        ensure!(
            label.trim_start_matches('v') == version(&pin.reference).trim_start_matches('v'),
            Msg("server.recipe_update.linked_tag")
        );
    }
    let variable = match database(&pin.reference) {
        Some("postgres") => "PG_VERSION=",
        Some("mariadb") => "MARIADB_VERSION=",
        Some("redis") => "REDIS_VERSION=",
        _ => return Ok(()),
    };
    let actual = image["Config"]["Env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(|line| line.strip_prefix(variable));
    let tag = version(&pin.reference);
    let selected = tag.split('-').next().unwrap_or_default();
    // Validate the image's own database version as well as the mutable tag.
    // Debian packages may include an epoch and a distribution suffix.
    // Nothing from Config.Env may leave the executor.
    let matches = actual.is_some_and(|v| {
        let value = v.split_once(':').map_or(v, |(_, value)| value);
        value.split(['+', '-']).next() == Some(selected)
    });
    ensure!(
        matches && crate::template_tags::known(tag),
        Msg("server.recipe_update.upgrade_path")
    );
    Ok(())
}

pub(crate) async fn fetch_images(
    cfg: &Config,
    auth: &Auth,
    pins: &[Pin],
    previous: &BTreeMap<String, String>,
) -> Result<Images> {
    let mut images = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    for pin in pins {
        let image = pin.download(auth).await?;
        let id = pin.checked_id(&image)?;
        verify_version(cfg, pin, &image)?;
        images.insert(pin.service.clone(), id);
        if !pin.manifest.is_empty() {
            manifests.insert(pin.service.clone(), pin.manifest.clone());
        } else if let Some(digest) = previous.get(&pin.service) {
            manifests.insert(pin.service.clone(), digest.clone());
        }
    }
    Ok(Images {
        review: Reviewed {
            hash: cfg.template_hash.clone(),
            images,
        },
        manifests,
    })
}

fn database(image: &str) -> Option<&'static str> {
    match crate::software::canonical_repository(image).as_str() {
        "docker.io/library/postgres" => Some("postgres"),
        "docker.io/library/mariadb" => Some("mariadb"),
        "docker.io/library/redis" => Some("redis"),
        "ghcr.io/immich-app/postgres" | "docker.io/valkey/valkey" | "docker.io/library/mysql" => {
            Some("special")
        }
        _ => None,
    }
}

fn check_service_version(template: &str, service: &str, old: &str, next: &str) -> Result<()> {
    if old == next || old.is_empty() || next.is_empty() {
        return Ok(());
    }
    if let Some(family) = database(old).or_else(|| database(next)) {
        // Unknown layouts and database-specific images require a separately
        // reviewed migration. Never infer compatibility from an alias.
        ensure!(
            repository(old) == repository(next) && family != "special",
            Msg("server.recipe_update.upgrade_path")
        );
        crate::template_tags::transition(family, version(old), version(next))?;
    } else if service == "app" && crate::template_tags::catalog_only(template).is_none() {
        crate::template_tags::transition(template, version(old), version(next))?;
    }
    Ok(())
}

async fn services(
    changes: &mut Proposed,
    auth: &Auth,
    current: &BTreeMap<String, String>,
) -> Result<Vec<Pin>> {
    let before = &changes.before["services"];
    let after = &changes.after["services"];
    let mut list = Vec::new();
    let mut pins = Vec::new();
    let mut new_major = false;
    let mut unknown_version = false;
    let image_change = changes.report["proposed_tag"].is_string();
    let same_recipe = changes.report["installed"] == changes.report["revision"];
    let mut replaced = false;
    ensure!(
        names(before) == current.keys().cloned().collect(),
        Msg("server.apps.compare_images")
    );
    let mut any = !same_recipe || changes.report["legacy"] == true;
    for name in names(before).union(&names(after)) {
        let a = &before[name];
        let b = &after[name];
        let (mut row, branch) = service_delta(a, b);
        let prior = field(a, "image");
        let image = field(b, "image");
        row["service"] = json!(name);
        if !access(b).is_subset(&access(a)) {
            changes.reasons.push(crate::language::Text {
                key: "server.recipe_update.grants",
                args: serde_json::json!({"name":name}),
            });
        }
        if !a.is_null() && (b.is_null() || repository(prior) != repository(image)) {
            changes.reasons.push(crate::language::Text {
                key: "server.recipe_update.source",
                args: serde_json::json!({"name":name}),
            });
        }
        let compatible = check_service_version(&changes.cfg.template, name, prior, image);
        if let Err(error) = &compatible {
            changes.reasons.push(
                crate::problem::presentation(error)
                    .unwrap_or_else(|| Msg("server.recipe_update.upgrade_path").presentation()),
            );
        }
        if !a.is_null() && a["volumes"] != b["volumes"] && !a["volumes"].is_null() {
            changes.reasons.push(crate::language::Text {
                key: "server.recipe_update.mounts",
                args: serde_json::json!({"name":name}),
            });
        }
        let old = current.get(name).map(String::as_str).unwrap_or_default();
        row["current_digest"] = json!(old);
        if !b.is_null()
            && compatible.is_ok()
            && (a.is_null() || repository(prior) == repository(image))
        {
            let pin = if image == prior
                && versions::image_id(old)
                && (image.contains('@')
                    || (!same_recipe && !image_change)
                    || !crate::template_tags::coupled(&changes.cfg.template, name))
            {
                Some(Pin {
                    service: name.clone(),
                    reference: image.into(),
                    manifest: String::new(),
                    config: old.into(),
                })
            } else {
                match Pin::resolve(auth, name, image).await {
                    Ok(pin) => Some(pin),
                    Err(err) => {
                        changes
                            .reasons
                            .push(crate::problem::presentation(&err).unwrap_or_else(|| Text {
                                key: "server.recipe_update.registry",
                                args: json!({"service":name}),
                            }));
                        None
                    }
                }
            };
            if let Some(pin) = pin {
                row["next_digest"] = json!(pin.target(old));
                row["manifest"] = json!(pin.manifest);
                if old != pin.target(old) {
                    replaced = true;
                    new_major |= branch;
                    if name == "app"
                        && !a.is_null()
                        && crate::template_tags::catalog_only(&changes.cfg.template).is_none()
                    {
                        unknown_version = !crate::template_tags::known(version(image))
                            || !crate::template_tags::known(version(prior));
                    }
                    if image == prior {
                        row["change"] = json!("digest");
                    }
                    any = true;
                }
                pins.push(pin);
            }
        }
        list.push(row);
    }
    changes.report["major"] = json!(new_major);
    changes.report["unknown_version"] = json!(unknown_version);
    changes.report["services"] = json!(list);
    let selection = image_change && changes.report["selection_changed"] == true;
    changes.report["selection_only"] = json!(selection && !replaced && pins.len() == current.len());
    changes.report["changed"] = json!(any || selection);
    Ok(pins)
}

fn stamp(
    item: &Deployment,
    req: &Request,
    pins: &[Pin],
    backup: &str,
    expires: i64,
) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        "template-plan-v2",
        std::env::consts::ARCH,
        item.fingerprint()?,
        &req.revision,
        &req.image_tag,
        &req.values,
        pins,
        backup,
        expires,
    ))?))
}
pub(crate) fn check(report: &Value, approval: &Approval, now: i64) -> Result<()> {
    ensure!(
        approval.confirm
            && approval.plan == report["plan"]
            && approval.expires > now
            && approval.expires <= now + 900,
        crate::language::Msg("server.apps.plan_changed")
    );
    ensure!(
        report["changed"] == true && report["blocked"].as_array().is_some_and(|x| x.is_empty()),
        crate::language::Msg("server.apps.unavailable")
    );
    ensure!(
        report["major"] != true || approval.major,
        crate::language::Msg("server.apps.major")
    );
    ensure!(
        report["unknown_version"] != true || approval.unknown_version,
        Msg("server.recipe_update.unknown_version")
    );
    ensure!(
        report["legacy"] != true || approval.reviewed_legacy,
        crate::language::Msg("server.apps.verify_previous")
    );
    Ok(())
}

pub(crate) fn saved_images(root: &Path, item: &Deployment) -> Result<BTreeMap<String, String>> {
    let current: BTreeMap<String, String> = serde_json::from_slice(&runtime::read_limited(
        &runtime::control_dir(root, item).join("compose-images.json"),
        64 * 1024,
    )?)?;
    ensure!(
        !current.is_empty() && current.values().all(|id| versions::image_id(id)),
        Msg("server.apps.compare_images")
    );
    Ok(current)
}

pub async fn execute(root: &Path, req: Request) -> Result<Value> {
    if let Some(expires) = req.review_expires {
        ensure!(
            req.approval.is_none() && expires > crate::now() && expires <= crate::now() + 900,
            Msg("server.apps.plan_changed")
        );
    }
    let _hold = runtime::lock(root)?;
    let item = runtime::active(root, &req.id)?;
    ensure!(
        !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
        Msg("server.deploy.reconcile")
    );
    ensure!(
        !item.config.template.is_empty(),
        crate::language::Msg("server.apps.not_template")
    );
    let dir = runtime::control_dir(root, &item);
    let source = if dir.join("template.yaml").try_exists()? {
        runtime::read_limited(&dir.join("template.yaml"), 112 * 1024)?
    } else {
        recipes::bytes(&item.config)?.into_owned()
    };
    let mut changes = candidate(&item, &source, &req)?;
    let current = saved_images(root, &item)?;
    changes.report["template_images"]["app_digest"] = json!(current.get("app"));
    if changes.report["legacy"] == true {
        let mut saved: Value = serde_json::from_slice(&runtime::read_limited(
            &dir.join("compose.json"),
            1024 * 1024,
        )?)?;
        for (name, service) in saved["services"]
            .as_object_mut()
            .ok_or(crate::language::Msg("server.apps.install_details"))?
        {
            service["image"] = changes.before["services"][name]["image"].clone();
            service
                .as_object_mut()
                .ok_or(crate::language::Msg("server.backup.service"))?
                .remove("labels");
        }
        if saved != changes.before {
            changes
                .reasons
                .push(Msg("server.recipe_update.compose").into());
        }
    }
    let auth = Auth::from_config(root, &changes.cfg)?;
    let pins = services(&mut changes, &auth, &current).await?;
    let (_, _, free, _) = crate::metrics::space(root)?;
    changes.report["free"] = json!(free);
    let needed = changes.report["disk"]
        .as_u64()
        .unwrap_or_default()
        .saturating_mul(1024 * 1024 * 1024);
    if changes.report["selection_only"] != true && free < needed.max(100 * 1024 * 1024) {
        changes
            .reasons
            .push(Msg("server.recipe_update.space").into())
    }
    if !item.runtime.running {
        changes
            .reasons
            .push(Msg("server.recipe_update.start").into())
    }
    let backup = if changes.report["changed"] != true
        || changes.report["selection_only"] == true
        || names(&changes.before["volumes"]).is_empty()
    {
        String::new()
    } else {
        match crate::backups::require_verified(root, &item, req.approval.is_some()).await {
            Ok(id) => id,
            Err(e) => {
                changes.report["backup_only_block"] = json!(changes.reasons.is_empty());
                changes.report["needs_backup"] = json!(true);
                let reason = crate::problem::presentation(&e)
                    .unwrap_or_else(|| Msg("server.recipe_update.backup_check").presentation());
                changes.reasons.push(Text {
                    key: "server.recipe_update.backup",
                    args: json!({"reason":reason}),
                });
                String::new()
            }
        }
    };
    changes.report["backup"] = json!(backup);
    changes.report["blocked"] = json!(
        changes
            .reasons
            .iter()
            .map(Text::english)
            .collect::<Vec<_>>()
    );
    changes.report["blocked_labels"] = json!(changes.reasons);
    let expires = req
        .approval
        .as_ref()
        .map(|a| a.expires)
        .or(req.review_expires)
        .unwrap_or_else(|| crate::now() + 900);
    changes.report["plan"] = json!(stamp(&item, &req, &pins, &backup, expires)?);
    changes.report["basis"] = json!(stamp(&item, &req, &pins, &backup, 0)?);
    changes.report["care_basis"] = json!(crate::backups::care_update_basis(
        root,
        &item,
        (
            "template",
            &req.revision,
            &req.values,
            &req.image_tag,
            std::env::consts::ARCH,
            &pins
        ),
    )?);
    changes.report["release"] = json!(item.runtime.release);
    changes.report["expires"] = json!(expires);
    let Some(approval) = req.approval else {
        if req.review_expires.is_none()
            && req.image_tag.is_none()
            && changes.report["template_images"]["enabled"] == true
        {
            drop(_hold);
            changes.report["tag_offers"] =
                crate::template_tags::discovery(root, &item.config, &changes.before).await;
        }
        return Ok(changes.report);
    };
    check(&changes.report, &approval, crate::now())?;
    let old = item.fingerprint()?;
    let selected_only = changes.report["selection_only"] == true;
    let fetched = if selected_only {
        // Even when two tags alias the same images, the labels and database
        // version must support the new selection. Do not fetch any layers.
        for pin in pins.iter().filter(|pin| !pin.manifest.is_empty()) {
            let id = current
                .get(&pin.service)
                .ok_or(Msg("server.apps.compare_images"))?;
            let image = versions::inspect("image", id).await?;
            ensure!(
                &pin.checked_id(&image)? == id,
                Msg("server.apps.compare_images")
            );
            verify_version(&changes.cfg, pin, &image)?;
        }
        None
    } else {
        Some(fetch_images(&changes.cfg, &auth, &pins, &item.runtime.registry_manifests).await?)
    };
    ensure!(
        old == runtime::active(root, &req.id)?.fingerprint()?,
        crate::language::Msg("server.apps.instance_change")
    );
    if req.image_tag.is_some() || item.config.image_tag.is_some() {
        crate::containers::verify_template_images(&item, &current).await?;
    }
    let installed = if let Some(fetched) = fetched {
        runtime::apply_template(root, item, changes.cfg, &fetched.review, fetched.manifests).await?
    } else {
        let mut selected = item.clone();
        selected.config.image_tag = changes.cfg.image_tag;
        selected.config.template_hash = changes.cfg.template_hash;
        selected.runtime.template_image_id = current.get("app").cloned();
        for pin in &pins {
            if !pin.manifest.is_empty() {
                selected
                    .runtime
                    .registry_manifests
                    .insert(pin.service.clone(), pin.manifest.clone());
            }
        }
        save_choice(root, &item, &selected)?;
        selected
    };
    Ok(json!(installed))
}

// The active receipt is authoritative if fsync fails after a rename. If
// only the history copy was written, put its prior choice back as well.
fn save_choice(root: &Path, current: &Deployment, next: &Deployment) -> Result<()> {
    if let Err(failure) = runtime::save(root, next) {
        let actual = runtime::active(root, &current.config.id())?.fingerprint()?;
        if actual == next.fingerprint()? {
            return Ok(());
        }
        ensure!(
            actual == current.fingerprint()?,
            Msg("server.apps.instance_change")
        );
        crate::util::write_atomic(
            &runtime::control_dir(root, current).join("manifest.json"),
            serde_json::to_vec(current)?,
            0o600,
        )?;
        return Err(failure);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checked_images_match_only_the_reviewed_manifest_or_configuration_on_this_platform()
    -> Result<()> {
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let id = |c: &str| format!("sha256:{}", c.repeat(64));
        let mut pin = Pin {
            service: "service".into(),
            reference: "service:1".into(),
            manifest: id("a"),
            config: id("b"),
        };
        for candidate in [&pin.manifest, &pin.config] {
            let mut image = json!({"Id":candidate,"Os":"linux","Architecture":arch});
            assert_eq!(pin.target(candidate), candidate);
            assert_eq!(&pin.checked_id(&image)?, candidate);
            image["Os"] = json!("windows");
            assert!(pin.checked_id(&image).is_err());
            image["Os"] = json!("linux");
            image["Architecture"] = json!("elsewhere");
            assert!(pin.checked_id(&image).is_err());
        }
        assert_eq!(pin.target(&id("c")), pin.config);
        assert!(
            pin.checked_id(&json!({"Id":id("c"),"Os":"linux","Architecture":arch}))
                .is_err()
        );
        pin.manifest.clear();
        assert!(
            pin.checked_id(&json!({"Id":id("a"),"Os":"linux","Architecture":arch}))
                .is_err()
        );
        assert!(
            pin.checked_id(&json!({"Id":"","Os":"linux","Architecture":arch}))
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn distinguishes_tags_moved_digests_configuration_and_major_migrations() {
        let src = json!({"image":"postgres:17.2-alpine@sha256:a","environment":{"APP_KEY":"do-not-return"}});
        for (image, kind, major) in [
            ("postgres:17.3-alpine", "tag", false),
            ("postgres:18.1-alpine", "tag", true),
            ("postgres:17.2-alpine@sha256:b", "digest", false),
            ("postgres:17.2-alpine@sha256:a", "configuration", false),
        ] {
            let (diff, branch) = service_delta(
                &src,
                &json!({"image":image,"environment":{"APP_KEY":"changed"}}),
            );
            assert_eq!(diff["change"], kind);
            assert_eq!(branch, major);
            assert_eq!(diff["variables"], json!(["APP_KEY"]));
            assert!(!diff.to_string().contains("do-not-return"));
        }
        assert_eq!(database("postgres:17"), Some("postgres"));
        assert_eq!(database("company/app:1"), None);
        assert_eq!(database("registry.test/postgres:17"), None);
    }
    #[test]
    fn confirmation_needs_the_current_review_backup_and_explicit_major() {
        let mut action = Approval {
            plan: "proof".into(),
            expires: 200,
            confirm: true,
            major: false,
            reviewed_legacy: false,
            unknown_version: false,
        };
        let mut report = json!({"plan":"proof","changed":true,"blocked":[],"major":true});
        assert!(check(&report, &action, 100).is_err());
        action.major = true;
        assert!(check(&report, &action, 100).is_ok());
        assert!(check(&report, &action, 200).is_err());
        report["blocked"] = json!(["нет копии"]);
        assert!(check(&report, &action, 100).is_err());
        report["blocked"] = json!([]);
        action.plan = "old".into();
        assert!(check(&report, &action, 100).is_err());
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    use crate::deploy::Runtime;
    fn example(id: &str) -> Result<(Deployment, Request, Vec<u8>)> {
        let source = templates::source(id)?.to_vec();
        let meta = templates::metadata(&source)?;
        let mut cfg: Config = serde_json::from_value(
            json!({"method":"compose","project":"site","instance":"prod","service":"app","template":id,
            "source":format!("templates/{id}/compose.yaml"),"version":meta.version,"port":meta.port,"ports":meta.ports,
            "template_hash":digest(&source),"domains":["info.example.org"]}),
        )?;
        for key in meta.secrets {
            cfg.env.insert(key, "a".repeat(32));
        }
        cfg.env.extend(meta.fields);
        let req = Request {
            id: cfg.id(),
            recipe: None,
            revision: cfg.template_hash.clone(),
            image_tag: None,
            review_expires: None,
            values: BTreeMap::new(),
            approval: None,
        };
        let item = Deployment {
            config: cfg,
            runtime: Runtime {
                release: "1".repeat(32),
                running: true,
                ..Default::default()
            },
        };
        Ok((item, req, source))
    }
    #[tokio::test]
    async fn preview_seals_registry_drift_and_alias_save_preserves_the_running_release()
    -> Result<()> {
        use crate::runtime::lifecycle_tests::SANDBOX;
        use std::fs;

        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let (mut item, mut req, source) = example("it-tools")?;
        item.config.image_tag = Some("latest".into());
        item.config.domains.clear();
        item.config.bind = 18080;
        let image = format!("sha256:{}", digest("image-a"));
        let manifest = format!("sha256:{}", digest("manifest-a"));
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let publish = |hash: &str| {
            fs::write(
                root.join("manifest"),
                json!({
                    "Descriptor":{"digest":hash,"platform":{"os":"linux","architecture":arch}},
                    "OCIManifest":{"config":{"digest":image}}
                })
                .to_string(),
            )
        };
        publish(&manifest)?;
        fs::write(
            root.join("image"),
            json!([{"Id":image,"Architecture":arch,"Os":"linux"}]).to_string(),
        )?;
        fs::write(
            root.join("container"),
            format!(
                "{}|{}|app|{}|true\n",
                item.config.runtime(),
                &item.runtime.release[..12],
                image
            ),
        )?;
        fs::write(
            root.join("docker.sh"),
            r#"set -eu
cd "$FIXTURE"
echo "$1 $2" >> calls
case "$1 $2" in
    "manifest inspect") cat manifest ;;
    "image inspect") cat image ;;
    "container inspect") cat container ;;
    *) exit 1 ;;
esac
"#,
        )?;
        SANDBOX
            .scope(root.into(), async {
                let first = runtime::preview_on(root, &item.config, false).await?;
                assert_eq!(first["template_hash"], digest(&source));
                assert_ne!(first["hash"], first["template_hash"]);
                assert_eq!(first["template_pins"][0]["manifest"], manifest);
                assert_eq!(first["template_pins"][0]["config"], image);
                publish(&format!("sha256:{}", digest("moved")))?;
                let drifted = install(root, &item.config, &source).await?;
                assert_ne!(first["hash"], drifted.hash);
                assert!(!runtime::state_dir(root, &req.id).exists());
                publish(&manifest)?;
                let dir = runtime::control_dir(root, &item);
                fs::create_dir_all(&dir)?;
                fs::write(dir.join("template.yaml"), &source)?;
                let ids = json!({"app":image}).to_string();
                fs::write(dir.join("compose-images.json"), &ids)?;
                item.runtime.targets.push("docker:sample-app-1".into());
                runtime::save(root, &item)?;
                req.image_tag = Some("1.2.3".into());
                let plan = execute(root, req.clone()).await?;
                assert!(plan["selection_only"] == true && plan["changed"] == true);
                assert_eq!(
                    runtime::active(root, &req.id)?.config.image_tag.as_deref(),
                    Some("latest")
                );
                req.approval = Some(serde_json::from_value(
                    json!({"plan":plan["plan"],"expires":plan["expires"],"confirm":true}),
                )?);
                execute(root, req.clone()).await?;
                let current = runtime::active(root, &req.id)?;
                assert_eq!(current.config.image_tag.as_deref(), Some("1.2.3"));
                assert_eq!(current.runtime.release, item.runtime.release);
                assert_eq!(current.runtime.registry_manifests["app"], manifest);
                assert_eq!(current.runtime.targets, item.runtime.targets);
                assert_eq!(fs::read_to_string(dir.join("compose-images.json"))?, ids);
                assert_eq!(
                    fs::read(dir.join("manifest.json"))?,
                    serde_json::to_vec(&current)?
                );
                assert!(
                    execute(root, req).await.is_err(),
                    "a stale confirmation must not apply twice"
                );
                let calls = fs::read_to_string(root.join("calls"))?;
                assert!(calls.lines().all(|op| matches!(
                    op,
                    "manifest inspect" | "image inspect" | "container inspect"
                )));
                Ok(())
            })
            .await
    }

    #[test]
    fn image_confirmation_binds_the_instance_recipe_choice_and_exact_platform_images() -> Result<()>
    {
        let (mut item, mut req, _) = example("it-tools")?;
        item.config.image_tag = Some("latest".into());
        req.image_tag = Some("1.2.3".into());
        let mut pins = vec![Pin {
            service: "app".into(),
            reference: "corentinth/it-tools:latest".into(),
            manifest: format!("sha256:{}", digest("manifest")),
            config: format!("sha256:{}", digest("config")),
        }];
        let review = |item: &Deployment, req: &Request, pins: &[Pin]| -> Result<(String, String)> {
            Ok((
                install_hash(&item.config, &req.revision, pins)?,
                stamp(item, req, pins, "backup", 1234)?,
            ))
        };
        let first = review(&item, &req, &pins)?;
        let changed = |next: (String, String)| {
            assert_ne!(first.0, next.0);
            assert_ne!(first.1, next.1);
        };
        item.config.instance = "second".into();
        changed(review(&item, &req, &pins)?);
        item.config.instance = "prod".into();
        item.config.image_tag = Some("stable".into());
        changed(review(&item, &req, &pins)?);
        item.config.image_tag = Some("latest".into());
        let original = req.revision.clone();
        req.revision = digest("new-recipe");
        changed(review(&item, &req, &pins)?);
        req.revision = original;
        pins[0].manifest = format!("sha256:{}", digest("other-platform"));
        changed(review(&item, &req, &pins)?);
        pins[0].manifest = format!("sha256:{}", digest("manifest"));
        pins[0].config = format!("sha256:{}", digest("new-config"));
        changed(review(&item, &req, &pins)?);
        Ok(())
    }

    #[tokio::test]
    async fn an_older_built_in_stays_authoritative_for_images_until_a_catalog_review() -> Result<()>
    {
        let (mut item, mut req, source) = example("it-tools")?;
        let temp = tempfile::tempdir()?;
        let dir = runtime::control_dir(temp.path(), &item);
        std::fs::create_dir_all(&dir)?;
        let prior = std::str::from_utf8(&source)?
            .replace("port: 80", "port: 8080")
            .replace("expose: [\"80\"]", "expose: [\"8080\"]");
        let old = format!("# Installed revision\n{prior}").into_bytes();
        item.config.port = 8080;
        item.config.template_hash = digest(&old);
        item.config.image_tag = Some("1.2.3".into());
        std::fs::write(dir.join("template.yaml"), &old)?;
        runtime::save(temp.path(), &item)?;
        let active = runtime::active(temp.path(), &item.config.id())?;
        let mut edit: Config = serde_json::from_value(serde_json::to_value(&active.config)?)?;
        assert!(
            edit.validate().is_err(),
            "the current recipe requires a different port"
        );
        runtime::configure_access(temp.path(), &mut edit)?;
        assert_eq!(edit.port, 8080);
        assert_eq!(
            runtime::preview_on(temp.path(), &edit, false).await?["hash"],
            digest(&old)
        );
        assert_eq!(recipes::bytes(&active.config)?.as_ref(), old);
        assert_eq!(recipes::applied(&active.config)?["hash"], digest(&old));
        assert!(!serde_json::to_string(&active)?.contains("Installed revision"));
        let next = candidate(&active, &old, &req)?;
        assert!(
            next.reasons
                .iter()
                .any(|e| e.key == "server.recipe_update.http")
        );
        assert_eq!(recipes::bytes(&next.cfg)?.as_ref(), source);
        assert_eq!(next.cfg.image_tag, active.config.image_tag);
        req.image_tag = Some("1.2.4".into());
        assert!(
            candidate(&active, &old, &req).is_err(),
            "an image operation cannot approve a recipe change"
        );
        req.revision = digest(&old);
        let selected = candidate(&active, &old, &req)?;
        assert!(selected.reasons.is_empty());
        assert_eq!(selected.cfg.port, 8080);
        assert_eq!(recipes::bytes(&selected.cfg)?.as_ref(), old);
        assert_eq!(selected.cfg.image_tag.as_deref(), Some("1.2.4"));
        assert_ne!(
            active.config_version(),
            Deployment {
                config: selected.cfg,
                runtime: active.runtime.clone()
            }
            .config_version()
        );
        assert!(candidate(&active, &source, &req).is_err());
        req.values.insert("LABEL".into(), "new".into());
        assert!(candidate(&active, &old, &req).is_err());
        let mut from_wire = serde_json::to_value(&active.config)?;
        from_wire["installed_source"] = json!(source);
        assert!(serde_json::from_value::<Config>(from_wire).is_err());
        Ok(())
    }

    #[test]
    fn catalog_and_image_operations_refuse_unverified_database_and_pair_changes() -> Result<()> {
        for (template, service, old, next) in [
            ("n8n", "db", "postgres:17.12-alpine", "postgres:latest"),
            (
                "n8n",
                "db",
                "docker.io/library/postgres:17.12-alpine",
                "docker.io/library/postgres:latest",
            ),
            (
                "wordpress",
                "db",
                "index.docker.io/mariadb:11.8.10",
                "index.docker.io/mariadb:11.8.9",
            ),
            ("n8n", "db", "postgres:17.12-alpine", "postgres:18.1-alpine"),
            ("nextcloud", "db", "mariadb:11.8.10", "mariadb:11.8.9"),
            ("wordpress", "db", "mariadb:11.8.10", "mariadb:11.9.0"),
            (
                "wordpress",
                "app",
                "wordpress:7.2.0-php8.5-apache",
                "wordpress:7.2.1-php8.4-apache",
            ),
            (
                "immich",
                "app",
                "ghcr.io/immich-app/immich-server:v4.0.1",
                "ghcr.io/immich-app/immich-server:v4.0.0",
            ),
            (
                "nextcloud",
                "app",
                "nextcloud:35.0.4-apache",
                "nextcloud:36.0.0-apache",
            ),
        ] {
            assert!(
                check_service_version(template, service, old, next).is_err(),
                "{old} -> {next}"
            );
        }
        check_service_version(
            "n8n",
            "db",
            "postgres:17.12-alpine",
            "postgres:17.13-alpine",
        )?;
        let (old, _, _) = example("n8n")?;
        let mut pin = Pin {
            service: "runner".into(),
            reference: "n8nio/runners:2.50.19".into(),
            manifest: format!("sha256:{}", digest("manifest")),
            config: format!("sha256:{}", digest("config")),
        };
        let labels = |v: &str| json!({"Config":{"Labels":{"org.opencontainers.image.version":v}}});
        verify_version(&old.config, &pin, &labels("2.50.19"))?;
        assert!(verify_version(&old.config, &pin, &labels("2.50.18")).is_err());
        pin.service = "db".into();
        for (reference, env) in [
            ("postgres:17.12-alpine", "PG_VERSION=17.12"),
            (
                "docker.io/library/postgres:17.12-alpine",
                "PG_VERSION=17.12",
            ),
            (
                "index.docker.io/mariadb:11.8.10",
                "MARIADB_VERSION=1:11.8.10+maria~ubu2404",
            ),
            ("mariadb:11.8.10", "MARIADB_VERSION=1:11.8.10+maria~ubu2404"),
            ("redis:8.8.6-alpine", "REDIS_VERSION=8.8.6"),
        ] {
            pin.reference = reference.into();
            verify_version(&old.config, &pin, &json!({"Config":{"Env":[env]}}))?;
            for other in [json!({"Config":{"Env":["PG_VERSION=18.0"]}}), json!({})] {
                assert!(verify_version(&old.config, &pin, &other).is_err());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn pending_template_publication_rejects_tag_selection_without_touching_receipts()
    -> Result<()> {
        let root = tempfile::tempdir()?;
        let (mut item, mut request, _) = example("it-tools")?;
        let dir = runtime::control_dir(root.path(), &item);
        std::fs::create_dir_all(&dir)?;
        item.runtime.publication_pending = true;
        item.runtime.recovery = "publication".into();
        runtime::save(root.path(), &item)?;
        request.image_tag = Some("latest".into());
        let err = execute(root.path(), request).await.unwrap_err();
        assert_eq!(
            crate::problem::presentation(&err).unwrap().key,
            "server.deploy.reconcile"
        );
        assert_eq!(
            runtime::active(root.path(), &item.config.id())?.fingerprint()?,
            item.fingerprint()?
        );
        assert_eq!(
            std::fs::read(dir.join("manifest.json"))?,
            serde_json::to_vec(&item)?
        );
        Ok(())
    }

    #[test]
    fn tag_selection_uses_the_installed_recipe_and_keeps_other_services() -> Result<()> {
        let (old, original, source) = example("n8n")?;
        let mut input = serde_json::to_value(&original)?;
        input["image_tag"] = json!("2.50.20");
        let request: Request = serde_json::from_value(input)?;
        let plan = candidate(&old, &source, &request)?;
        assert!(plan.reasons.is_empty(), "{:?}", plan.reasons);
        for service in ["app", "runner"] {
            let before = field(&plan.before["services"][service], "image");
            let after = field(&plan.after["services"][service], "image");
            assert_eq!(repository(before), repository(after));
            assert_eq!(version(after), "2.50.20");
        }
        assert_eq!(plan.before["services"]["db"], plan.after["services"]["db"]);
        assert_eq!(plan.cfg.template_hash, old.config.template_hash);
        assert_eq!(recipes::bytes(&plan.cfg)?.as_ref(), source);
        assert_eq!(serde_json::to_value(&plan.cfg)?["image_tag"], "2.50.20");
        assert!(
            serde_json::to_value(&old.config)?
                .get("image_tag")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn install_tag_keeps_catalog_immutable_and_does_not_change_a_sibling() -> Result<()> {
        let (old, _, source) = example("it-tools")?;
        let mut input = serde_json::to_value(&old.config)?;
        input["image_tag"] = json!("latest");
        let cfg: Config = serde_json::from_value(input)?;
        cfg.validate()?;
        let chosen = crate::compose::plan(&source, &cfg, "preview")?;
        let unchanged = crate::compose::plan(&source, &old.config, "preview")?;
        assert_eq!(
            chosen.model["services"]["app"]["image"],
            "corentinth/it-tools:latest"
        );
        assert_ne!(
            unchanged.model["services"]["app"]["image"],
            chosen.model["services"]["app"]["image"]
        );
        assert_eq!(recipes::bytes(&cfg)?.as_ref(), source);
        assert_eq!(source, templates::source("it-tools")?);
        Ok(())
    }
    #[tokio::test]
    async fn joint_template_review_tolerates_only_renewed_compose_addresses() -> Result<()> {
        // The pinned built-in image needs neither Docker nor a registry.
        let (mut item, req, source) = example("headscale")?;
        item.runtime.endpoint = Some("172.18.0.2:8080".into());
        let root = tempfile::tempdir()?;
        let dir = runtime::control_dir(root.path(), &item);
        std::fs::create_dir_all(&dir)?;
        let mut installed = BTreeMap::from([("app", format!("sha256:{}", "1".repeat(64)))]);
        let plan = crate::compose::plan(&source, &item.config, &item.runtime.release[..12])?;
        std::fs::write(dir.join("compose.json"), serde_json::to_vec(&plan.model)?)?;
        std::fs::write(dir.join("template.yaml"), &source)?;
        std::fs::write(
            dir.join("compose-images.json"),
            serde_json::to_vec(&installed)?,
        )?;
        runtime::save(root.path(), &item)?;
        let before = execute(root.path(), req.clone()).await?;
        assert!(before["care_basis"].is_string() && before["needs_backup"] != true);
        assert!(!root.path().join("recovery").exists());
        item.runtime.endpoint = Some("172.18.0.3:8080".into());
        item.runtime.changed += 1;
        runtime::save(root.path(), &item)?;
        let after = execute(root.path(), req.clone()).await?;
        assert_eq!(before["care_basis"], after["care_basis"]);
        assert_ne!(before["basis"], after["basis"]);
        assert_ne!(before["plan"], after["plan"]);
        let mut changed = item.clone();
        changed.runtime.endpoint = Some("172.18.0.3:8081".into());
        runtime::save(root.path(), &changed)?;
        assert_ne!(
            execute(root.path(), req.clone()).await?["care_basis"],
            before["care_basis"]
        );
        runtime::save(root.path(), &item)?;
        installed.insert("app", format!("sha256:{}", "4".repeat(64)));
        std::fs::write(
            dir.join("compose-images.json"),
            serde_json::to_vec(&installed)?,
        )?;
        assert_ne!(
            execute(root.path(), req).await?["care_basis"],
            before["care_basis"]
        );
        Ok(())
    }

    #[tokio::test]
    async fn n8n_together_stale_inputs_and_backup_gate() -> Result<()> {
        let (mut item, mut req, src) = example("n8n")?;
        let source = std::str::from_utf8(&src)?
            .replace("Europe/Moscow", "UTC")
            .into_bytes();
        item.config.template_hash = digest(&source);
        item.config.env.insert("TZ".into(), "Europe/Paris".into());
        let mut next = candidate(&item, &source, &req)?;
        assert_eq!(next.cfg.env, item.config.env);
        assert!(next.reasons.is_empty(), "{:?}", next.reasons);
        assert_eq!(next.cfg.domains, item.config.domains);
        let ids = ["app", "runner", "db"]
            .into_iter()
            .map(|name| (name.into(), format!("sha256:{}", digest(name))))
            .collect();
        let pins = services(&mut next, &Auth::default(), &ids).await?;
        assert_eq!(pins.len(), 3);
        assert!(!next.report.to_string().contains(&"a".repeat(32)));
        let old = stamp(&item, &req, &pins, "copy1", 200)?;
        assert_ne!(old, stamp(&item, &req, &pins, "copy2", 200)?);
        item.config.bind = 19000;
        assert_ne!(old, stamp(&item, &req, &pins, "copy1", 200)?);
        let root = tempfile::tempdir()?;
        let dir = runtime::control_dir(root.path(), &item);
        std::fs::create_dir_all(&dir)?;
        runtime::save(root.path(), &item)?;
        std::fs::write(dir.join("template.yaml"), &source)?;
        std::fs::write(dir.join("compose-images.json"), serde_json::to_vec(&ids)?)?;
        let preview = execute(root.path(), req.clone()).await?;
        assert!(preview["needs_backup"] == true);
        for (tag, warning) in [
            ("en", "verified backup"),
            ("ru", "проверенная копия"),
            ("de", "geprüfte Sicherung"),
        ] {
            let mut shown = preview.clone();
            crate::language::resolve("panel", tag)
                .scope(async { crate::dependencies::present("template-plan", &mut shown) })
                .await;
            assert!(shown["blocked"][0].as_str().unwrap().contains(warning));
            assert_eq!(
                shown["blocked_labels"][0]["key"],
                "server.recipe_update.backup"
            );
            for key in [
                "plan",
                "care_basis",
                "basis",
                "revision",
                "release",
                "expires",
                "backup",
                "major",
                "legacy",
            ] {
                assert_eq!(shown[key], preview[key]);
            }
            assert!(!shown.to_string().contains(&"a".repeat(32)));
        }
        req.approval = Some(serde_json::from_value(
            json!({"plan":preview["plan"],"expires":preview["expires"],"confirm":true}),
        )?);
        assert!(execute(root.path(), req.clone()).await.is_err());
        assert_eq!(
            runtime::active(root.path(), &req.id)?.runtime.release,
            item.runtime.release
        );
        req.revision = "catalog-changed".into();
        assert!(candidate(&item, &source, &req).is_err());
        let invalid = Reviewed {
            hash: req.revision,
            images: BTreeMap::new(),
        };
        assert!(
            runtime::apply_template(root.path(), item, next.cfg, &invalid, BTreeMap::new())
                .await
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn network_recipes_preserve_domain_acls_and_hidden_credentials_on_update() -> Result<()> {
        for id in ["headscale", "adguard-home"] {
            let (mut current, request, source) = example(id)?;
            if id == "adguard-home" {
                current.config.bind = 18902;
                current.config.domains.clear();
                current.config.dns = Some(serde_json::from_value(
                    json!({"interface":"wg0","address":"10.70.0.1",
                    "clients":["10.70.0.22/32"],"confirm":true}),
                )?);
            }
            // Model a prior release with a different pinned image.
            let mut older = String::from_utf8(source)?;
            let pos = older.find("@sha256:").unwrap() + 8;
            older.replace_range(pos..pos + 64, &"b".repeat(64));
            current.config.template_hash = digest(older.as_bytes());
            let next = candidate(&current, older.as_bytes(), &request)?;
            assert!(next.reasons.is_empty(), "{:?}", next.reasons);
            assert!(next.cfg.dns == current.config.dns);
            assert_eq!(next.cfg.domains, current.config.domains);
            assert_eq!(next.cfg.bind, current.config.bind);
            assert_eq!(next.cfg.env, current.config.env);
            assert!(!next.report.to_string().contains(&"a".repeat(32)));
            if id == "adguard-home" {
                let name = field(&next.after["services"]["dns"]["configs"][0], "source");
                assert!(name.starts_with("acl-"));
                assert_eq!(next.after["configs"][name], json!({"file":"./Corefile"}));
                let dir = tempfile::tempdir()?;
                crate::network_templates::write_config(dir.path(), &next.cfg)?;
                assert!(
                    std::fs::read_to_string(dir.path().join("Corefile"))?
                        .contains("allow net 10.70.0.22/32")
                );
                assert_eq!(next.after["services"]["app"]["network_mode"], "service:dns");
            } else {
                let name = field(&next.after["services"]["app"]["configs"][0], "source");
                assert_eq!(
                    next.after["configs"][name],
                    json!({"file":"./headscale.yaml"})
                );
                assert!(
                    crate::network_templates::headscale_config(&next.cfg)?
                        .contains("https://info.example.org")
                );
            }
        }
        Ok(())
    }
    #[test]
    fn client_udp_override_is_not_replaced_by_a_new_default() -> Result<()> {
        let (mut client, req, source) = example("wg-easy")?;
        client
            .config
            .env
            .insert("PUBLIC_HOST".into(), "vpn.example.org".into());
        client.config.ports[0].host = 60123;
        client.config.ports[0].target = 60123;
        client.config.ports[0].public = true;
        let prior = std::str::from_utf8(&source)?
            .replace("51820", "40123")
            .into_bytes();
        client.config.template_hash = digest(&prior);
        let updated = candidate(&client, &prior, &req)?;
        assert!(updated.reasons.is_empty(), "{:?}", updated.reasons);
        assert_eq!(updated.cfg.ports, client.config.ports);
        assert_eq!(updated.cfg.env, client.config.env);
        Ok(())
    }
}
