//! Compare the running image with its tag without pulling layers. The web
//! client receives only public identifiers, never Docker inspect documents.
use crate::connections::registry::Auth;
use crate::{
    broker::output,
    deploy::{Deployment, Method},
    language::Msg,
    runtime,
    util::digest,
};
use anyhow::{Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

pub async fn docker(args: &[&str], timeout: u64) -> Result<String> {
    let bytes = output(
        crate::containers::docker().args(args),
        timeout,
        4 * 1024 * 1024,
    )
    .await?;
    Ok(String::from_utf8(bytes)?.trim().to_owned())
}
pub async fn inspect(kind: &str, key: &str) -> Result<Value> {
    let raw = docker(&[kind, "inspect", "--", key], 12).await?;
    let mut rows: Vec<Value> = serde_json::from_str(&raw)?;
    ensure!(rows.len() == 1, crate::language::Msg("server.apps.object"));
    Ok(rows.pop().unwrap())
}
pub fn image_id(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

pub(crate) fn manifest<'a>(v: &'a Value, arch: &str) -> Option<(&'a str, &'a str)> {
    let rows = v
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(v));
    rows.iter().find_map(|r| {
        let desc = &r["Descriptor"];
        let platform = &desc["platform"];
        if !platform.is_null() && (platform["os"] != "linux" || platform["architecture"] != arch) {
            return None;
        }
        let sha = field(desc, "digest");
        let config = ["OCIManifest", "SchemaV2Manifest"]
            .into_iter()
            .map(|name| field(&r[name]["config"], "digest"))
            .find(|v| image_id(v))?;
        image_id(sha).then_some((sha, config))
    })
}

#[derive(Clone, Serialize)]
pub struct Image {
    pub name: String,
    pub image: String,
    pub current: String,
    pub latest: String,
    pub source: &'static str,
    pub available: bool,
    #[serde(skip)]
    config: String,
}
impl Image {
    pub async fn check(
        name: &str,
        image: &str,
        current: &str,
        platform_digest: &str,
        local_only: bool,
    ) -> Result<Self> {
        Self::with_access(
            name,
            image,
            current,
            platform_digest,
            local_only,
            false,
            &Auth::default(),
        )
        .await
    }

    async fn with_access(
        name: &str,
        image: &str,
        current: &str,
        platform_digest: &str,
        local_only: bool,
        from_registry: bool,
        auth: &Auth,
    ) -> Result<Self> {
        ensure!(
            crate::deploy::image(image) && image_id(current),
            crate::language::Msg("server.apps.reference")
        );
        let mut row = Self {
            name: name.into(),
            image: image.into(),
            current: current.into(),
            latest: current.into(),
            source: "fixed",
            available: false,
            config: String::new(),
        };
        if image.contains('@') || image_id(image) || current.strip_prefix("sha256:") == Some(image)
        {
            return Ok(row);
        }
        // A digest-only update deliberately does not move a tag shared with
        // other projects. Its older cached image is not an available update.
        let local = if from_registry {
            None
        } else {
            inspect("image", image).await.ok()
        };
        if let Some(tag) = &local {
            let id = field(tag, "Id");
            if image_id(id) && id != current {
                row.latest = id.into();
                row.source = "local";
                row.available = true;
                return Ok(row);
            }
        }
        // A rebuild can remove the old image record while its container
        // continues running. Compare the tag first using the container ID.
        let running = inspect("image", current).await.unwrap_or_default();
        let pulled = from_registry
            || running["RepoDigests"]
                .as_array()
                .is_some_and(|d| !d.is_empty());
        if local_only || !pulled || (!from_registry && image.ends_with(":local")) {
            row.source = if local.is_some() { "local" } else { "unknown" };
            return Ok(row);
        }
        row.source = "unknown";
        let Ok(raw) = auth
            .run(&["manifest", "inspect", "--verbose", "--", image], 25)
            .await
        else {
            if auth.enabled() {
                bail!(crate::language::Text {
                    key: "server.checks.image_check",
                    args: serde_json::json!({"image": image.to_string()})
                });
            }
            return Ok(row);
        };
        let response: Value = serde_json::from_str(&raw)?;
        let Some((latest, config)) = manifest(&response, field(&running, "Architecture")) else {
            return Ok(row);
        };
        row.source = "registry";
        row.config = config.into();
        row.available = latest != current
            && config != current
            && latest != platform_digest
            && !running["RepoDigests"].as_array().is_some_and(|ds| {
                ds.iter().any(|d| {
                    d.as_str()
                        .is_some_and(|v| v.ends_with(&format!("@{latest}")))
                })
            });
        if row.available {
            row.latest = latest.into();
        }
        Ok(row)
    }
    /// Fetch by the approved immutable digest. Refuse a moved local tag.
    pub async fn prepare(&self) -> Result<String> {
        self.prepare_with(&Auth::default()).await
    }
    async fn prepare_with(&self, auth: &Auth) -> Result<String> {
        ensure!(self.available, crate::language::Msg("server.apps.verified"));
        if self.source == "registry" {
            let repo = match self.image.rsplit_once(':') {
                Some((r, tail)) if !tail.contains('/') => r,
                _ => &self.image,
            };
            let pinned = format!("{repo}@{}", self.latest);
            auth.pull(&pinned, 300).await.map_err(|error| {
                anyhow::anyhow!(crate::language::Text {
                    key: "server.detail.verified",
                    args: serde_json::json!({"error": crate::problem::detail(&error)})
                })
            })?;
            let got = inspect("image", &pinned).await?;
            let id = field(&got, "Id");
            ensure!(
                id == self.latest || id == self.config,
                crate::language::Msg("server.apps.other_image")
            );
            docker(&["image", "tag", id, &self.image], 20).await?;
        }
        let got = inspect("image", &self.image).await?;
        let id = field(&got, "Id");
        ensure!(
            image_id(id) && (id == self.latest || id == self.config),
            crate::language::Msg("server.apps.tag_changed")
        );
        Ok(id.to_owned())
    }
}

pub fn summary(items: &[Image], scope: &str) -> Value {
    json!({"kind":"images","items":items,"available":items.iter().any(|r|r.available),
        "check":digest(json!([scope,items]).to_string())})
}
pub fn git_check(item: &Deployment, latest: &str) -> String {
    digest(
        json!([
            item.config.id(),
            item.runtime.release,
            item.runtime.revision,
            latest
        ])
        .to_string(),
    )
}

async fn project_images(root: &Path, item: &Deployment) -> Result<(Vec<Image>, String)> {
    let cfg = &item.config;
    let auth = Auth::from_config(root, cfg)?;
    let dir = runtime::control_dir(root, item);
    let mut items = Vec::new();
    let mut hash = String::new();
    match cfg.method {
        Method::Docker => {
            let current = std::fs::read_to_string(dir.join("image"))?;
            let manifest = item.runtime.registry_manifests.get(&cfg.instance);
            items.push(
                Image::with_access(
                    &cfg.instance,
                    &cfg.source,
                    current.trim(),
                    manifest.map_or("", String::as_str),
                    false,
                    manifest.is_some(),
                    &auth,
                )
                .await?,
            );
        }
        Method::Compose => {
            let bytes = runtime::compose_source(item)?;
            ensure!(
                runtime::frozen_compose(root, item)? == bytes,
                crate::language::Msg("server.apps.compose_compare")
            );
            hash = digest(&bytes);
            let plan = crate::compose::plan(&bytes, cfg, "preview")?;
            ensure!(
                plan.builds.is_empty(),
                crate::language::Msg("server.apps.local_update")
            );
            let saved: Value = serde_json::from_slice(&std::fs::read(dir.join("compose.json"))?)?;
            let services = plan.model["services"]
                .as_object()
                .ok_or(crate::language::Msg("server.ops.compose_services"))?;
            ensure!(
                saved["services"]
                    .as_object()
                    .is_some_and(|s| s.keys().eq(services.keys())),
                crate::language::Msg("server.apps.composition")
            );
            // A private release tag is also mutable. Match template-plan and
            // compare the registry with the immutable IDs of this deployment.
            let installed = if cfg.template.is_empty() {
                None
            } else {
                let ids = crate::template_update::saved_images(root, item)?;
                ensure!(
                    ids.keys().eq(services.keys()),
                    Msg("server.apps.compare_images")
                );
                if item.runtime.running && !item.runtime.publication_pending {
                    crate::containers::verify_template_images(item, &ids).await?;
                }
                Some(ids)
            };
            for (name, service) in services {
                let current = if let Some(ids) = &installed {
                    ids[name].clone()
                } else {
                    let pin = field(&saved["services"][name], "image");
                    field(&inspect("image", pin).await?, "Id").to_owned()
                };
                let local_only = matches!(plan.pull.get(name), Some(crate::compose::Pull::Never));
                let manifest = item
                    .runtime
                    .registry_manifests
                    .get(name)
                    .filter(|_| !local_only);
                if !cfg.template.is_empty() && !crate::template_tags::coupled(&cfg.template, name) {
                    items.push(Image {
                        name: name.clone(),
                        image: field(service, "image").into(),
                        current: current.clone(),
                        latest: current,
                        source: "fixed",
                        available: false,
                        config: String::new(),
                    });
                    continue;
                }
                items.push(
                    Image::with_access(
                        name,
                        field(service, "image"),
                        &current,
                        manifest.map_or("", String::as_str),
                        local_only,
                        manifest.is_some() || !cfg.template.is_empty() && !local_only,
                        &auth,
                    )
                    .await?,
                );
            }
        }
        Method::Systemd => {
            bail!(crate::language::Msg("server.apps.local_service"))
        }
    }
    Ok((items, hash))
}
pub async fn project(root: &Path, id: &str) -> Result<Value> {
    project_lookup(root, id, false).await
}

pub(crate) async fn project_lookup(
    root: &Path,
    id: &str,
    skip_template_tags: bool,
) -> Result<Value> {
    let item = runtime::active(root, id)?;
    let c = &item.config;
    if !c.repo.is_empty() {
        let latest = if c.template == "plainstats" {
            crate::templates::PLAINSTATS_COMMIT.to_owned()
        } else {
            let auth = crate::connections::git_for(root, &c.connections.git, &c.project, &c.repo)?;
            runtime::git_head(&c.repo, &c.branch, auth.as_ref()).await?
        };
        if latest != item.runtime.revision && c.method != Method::Systemd && c.template.is_empty() {
            let (checkout, revision) = runtime::review_checkout(root, c).await?;
            ensure!(
                revision == latest,
                crate::language::Msg("server.apps.branch_drift")
            );
            let base = runtime::inside(&checkout.path().join("repo"), &c.directory)?;
            let bytes = (c.method == Method::Compose)
                .then(|| runtime::read_limited(&runtime::inside(&base, &c.source)?, 256 * 1024))
                .transpose()?;
            if let Some(mut blocked) = runtime::deploy_review::changed_settings(
                root,
                &item,
                bytes.as_deref(),
                Some(&base),
            )? {
                blocked["latest"] = json!(latest);
                return Ok(blocked);
            }
        }
        return Ok(
            json!({"kind":"git","branch":c.branch,"current":item.runtime.revision,
            "latest":latest,"available":latest!=item.runtime.revision,"check":git_check(&item,&latest)}),
        );
    }
    if c.method == Method::Compose && c.template.is_empty() {
        let bytes = runtime::compose_source(&item)?;
        if let Some(blocked) =
            runtime::deploy_review::changed_settings(root, &item, Some(&bytes), None)?
        {
            return Ok(blocked);
        }
    }
    let (items, hash) = project_images(root, &item).await?;
    let mut result = summary(&items, &format!("{}:{hash}", item.runtime.release));
    if !c.template.is_empty() {
        let source = runtime::frozen_compose(root, &item)?;
        let mut metadata =
            crate::template_tags::metadata(&c.template, &source, c.image_tag.as_deref())?;
        if !skip_template_tags && metadata["enabled"] == true {
            let plan = crate::compose::plan(&source, c, "preview")?;
            result["tag_offers"] = crate::template_tags::discovery(root, c, &plan.model).await;
        }
        metadata["app_digest"] = json!(
            items
                .iter()
                .find(|row| row.name == "app")
                .map(|row| &row.current)
        );
        result["template_images"] = metadata;
    }
    Ok(result)
}
pub struct Reviewed {
    pub hash: String,
    pub images: std::collections::BTreeMap<String, String>,
}
// Parameter edits keep the release's immutable image IDs. A checked update
// may have downloaded B by digest while the mutable tag still points to A.
pub(crate) fn preserve_images(
    root: &Path,
    old: &Deployment,
    cfg: &crate::deploy::Config,
) -> Result<Option<Reviewed>> {
    if cfg.method != Method::Docker
        || old.config.method != cfg.method
        || !cfg.repo.is_empty()
        || !old.config.repo.is_empty()
        || cfg.source != old.config.source
        || cfg.id() != old.config.id()
    {
        return Ok(None);
    }
    let file = runtime::control_dir(root, old).join("image");
    let id = String::from_utf8(runtime::read_limited(&file, 128)?)?;
    ensure!(
        image_id(id.trim()),
        crate::language::Msg("server.apps.version_image")
    );
    Ok(Some(Reviewed {
        hash: String::new(),
        images: std::collections::BTreeMap::from([(cfg.instance.clone(), id.trim().into())]),
    }))
}

/// The checked-out commit identifies build inputs. For registry services
/// the reviewed image selector and pull policy are the source of truth:
/// a README-only push cannot silently replace a pinned digest by a local tag.
pub(crate) fn retained_compose(
    root: &Path,
    old: &Deployment,
    next: &Deployment,
    source: &[u8],
    plan: &crate::compose::Plan,
) -> Result<std::collections::BTreeMap<String, String>> {
    matching_pins(root, old, next, source, plan, None)
}

pub(crate) fn matching_pins(
    root: &Path,
    old: &Deployment,
    next: &Deployment,
    source: &[u8],
    plan: &crate::compose::Plan,
    reviewed: Option<&Reviewed>,
) -> Result<std::collections::BTreeMap<String, String>> {
    use crate::compose::Pull;
    let cfg = &next.config;
    let prior = &old.config;
    // A new automatic sibling has no receipt of its own. Its validated
    // baseline supplies only unchanged registry image ids, never variables.
    let sibling = cfg.automatic && cfg.project == prior.project && !cfg.repo.is_empty();
    if cfg.method != Method::Compose
        || prior.method != Method::Compose
        || (cfg.id() != prior.id() && !sibling)
        || cfg.source != prior.source
        || cfg.template != prior.template
        || cfg.repo != prior.repo
        || cfg.directory != prior.directory
        || cfg.compose_yaml != prior.compose_yaml
        || (reviewed.is_some() && old.runtime.registry_manifests.is_empty())
    {
        return Ok(Default::default());
    }
    let dir = runtime::control_dir(root, old);
    let path = dir.join("compose-images.json");
    if old.runtime.registry_manifests.is_empty() && !path.try_exists()? {
        return Ok(Default::default());
    }
    let previous = runtime::frozen_compose(root, old)?;
    if cfg.repo.is_empty() && previous != source {
        return Ok(Default::default());
    }
    let before = crate::compose::plan(&previous, prior, "review")?;
    let services = before.model["services"]
        .as_object()
        .ok_or(crate::language::Msg("server.ops.compose_services"))?;
    let mut pins: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&runtime::read_limited(&path, 16 * 1024)?)?;
    ensure!(
        pins.keys().eq(services.keys()) && pins.values().all(|id| image_id(id)),
        crate::language::Msg("server.apps.saved_compose")
    );
    // Never defeat an explicit pull_policy: always. A changed image selector
    // invalidates only its own pin; unrelated services keep their versions.
    pins.retain(|name, pin| {
        let current = &plan.model["services"][name]["image"];
        let policy = plan.pull.get(name).copied().unwrap_or_default();
        // For a checked deployment the resolver already selected every
        // immutable ID. A changed pin invalidates only its own manifest.
        reviewed.map_or(policy != Pull::Always, |r| r.images.get(name) == Some(pin))
            && before.pull.get(name).copied().unwrap_or_default() == policy
            && before.model["services"][name]["image"] == *current
            && !before.builds.iter().any(|(image, _, _)| current == image)
            && !plan.builds.iter().any(|(image, _, _)| current == image)
    });
    Ok(pins)
}

pub async fn prepare_project(root: &Path, item: &Deployment, check: &str) -> Result<Reviewed> {
    let (items, hash) = project_images(root, item).await?;
    let review = summary(&items, &format!("{}:{hash}", item.runtime.release));
    ensure!(
        review["check"] == check && review["available"] == true,
        crate::language::Msg("server.apps.version_changed")
    );
    let mut images = std::collections::BTreeMap::new();
    let auth = Auth::from_config(root, &item.config)?;
    for image in items {
        let id = if image.available {
            image.prepare_with(&auth).await?
        } else {
            image.current
        };
        images.insert(image.name, id);
    }
    Ok(Reviewed { hash, images })
}

// These two warning strings are included in existing group review IDs.
// Accept a display key from a peer only for the matching complete v1 value.
const COMMIT_WARNING: (&str, Msg) = (
    "Проверьте изменения коммита и отсутствие миграций данных.",
    Msg("server.wave.commit"),
);
const IMAGE_WARNING: (&str, Msg) = (
    "Сверьте совместимость образов и отсутствие миграций данных.",
    Msg("server.wave.images"),
);

pub(crate) fn batch_warning(source_value: &str, key: &str) -> Option<Msg> {
    [COMMIT_WARNING, IMAGE_WARNING]
        .into_iter()
        .find_map(|(source, label)| (key == label.0 && source_value == source).then_some(label))
}

/// Group deployments only use a normal single-instance version check. They
/// cannot supply new Compose, Docker arguments, credentials, or port mappings.
pub(crate) async fn batch(
    root: &Path,
    id: &str,
    refresh: bool,
    planned_copy: bool,
) -> Result<Value> {
    let item = runtime::active(root, id)?;
    let c = &item.config;
    ensure!(
        item.runtime.running && c.template.is_empty(),
        crate::language::Msg("server.apps.type_state")
    );
    let status = project(root, id).await?;
    ensure!(
        status["kind"] != "settings",
        crate::language::Msg("server.apps.launch_changed")
    );
    let changed = status["available"] == true;
    let mut backup = String::new();
    if c.method == Method::Compose {
        let dir = runtime::control_dir(root, &item);
        let installed: Value = serde_json::from_slice(&runtime::read_limited(
            &dir.join("compose.json"),
            1024 * 1024,
        )?)?;
        let previous = runtime::frozen_compose(root, &item)?;
        ensure!(
            digest(&previous) == digest(runtime::compose_source(&item)?),
            crate::language::Msg("server.apps.compose_separate")
        );
        if changed && !c.repo.is_empty() {
            let preview = runtime::preview_on(root, c, true).await?;
            ensure!(
                preview["revision"] == status["latest"] && preview["hash"] == digest(&previous),
                crate::language::Msg("server.apps.update_separately")
            );
        }
        if changed
            && installed["volumes"]
                .as_object()
                .is_some_and(|v| !v.is_empty())
        {
            // A maintenance draft may place verification in an earlier step.
            // Every real update must re-check the verified snapshot at dispatch.
            if refresh || !planned_copy {
                backup = crate::backups::require_verified(root, &item, refresh).await?;
            }
        }
    }
    let warning = changed.then_some(if c.repo.is_empty() {
        IMAGE_WARNING
    } else {
        COMMIT_WARNING
    });
    let label = if status["kind"] == "git" {
        field(&status, "latest")
            .chars()
            .take(12)
            .collect::<String>()
    } else {
        let mut list = Vec::new();
        for row in status["items"]
            .as_array()
            .ok_or(crate::language::Msg("server.apps.image_info"))?
        {
            ensure!(
                row["source"] != "unknown",
                crate::language::Msg("server.apps.verification")
            );
            if row["available"] == true {
                list.push(format!(
                    "{} · {}",
                    field(row, "name"),
                    field(row, "latest")
                        .trim_start_matches("sha256:")
                        .chars()
                        .take(12)
                        .collect::<String>()
                ));
            }
        }
        list.join(", ")
    };
    let (basis, care_basis) = batch_proofs(root, &item, &status["check"], &backup)?;
    let mut report = json!({"release":item.runtime.release,"check":status["check"],"basis":basis,"care_basis":care_basis,"current":c.version,"next":label,"changed":changed,"backup":backup,"warning":""});
    if let Some((source, message)) = warning {
        report["warning"] = json!(source);
        report["warning_key"] = json!(message.0);
    }
    Ok(report)
}

fn batch_proofs(
    root: &Path,
    item: &Deployment,
    check: &Value,
    backup: &str,
) -> Result<(String, Option<String>)> {
    let basis = digest(serde_json::to_vec(&(item.fingerprint()?, check, backup))?);
    let care_basis = crate::backups::care_update_basis(root, item, ("project", check))?;
    Ok((basis, care_basis))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_complete_warning_can_have_a_caption() {
        for (warning, key) in [COMMIT_WARNING, IMAGE_WARNING] {
            assert!(batch_warning(warning, "").is_none());
            assert!(batch_warning(warning, "server.services.start").is_none());
            assert_eq!(batch_warning(warning, key.0).unwrap().0, key.0);
            assert!(batch_warning(&format!("{warning} Extra notice"), key.0).is_none());
        }
    }

    #[test]
    fn care_accepts_renewed_compose_leases_but_rejects_changed_ports_images_and_settings()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let source = b"services: {web: {image: web:local, volumes: [data:/data]}, api: {image: api:local}}\nvolumes: {data: {}}";
        let mut item: Deployment = serde_json::from_value(json!({
            "config":{"project":"shop","instance":"prod","service":"web","method":"compose",
                "source":"compose.yaml","port":8900,"paths":[{"prefix":"/api","service":"api","port":8989}]},
            "runtime":{"release":"a".repeat(32),"lineage":"b".repeat(32),"running":true,"targets":["docker:web","docker:api"],
                "changed":42,"revision":"","endpoint":"172.18.0.2:8900",
                "path_targets":{"/api":"172.18.0.3:8989"},"tcp_targets":{"8443":"172.18.0.2:8443"}}
        }))?;
        let check = json!(digest("candidate"));
        let proof = |current: &Deployment| batch_proofs(root, current, &check, "");
        let (ordinary, missing) = proof(&item)?;
        assert!(missing.is_none());
        assert_eq!(
            ordinary,
            digest(serde_json::to_vec(&(item.fingerprint()?, &check, ""))?)
        );
        let control = runtime::control_dir(root, &item);
        std::fs::create_dir_all(&control)?;
        let model = crate::compose::plan(source, &item.config, &item.runtime.release[..12])?.model;
        std::fs::write(control.join("compose-source.yaml"), source)?;
        std::fs::write(control.join("compose.json"), serde_json::to_vec(&model)?)?;
        let images = control.join("compose-images.json");
        let mut installed = json!({"web":format!("sha256:{}","1".repeat(64)),"api":format!("sha256:{}","2".repeat(64))});
        std::fs::write(&images, serde_json::to_vec(&installed)?)?;
        let (strict, initial) = proof(&item)?;
        assert!(initial.is_some() && strict == ordinary);
        item.runtime.changed += 1;
        item.runtime.endpoint = Some("172.18.0.3:8900".into());
        item.runtime
            .path_targets
            .insert("/api".into(), "172.18.0.2:8989".into());
        item.runtime
            .tcp_targets
            .insert(8443, "172.18.0.3:8443".into());
        let (renewed, after) = proof(&item)?;
        assert_ne!(ordinary, renewed);
        assert_eq!(after, initial);
        let (verified, linked) = batch_proofs(root, &item, &check, &"c".repeat(64))?;
        assert_ne!(renewed, verified);
        assert_eq!(linked, initial);
        assert_ne!(
            batch_proofs(root, &item, &json!("different-source"), "")?.1,
            initial
        );
        let mut altered = item.clone();
        altered.runtime.endpoint = Some("172.18.0.3:8901".into());
        assert_ne!(proof(&altered)?.1, initial);
        altered = item.clone();
        altered
            .runtime
            .path_targets
            .insert("/api".into(), "172.18.0.2:8990".into());
        assert_ne!(proof(&altered)?.1, initial);
        altered = item.clone();
        altered
            .runtime
            .tcp_targets
            .insert(8443, "172.18.0.3:8444".into());
        assert_ne!(proof(&altered)?.1, initial);
        altered = item.clone();
        altered.runtime.endpoint = Some("127.0.0.1:8900".into());
        assert_ne!(proof(&altered)?.1, initial);
        altered = item.clone();
        altered
            .config
            .env
            .insert("APP_KEY".into(), "updated".into());
        assert_ne!(proof(&altered)?.1, initial);
        altered = item.clone();
        altered.runtime.publication_pending = true;
        assert!(proof(&altered)?.1.is_none());
        installed["api"] = json!(format!("sha256:{}", "3".repeat(64)));
        std::fs::write(&images, serde_json::to_vec(&installed)?)?;
        assert_ne!(proof(&item)?.1, initial);
        assert!(!root.join("recovery").exists());
        Ok(())
    }

    #[test]
    fn registry_manifest_selects_linux_architecture_and_skips_attestations() {
        let digest = format!("sha256:{}", "e".repeat(64));
        let id = format!("sha256:{}", "b".repeat(64));
        let sample = json!([
            {"Descriptor":{"digest":digest,"platform":{"architecture":"unknown","os":"unknown"}}},
            {"Descriptor":{"digest":digest,"platform":{"architecture":"arm64","os":"linux"}},"OCIManifest":{"config":{"digest":id}}},
            {"Descriptor":{"digest":digest,"platform":{"architecture":"amd64","os":"linux"}},"SchemaV2Manifest":{"config":{"digest":id}}}
        ]);
        assert_eq!(
            manifest(&sample, "arm64"),
            Some((digest.as_str(), id.as_str()))
        );
        assert_eq!(
            manifest(&sample, "amd64"),
            Some((digest.as_str(), id.as_str()))
        );
        assert_eq!(manifest(&sample, "ppc64le"), None);
        assert!(!image_id("sha256:truncated"));
        assert_eq!(
            manifest(&json!({"Descriptor":{"digest":"bad"}}), "amd64"),
            None
        );
    }
}
