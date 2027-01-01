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
    // Generic Compose injects user variables into the primary service.
    // Template releases keep placeholders in compose.json and use an env file.
    comparison.env.clear();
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
    raw.env.clear();
    let mut after = crate::compose::plan(&bytes, &raw, "review")?.model;
    if (cfg.ports.len() == meta.ports.len() || cfg.template == "3x-ui")
        && let Err(error) = templates::configure(&mut after, &cfg)
    {
        if image_change || cfg.image_tag.is_none() || cfg.template_hash == old.template_hash {
            return Err(error);
        }
        // Show the conflicting catalog requirement without losing the
        // installed recipe's independent image offers. Never approve this plan.
        let mut catalog = cfg.clone();
        catalog.image_tag = None;
        templates::configure(&mut after, &catalog)?;
        blockers.push(Msg("server.recipe_update.catalog_tag_conflict").into());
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

// Never expose image environment values. Conflicting declarations cannot
// establish which version or data directory the container would use.
fn image_env<'a>(image: &'a Value, key: &str) -> Option<&'a str> {
    let mut values = image["Config"]["Env"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|line| line.strip_prefix(key));
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

fn verify_version(cfg: &Config, pin: &Pin, image: &Value) -> Result<()> {
    if matches!(cfg.template.as_str(), "n8n" | "immich")
        && crate::template_tags::coupled(&cfg.template, &pin.service)
    {
        let label = field(
            &image["Config"]["Labels"],
            "org.opencontainers.image.version",
        );
        let expected = version(&pin.reference);
        ensure!(
            !label.is_empty()
                && label.strip_prefix('v').unwrap_or(label)
                    == expected.strip_prefix('v').unwrap_or(expected),
            Msg("server.recipe_update.linked_tag")
        );
    }
    let kind = database(&pin.reference);
    let (family, variable) = match kind {
        Some("postgres" | "immich-postgres") => ("postgres", "PG_VERSION="),
        Some("mariadb") => ("mariadb", "MARIADB_VERSION="),
        Some("redis") => ("redis", "REDIS_VERSION="),
        _ => return Ok(()),
    };
    let incompatible = Msg("server.recipe_update.upgrade_path");
    let tag = version(&pin.reference);
    let selected = tag.split('-').next().unwrap_or_default();
    let branch = selected.split('.').next().unwrap_or_default();
    let major = branch.parse::<u64>().map_err(|_| incompatible)?;
    // Debian packages may include an epoch and a distribution suffix.
    let actual = image_env(image, variable).ok_or(incompatible)?;
    let actual = actual.split_once(':').map_or(actual, |(_, value)| value);
    let actual = actual.split(['+', '-']).next().ok_or(incompatible)?;
    if kind == Some("immich-postgres") {
        // The signed VectorChord tag names the PostgreSQL major only.
        ensure!(
            actual
                .split_once('.')
                .is_some_and(|(v, patch)| { v == selected && patch.parse::<u64>().is_ok() }),
            incompatible
        );
    } else {
        ensure!(
            actual == selected && crate::template_tags::known(tag),
            incompatible
        );
    }

    // A changed VOLUME can hide existing data behind an anonymous mount.
    // Check the installed recipe, including databases of linked templates.
    let model: Value = serde_saphyr::from_slice(&recipes::bytes(cfg)?)?;
    let path =
        crate::template_tags::database_mount(family, &model["services"][&pin.service], major)
            .ok_or(incompatible)?;
    let mounts = &image["Config"]["Volumes"];
    ensure!(
        mounts
            .as_object()
            .is_some_and(|v| v.len() == 1 && v.contains_key(path))
            || family == "redis"
                && (mounts.is_null() || mounts.as_object().is_some_and(serde_json::Map::is_empty)),
        incompatible
    );
    if family == "postgres" {
        let directory = if major >= 18 {
            format!("{path}/{major}/docker")
        } else {
            path.to_owned()
        };
        ensure!(
            image_env(image, "PG_MAJOR=") == Some(branch)
                && image_env(image, "PGDATA=") == Some(directory.as_str()),
            incompatible
        );
    }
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
        "ghcr.io/immich-app/postgres" => Some("immich-postgres"),
        "docker.io/valkey/valkey" | "docker.io/library/mysql" => Some("special"),
        _ => None,
    }
}

// Compose down would detach the anonymous parent volume created by the old
// PostgreSQL 19 recipe. Even an ordinary restart must preserve that container
// until its administrator has exported and restored the database.
pub(crate) fn check_immich_storage(root: &Path, item: &Deployment) -> Result<()> {
    if item.config.template != "immich" {
        return Ok(());
    }
    let source = runtime::frozen_compose(root, item)?;
    let template: Value = serde_saphyr::from_slice(&source)?;
    let database = &template["services"]["database"];
    let image = field(database, "image");
    let migration = Msg("server.recipe_update.immich_storage");
    let pg = major(version(image)).ok_or(migration)?;
    let file = runtime::control_dir(root, item).join("compose.json");
    let installed: Value = serde_json::from_slice(&runtime::read_limited(&file, 1024 * 1024)?)?;
    ensure!(
        crate::template_tags::database_mount("postgres", &installed["services"]["database"], pg)
            .is_some(),
        migration
    );
    Ok(())
}

fn check_service_version(template: &str, service: &str, old: &str, next: &str) -> Result<()> {
    if old == next || old.is_empty() || next.is_empty() {
        return Ok(());
    }
    if let Some(family) = database(old).or_else(|| database(next)) {
        // Unknown layouts and database-specific images require a separately
        // reviewed migration. Never infer compatibility from an alias.
        ensure!(
            repository(old) == repository(next) && !matches!(family, "special" | "immich-postgres"),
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

pub async fn execute(root: &Path, mut req: Request) -> Result<Value> {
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
    let recipe_path = dir.join("template.yaml");
    let recorded = recipe_path.try_exists()?;
    let source = if recorded {
        runtime::read_limited(&recipe_path, 112 * 1024)?
    } else {
        recipes::bytes(&item.config)?.into_owned()
    };
    let mut changes = candidate(&item, &source, &req)?;
    if req.revision.is_empty() {
        // A legacy image request has no stored revision to send. Bind its
        // confirmation to the exact recipe recovered by the executor.
        req.revision.clone_from(&changes.cfg.template_hash);
    }
    if let Err(error) = check_immich_storage(root, &item) {
        changes.reasons.push(
            crate::problem::presentation(&error)
                .unwrap_or_else(|| Msg("server.recipe_update.immich_storage").presentation()),
        );
    }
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
            let mut offers =
                crate::template_tags::discovery(root, &item.config, &changes.before).await;
            if changes.report["installed"] != changes.report["revision"] {
                // A catalog comparison deliberately keeps unchanged image
                // references pinned. Check the installed tag separately.
                for &name in crate::template_tags::group(&item.config.template) {
                    let reference = field(&changes.before["services"][name], "image");
                    match Pin::resolve(&auth, name, reference).await {
                        Ok(pin) => {
                            let id = current.get(name).ok_or(Msg("server.apps.compare_images"))?;
                            if pin.target(id) != id {
                                offers["moved"] = json!(true);
                            }
                        }
                        Err(_) => offers["incomplete"] = json!(true),
                    }
                }
            }
            changes.report["tag_offers"] = offers;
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
        if !recorded && item.config.template_hash.is_empty() {
            // A tag-only decision keeps this release directory. Freeze the
            // reviewed legacy recipe before either receipt refers to its hash.
            ensure!(
                selected.config.template_hash == digest(&source),
                Msg("server.deploy.installed_revision")
            );
            crate::util::write_atomic(&recipe_path, &source, 0o600)?;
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
                let ids = json!({"app":image}).to_string();
                item.runtime.targets.push("docker:sample-app-1".into());
                // Before catalog hashes existed the private release contained
                // only the rendered Compose file and immutable image IDs.
                let mut legacy = item.clone();
                legacy.config.image_tag = None;
                legacy.config.template_hash.clear();
                let mut saved = crate::compose::plan(&source, &legacy.config, "review")?.model;
                saved["services"]["app"]["image"] = json!("local-app:111111111111");
                saved["services"]["app"]["labels"] = json!({"io.arivo.release":"111111111111"});
                fs::write(dir.join("compose.json"), serde_json::to_vec(&saved)?)?;
                fs::write(dir.join("compose-images.json"), &ids)?;
                runtime::save(root, &legacy)?;
                let mut choose = req.clone();
                choose.revision.clear();
                choose.image_tag = Some("1.2.3".into());
                let plan = execute(root, choose.clone()).await?;
                assert!(plan["legacy"] == true && plan["selection_only"] == true);
                assert!(!dir.join("template.yaml").exists());
                choose.approval = Some(serde_json::from_value(
                    json!({"plan":plan["plan"],"expires":plan["expires"],"confirm":true}),
                )?);
                assert!(execute(root, choose.clone()).await.is_err());
                assert!(!dir.join("template.yaml").exists());
                assert_eq!(
                    runtime::active(root, &req.id)?.fingerprint()?,
                    legacy.fingerprint()?
                );
                choose.approval.as_mut().unwrap().reviewed_legacy = true;
                execute(root, choose).await?;
                let recorded = runtime::active(root, &req.id)?;
                assert_eq!(recorded.config.template_hash, digest(&source));
                assert_eq!(recorded.config.image_tag.as_deref(), Some("1.2.3"));
                assert_eq!(recorded.runtime.release, legacy.runtime.release);
                assert_eq!(recorded.runtime.targets, legacy.runtime.targets);
                assert_eq!(fs::read(dir.join("template.yaml"))?, source);
                assert_eq!(fs::read_to_string(dir.join("compose-images.json"))?, ids);
                assert_eq!(
                    fs::read(dir.join("compose.json"))?,
                    serde_json::to_vec(&saved)?
                );
                // A new catalog revision cannot replace latest implicitly.
                // The independent check must still find its moved digest.
                let mut previous = item.clone();
                let prior = format!("# Older catalog\n{}", std::str::from_utf8(&source)?);
                previous.config.template_hash = digest(&prior);
                fs::write(dir.join("template.yaml"), prior)?;
                let before = format!("sha256:{}", digest("previous"));
                fs::write(
                    dir.join("compose-images.json"),
                    json!({"app":before}).to_string(),
                )?;
                runtime::save(root, &previous)?;
                let catalog = execute(root, req.clone()).await?;
                assert_eq!(catalog["tag_offers"]["moved"], true);
                assert_eq!(catalog["services"][0]["next_digest"], before);
                assert_eq!(
                    runtime::active(root, &req.id)?.fingerprint()?,
                    previous.fingerprint()?
                );
                fs::write(dir.join("template.yaml"), &source)?;
                fs::write(dir.join("compose-images.json"), &ids)?;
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

    #[tokio::test]
    async fn route_discovery_cannot_revert_an_approved_tag_of_the_same_image() -> Result<()> {
        use crate::{routes, runtime::lifecycle_tests::SANDBOX};
        use std::{fs, time::Duration};

        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let (mut item, req, _) = example("it-tools")?;
        item.config.image_tag = Some("latest".into());
        item.runtime.template_image_id = Some(format!("sha256:{}", digest("image-a")));
        item.runtime
            .registry_manifests
            .insert("app".into(), format!("sha256:{}", digest("manifest-a")));
        item.runtime.targets.push("docker:sample-app-1".into());
        item.runtime.primary = Some(item.runtime.targets[0].clone());
        item.runtime.endpoint = Some(format!("172.18.0.2:{}", item.config.port));
        let dir = runtime::control_dir(root, &item);
        fs::create_dir_all(&dir)?;
        runtime::save(root, &item)?;
        fs::write(
            root.join("routes.json"),
            serde_json::to_vec(&json!({
                "info.example.org":{"host":"info.example.org","instance":req.id,
                    "target":item.runtime.endpoint,"enabled":true,"external":false}
            }))?,
        )?;
        // Pause discovery after reading the deployment but before learning the new IP.
        fs::write(
            root.join("docker.sh"),
            format!(
                r#"set -eu
cd "$FIXTURE"
touch inspecting
while [ ! -e saved ]; do sleep 0.01; done
echo "/sample-app-1|{}|app|true|172.18.0.44"
"#,
                item.config.runtime()
            ),
        )?;
        SANDBOX
            .scope(root.into(), async {
                let choose = async {
                    tokio::time::timeout(Duration::from_secs(5), async {
                        while !root.join("inspecting").exists() {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    })
                    .await?;
                    let _lock = runtime::lock(root)?;
                    let mut selected = item.clone();
                    selected.config.image_tag = Some("1.2.3".into());
                    save_choice(root, &item, &selected)?;
                    fs::write(root.join("saved"), [])?;
                    Ok::<_, anyhow::Error>(())
                };
                let (refresh, saved) = tokio::join!(routes::refresh(root), choose);
                saved?;
                let assert_choice = || -> Result<()> {
                    let active = runtime::active(root, &req.id)?;
                    assert_eq!(active.config.image_tag.as_deref(), Some("1.2.3"));
                    assert_eq!(
                        fs::read(dir.join("manifest.json"))?,
                        serde_json::to_vec(&active)?
                    );
                    Ok(())
                };
                assert_choice()?;
                assert_eq!(
                    refresh.unwrap_err().downcast::<Msg>()?.0,
                    "server.gateway.release_changed"
                );
                assert!(!root.join("published").exists());
                routes::refresh(root).await?;
                assert_choice()?;
                let target = format!("172.18.0.44:{}", item.config.port);
                assert_eq!(routes::list(root)?["info.example.org"].target, target);
                assert_eq!(
                    runtime::active(root, &req.id)?.runtime.endpoint,
                    Some(target)
                );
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
    fn older_installations_compare_template_placeholders_and_preserve_variables() -> Result<()> {
        for id in ["postgres", "n8n", "3x-ui", "filebrowser"] {
            let (mut item, mut req, source) = example(id)?;
            item.config.template_hash.clear();
            if id != "n8n" {
                item.config.domains.clear();
            }
            let deployed = crate::compose::plan(&source, &item.config, "review")?.model;
            req.revision.clear();
            req.image_tag = Some(version(field(&deployed["services"]["app"], "image")).into());
            let plan = candidate(&item, &source, &req)?;
            assert!(plan.reasons.is_empty(), "{id}: {:?}", plan.reasons);
            assert_eq!(plan.report["legacy"], true);
            assert_eq!(plan.before, deployed, "{id}");
            assert_eq!(plan.after, deployed, "{id}");
            assert_eq!(plan.cfg.env, item.config.env, "{id}");
            assert!(!plan.report.to_string().contains(&"a".repeat(32)));
        }
        Ok(())
    }

    #[tokio::test]
    async fn untagged_catalog_checks_the_cached_group_before_creating_release_tags() -> Result<()> {
        use crate::runtime::lifecycle_tests::SANDBOX;
        use std::fs;

        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let (mut item, req, _) = example("n8n")?;
        let dir = runtime::control_dir(root, &item);
        fs::create_dir_all(&dir)?;
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            other => other,
        };
        let ids = ["app", "db", "runner"].map(|name| (name, format!("sha256:{}", digest(name))));
        for (name, id) in &ids {
            fs::write(root.join(name), id)?;
        }
        let ids = BTreeMap::from(ids);
        let save = |service: &str, config: &Value| {
            let id = &ids[service];
            fs::write(
                root.join(id),
                json!([{"Id":id,"Os":"linux","Architecture":arch,"Config":config}]).to_string(),
            )
        };
        let label = json!({"Labels":{"org.opencontainers.image.version":item.config.version}});
        let database = json!({"Env":["PG_VERSION=17.12","PG_MAJOR=17","PGDATA=/var/lib/postgresql/data"],
            "Volumes":{"/var/lib/postgresql/data":{}}});
        save("app", &label)?;
        save("db", &database)?;
        save("runner", &json!({}))?;
        fs::write(
            root.join("docker.sh"),
            r#"set -eu
cd "$FIXTURE"
echo "$1 $2" >> calls
case "$1 $2" in
    "image inspect")
        if [ "$3" = --format ]; then
            case "$5" in
                n8nio/n8n:*) cat app ;;
                n8nio/runners:*) cat runner ;;
                postgres:*) cat db ;;
                *) exit 1 ;;
            esac
        else
            cat "$4"
        fi ;;
    "tag "*|"compose "*) ;;
    *) exit 1 ;;
esac
"#,
        )?;
        SANDBOX
            .scope(root.into(), async {
                for expected in [
                    "server.recipe_update.linked_tag",
                    "server.recipe_update.upgrade_path",
                ] {
                    let error = crate::containers::prepare(
                        root,
                        &mut item,
                        Some(&req.revision),
                        None,
                        None,
                    )
                    .await
                    .unwrap_err();
                    assert_eq!(crate::problem::presentation(&error).unwrap().key, expected);
                    assert!(!dir.join("compose-images.json").exists());
                    assert!(
                        fs::read_to_string(root.join("calls"))?
                            .lines()
                            .all(|op| op == "image inspect")
                    );
                    save("runner", &label)?;
                    let mut moved = database.clone();
                    moved["Env"][2] = json!("PGDATA=/elsewhere");
                    save("db", &moved)?;
                }
                let (mut single, single_req, _) = example("postgres")?;
                let error = crate::containers::prepare(
                    root,
                    &mut single,
                    Some(&single_req.revision),
                    None,
                    None,
                )
                .await
                .unwrap_err();
                assert_eq!(
                    crate::problem::presentation(&error).unwrap().key,
                    "server.recipe_update.upgrade_path"
                );
                assert!(!dir.join("compose-images.json").exists());
                save("db", &database)?;
                crate::containers::prepare(root, &mut item, Some(&req.revision), None, None)
                    .await?;
                assert!(item.config.image_tag.is_none());
                assert_eq!(json!(saved_images(root, &item)?), json!(ids));
                let calls = fs::read_to_string(root.join("calls"))?;
                assert_eq!(calls.lines().filter(|op| op.starts_with("tag ")).count(), 3);
                assert!(!calls.contains("pull") && !calls.contains("manifest"));
                Ok(())
            })
            .await
    }

    #[test]
    fn incompatible_catalog_is_blocked_without_hiding_installed_image_choices() -> Result<()> {
        let (mut item, mut req, source) = example("wordpress")?;
        let older = std::str::from_utf8(&source)?.replace("php8.5-apache", "php8.4-apache");
        item.config.template_hash = digest(&older);
        item.config.image_tag = Some("7.2.0-php8.4-apache".into());
        let plan = candidate(&item, older.as_bytes(), &req)?;
        assert!(
            plan.reasons
                .iter()
                .any(|e| e.key == "server.recipe_update.catalog_tag_conflict")
        );
        assert_eq!(plan.report["template_images"]["enabled"], true);
        assert_eq!(
            plan.report["template_images"]["selected_tag"],
            "7.2.0-php8.4-apache"
        );
        assert_eq!(plan.cfg.image_tag, item.config.image_tag);
        req.revision.clone_from(&item.config.template_hash);
        req.image_tag = Some("7.2.1-php8.4-apache".into());
        let change = candidate(&item, older.as_bytes(), &req)?;
        assert!(change.reasons.is_empty());
        assert_eq!(
            change.after["services"]["app"]["image"],
            "wordpress:7.2.1-php8.4-apache"
        );
        assert_eq!(
            change.before["services"]["db"],
            change.after["services"]["db"]
        );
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
        let mut pin = Pin {
            service: "runner".into(),
            reference: "n8nio/runners:2.50.19".into(),
            manifest: format!("sha256:{}", digest("manifest")),
            config: format!("sha256:{}", digest("config")),
        };
        let labels = |v: &str| json!({"Config":{"Labels":{"org.opencontainers.image.version":v}}});
        for id in ["n8n", "immich"] {
            let (item, _, source) = example(id)?;
            let model: Value = serde_saphyr::from_slice(&source)?;
            for &service in crate::template_tags::group(id) {
                pin.service = service.into();
                pin.reference = field(&model["services"][service], "image").into();
                verify_version(&item.config, &pin, &labels(&item.config.version))?;
                for bad in [
                    labels("2.50.18"),
                    labels(""),
                    json!({}),
                    labels("vv2.50.19"),
                ] {
                    assert!(
                        verify_version(&item.config, &pin, &bad).is_err(),
                        "{id}/{service}"
                    );
                }
            }
        }
        let pg = json!({"Config":{"Env":["PG_VERSION=17.12","PG_MAJOR=17","PGDATA=/var/lib/postgresql/data"],
            "Volumes":{"/var/lib/postgresql/data":{}}}});
        let maria = json!({"Config":{"Env":["MARIADB_VERSION=1:11.8.10+maria~ubu2404"],"Volumes":{"/var/lib/mysql":{}}}});
        let redis = json!({"Config":{"Env":["REDIS_VERSION=8.8.6"]}});
        for (template, service, reference, image) in [
            ("postgres", "app", "postgres:17.12-alpine", &pg),
            ("n8n", "db", "docker.io/library/postgres:17.12-alpine", &pg),
            ("wordpress", "db", "index.docker.io/mariadb:11.8.10", &maria),
            ("mariadb", "app", "mariadb:11.8.10", &maria),
            ("redis", "app", "redis:8.8.6-alpine", &redis),
        ] {
            let (item, _, _) = example(template)?;
            pin.service = service.into();
            pin.reference = reference.into();
            verify_version(&item.config, &pin, image)?;
            let mut stray = image.clone();
            stray["Config"]["Volumes"]["/untracked"] = json!({});
            let mut mismatch = image.clone();
            mismatch["Config"]["Env"][0] = json!("PG_VERSION=18.0");
            for other in [mismatch, stray, json!({})] {
                assert!(
                    verify_version(&item.config, &pin, &other).is_err(),
                    "{reference}"
                );
            }
            if matches!(template, "postgres" | "n8n") {
                for (index, invalid) in [
                    (2, "PGDATA=/outside"),
                    (2, "PGDATA=/var/lib/postgresql/data/other"),
                    (1, "PG_MAJOR=18"),
                ] {
                    let mut moved = pg.clone();
                    moved["Config"]["Env"][index] = json!(invalid);
                    assert!(verify_version(&item.config, &pin, &moved).is_err());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn immich_postgres_requires_the_parent_mount_in_the_selected_recipe() -> Result<()> {
        let (mut item, _, source) = example("immich")?;
        let pin = Pin {
            service: "database".into(),
            reference: "ghcr.io/immich-app/postgres:19-vectorchord1.5.0".into(),
            manifest: format!("sha256:{}", digest("manifest")),
            config: format!("sha256:{}", digest("config")),
        };
        let image = json!({"Config":{"Env":["PG_VERSION=19.0-1.pgdg12+1","PG_MAJOR=19",
            "PGDATA=/var/lib/postgresql/19/docker"],"Volumes":{"/var/lib/postgresql":{}}}});
        verify_version(&item.config, &pin, &image)?;
        let mut unknown = image.clone();
        unknown["Config"]["Env"][2] = json!("PGDATA=/var/lib/postgresql/data");
        assert!(verify_version(&item.config, &pin, &unknown).is_err());
        let mut duplicate = image.clone();
        duplicate["Config"]["Env"]
            .as_array_mut()
            .unwrap()
            .push(json!("PGDATA=/outside"));
        assert!(verify_version(&item.config, &pin, &duplicate).is_err());
        let old = std::str::from_utf8(&source)?.replace(
            "database:/var/lib/postgresql]",
            "database:/var/lib/postgresql/data]",
        );
        item.config.template_hash = digest(&old);
        recipes::use_installed(&mut item.config, old.as_bytes())?;
        assert!(verify_version(&item.config, &pin, &image).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn legacy_immich_keeps_its_live_database_before_any_destructive_step() -> Result<()> {
        use crate::{deploy::Change, runtime::lifecycle_tests::SANDBOX};
        use std::fs;

        let (mut item, req, source) = example("immich")?;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = runtime::control_dir(root, &item);
        fs::create_dir_all(&dir)?;
        let write_model = |source: &[u8]| -> Result<()> {
            let model: Value = serde_saphyr::from_slice(source)?;
            fs::write(dir.join("template.yaml"), source)?;
            fs::write(dir.join("compose.json"), serde_json::to_vec(&model)?)?;
            Ok(())
        };
        write_model(&source)?;
        check_immich_storage(root, &item)?;
        let legacy = std::str::from_utf8(&source)?.replace(
            "database:/var/lib/postgresql]",
            "database:/var/lib/postgresql/data]",
        );
        item.config.template_hash = digest(&legacy);
        write_model(legacy.as_bytes())?;
        runtime::save(root, &item)?;
        let routes = json!({"info.example.org":{"host":"info.example.org","instance":req.id,
            "target":"172.18.0.2:2283","external":false,"enabled":true}})
        .to_string();
        fs::write(root.join("routes.json"), &routes)?;
        fs::write(root.join("docker.sh"), r#": >"$FIXTURE/calls"; exit 1"#)?;
        let before = runtime::active(root, &req.id)?.fingerprint()?;
        SANDBOX
            .scope(root.into(), async {
                for result in [
                    runtime::preview_on(root, &item.config, false).await,
                    runtime::lifecycle(root, &req.id, Change::Restart).await,
                    runtime::lifecycle(root, &req.id, Change::Stop).await,
                    runtime::remove_instance(root, &req.id, &before, false).await,
                ] {
                    assert_eq!(
                        result.unwrap_err().downcast::<Msg>()?.0,
                        "server.recipe_update.immich_storage"
                    );
                }
                assert_eq!(runtime::active(root, &req.id)?.fingerprint()?, before);
                assert_eq!(fs::read_to_string(root.join("routes.json"))?, routes);
                assert!(!root.join("calls").exists());
                assert!(!dir.parent().unwrap().join("removed").exists());
                Ok(())
            })
            .await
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
