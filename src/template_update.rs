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
    cfg.recipe = req.recipe.clone();
    let bytes = recipes::bytes(&cfg)?.into_owned();
    ensure!(
        req.revision == digest(&bytes),
        crate::language::Msg("server.apps.compare")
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
                if !keep_custom {
                    p.target = default.target;
                }
            }
        }
    }
    cfg.version.clone_from(&meta.version);
    cfg.template_hash.clone_from(&req.revision);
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
    let before_volumes = names(&before["volumes"]);
    let after_volumes = names(&after["volumes"]);
    if !before_volumes.is_subset(&after_volumes) {
        blockers.push(Msg("server.recipe_update.volume").into());
    }
    let report = json!({"id":old.id(),"template":old.template,"current":old.version,"next":meta.version,
        "installed":old.template_hash,"revision":req.revision,"legacy":legacy,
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
#[derive(Clone, Serialize)]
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
        if self.manifest.is_empty() {
            let image = versions::inspect("image", &self.config).await?;
            self.checked_id(&image)
        } else {
            let pinned = format!("{}@{}", repository(&self.reference), self.manifest);
            auth.pull(&pinned, 420).await.map_err(|error| {
                anyhow::anyhow!(
                    crate::language::Text{key:"server.detail.approved",args:serde_json::json!({"service": self.service.to_string(),"error": crate::problem::detail(&error)})}
                )
            })?;
            let got = versions::inspect("image", &pinned).await?;
            self.checked_id(&got)
        }
    }
}

fn db(image: &str) -> bool {
    matches!(
        repository(image),
        "postgres"
            | "mariadb"
            | "ghcr.io/immich-app/postgres"
            | "redis"
            | "valkey/valkey"
            | "mysql"
    )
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
    let mut any = changes.report["installed"] != changes.report["revision"]
        || changes.report["legacy"] == true;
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
        if branch && (db(prior) || db(image)) {
            changes.reasons.push(crate::language::Text {
                key: "server.recipe_update.migration",
                args: serde_json::json!({"name":name}),
            });
        }
        if !a.is_null() && a["volumes"] != b["volumes"] && !a["volumes"].is_null() {
            changes.reasons.push(crate::language::Text {
                key: "server.recipe_update.mounts",
                args: serde_json::json!({"name":name}),
            });
        }
        new_major |= branch;
        let old = current.get(name).map(String::as_str).unwrap_or_default();
        row["current_digest"] = json!(old);
        if !b.is_null() {
            let pin = if image == prior
                && versions::image_id(old)
                && (image.contains('@')
                    || changes.report["installed"] != changes.report["revision"])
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
    changes.report["services"] = json!(list);
    changes.report["changed"] = json!(any);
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
        item.fingerprint()?,
        &req.revision,
        &req.values,
        pins,
        backup,
        expires,
    ))?))
}
fn check(report: &Value, approval: &Approval, now: i64) -> Result<()> {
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
        report["legacy"] != true || approval.reviewed_legacy,
        crate::language::Msg("server.apps.verify_previous")
    );
    Ok(())
}

pub async fn execute(root: &Path, req: Request) -> Result<Value> {
    let _hold = runtime::lock(root)?;
    let item = runtime::active(root, &req.id)?;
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
    let current: BTreeMap<String, String> = serde_json::from_slice(&runtime::read_limited(
        &dir.join("compose-images.json"),
        64 * 1024,
    )?)?;
    ensure!(
        current.values().all(|id| versions::image_id(id)),
        crate::language::Msg("server.apps.compare_images")
    );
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
    if free < needed.max(100 * 1024 * 1024) {
        changes
            .reasons
            .push(Msg("server.recipe_update.space").into())
    }
    if !item.runtime.running {
        changes
            .reasons
            .push(Msg("server.recipe_update.start").into())
    }
    let backup =
        if changes.report["changed"] != true || names(&changes.before["volumes"]).is_empty() {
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
        .unwrap_or_else(|| crate::now() + 900);
    changes.report["plan"] = json!(stamp(&item, &req, &pins, &backup, expires)?);
    changes.report["basis"] = json!(stamp(&item, &req, &pins, &backup, 0)?);
    changes.report["care_basis"] = json!(crate::backups::care_update_basis(
        root,
        &item,
        ("template", &req.revision, &req.values, &pins),
    )?);
    changes.report["release"] = json!(item.runtime.release);
    changes.report["expires"] = json!(expires);
    let Some(approval) = req.approval else {
        return Ok(changes.report);
    };
    check(&changes.report, &approval, crate::now())?;
    let old = item.fingerprint()?;
    let mut images = BTreeMap::new();
    for pin in pins {
        let id = pin.fetch(&auth).await?;
        images.insert(pin.service, id);
    }
    ensure!(
        old == runtime::active(root, &req.id)?.fingerprint()?,
        crate::language::Msg("server.apps.instance_change")
    );
    let review = Reviewed {
        hash: req.revision,
        images,
    };
    let installed = runtime::apply_template(root, item, changes.cfg, &review).await?;
    Ok(json!(installed))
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
        assert!(db("postgres:17"));
        assert!(!db("company/app:1"));
    }
    #[test]
    fn confirmation_needs_the_current_review_backup_and_explicit_major() {
        let mut action = Approval {
            plan: "proof".into(),
            expires: 200,
            confirm: true,
            major: false,
            reviewed_legacy: false,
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
            runtime::apply_template(root.path(), item, next.cfg, &invalid)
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
