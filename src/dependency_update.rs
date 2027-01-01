//! Redeploy an existing app from a reviewed Git revision or immutable images.
//! The client can select a ref, but cannot supply a repository, configuration,
//! credential, command, Compose document or a replacement set of image IDs.
use crate::{
    broker::Task,
    compose::{self, Pull},
    connections::registry::Auth,
    dependencies::{self, Report},
    deploy::{self, Config, Deployment, Method},
    language::{Msg, Text},
    node::Node,
    runtime,
    template_update::{Pin, repository},
    util::{digest, field},
    versions::{self, Reviewed},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::Ordering,
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    id: String,
    release: String,
    #[serde(default)]
    reference: String,
    #[serde(default)]
    expires: i64,
    #[serde(default)]
    plan: String,
    #[serde(default)]
    pub(crate) confirm: bool,
}

impl Request {
    fn validate(&self, apply: bool, now: i64) -> Result<()> {
        ensure!(
            !self.release.is_empty() && self.release.len() <= 64 && self.reference.len() <= 240,
            crate::language::Msg("server.apps.version_length")
        );
        ensure!(
            self.confirm == apply
                && if apply {
                    !self.plan.is_empty()
                } else {
                    self.plan.is_empty()
                },
            crate::language::Msg("server.apps.plan")
        );
        ensure!(
            (!apply && self.expires == 0) || (self.expires > now && self.expires <= now + 900),
            crate::language::Msg("server.apps.plan_expired")
        );
        Ok(())
    }
}

pub(crate) async fn call(node: &Node, op: &str, mut data: Value) -> Result<Value> {
    // project_call owns the read or write slot and synchronized the deployment
    // index before admitting the write. Also exclude concurrent project checks.
    let apply = op == "dependency-apply";
    let _guard = if apply {
        Some(
            node.checks
                .try_acquire()
                .map_err(|error| crate::language::Msg("server.deploy.checking").because(error))?,
        )
    } else {
        None
    };
    let request_id = data
        .as_object_mut()
        .ok_or(crate::language::Msg("server.grant.json"))?
        .remove("request_id");
    let request: Request = serde_json::from_value(data)
        .map_err(|e| crate::language::Msg("server.apps.input").because(e))?;
    request.validate(apply, crate::now())?;
    let item = node.deployment(&request.id).await?;
    ensure!(
        item.runtime.release == request.release,
        crate::language::Msg("server.apps.current_changed")
    );
    let id = item.config.id();
    let action = Task::DependencyUpdate {
        request: Box::new(request),
    };
    if !apply {
        return node.broker.run(action).await;
    }
    let task = node.tasks.start(
        &id,
        item.config.method,
        "owner",
        "dependency-apply",
        request_id.as_ref().and_then(Value::as_str),
    );
    node.sync_instances.store(true, Ordering::Release);
    let result: Result<Value> = async {
        let installed: Deployment = serde_json::from_value(node.broker.run(action).await?)?;
        node.persist_deploy(&installed).await?;
        let message = Text {
            key: "server.dep_update.deployed",
            args: json!({"id":id,"version":installed.config.version}),
        };
        node.db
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
            json!({"id":id,"version":installed.config.version,"release":installed.runtime.release,
            "previous":item.runtime.release,"revision":installed.runtime.revision,
            "healthy":installed.runtime.running,"http":!installed.config.health.is_empty()}),
        )
    }
    .await;
    if let Err(e) = &result {
        task.failed(e);
    }
    result
}

fn valid_image(old: &str, next: &str) -> bool {
    deploy::image(next)
        && !versions::image_id(next)
        && next
            .split_once('@')
            .is_none_or(|(_, hash)| versions::image_id(hash))
        && repository(next) == repository(old)
}

fn candidate(item: &Deployment, reference: &str) -> Result<Config> {
    let mut cfg = item.config.clone();
    ensure!(
        cfg.template.is_empty(),
        crate::language::Msg("server.apps.template")
    );
    ensure!(
        item.runtime.running,
        crate::language::Msg("server.apps.start")
    );
    if !cfg.repo.is_empty() {
        if !reference.is_empty() {
            cfg.branch = reference.into();
        }
        ensure!(
            deploy::branch(&cfg.branch),
            crate::language::Msg("server.apps.git_ref")
        );
    } else {
        match cfg.method {
            Method::Docker => {
                if !reference.is_empty() {
                    ensure!(
                        valid_image(&cfg.source, reference),
                        crate::language::Msg("server.apps.same_image")
                    );
                    cfg.source = reference.into();
                }
            }
            Method::Compose => ensure!(
                reference.is_empty(),
                crate::language::Msg("server.apps.saved_images")
            ),
            Method::Systemd => bail!(crate::language::Msg("server.apps.no_git")),
        }
    }
    if [
        item.runtime.release.get(..12),
        item.runtime.revision.get(..12),
    ]
    .contains(&Some(cfg.version.as_str()))
    {
        cfg.version.clear();
    }
    cfg.validate()?;
    Ok(cfg)
}

type LibraryVersions<'a> = BTreeMap<(&'a str, &'a str), BTreeSet<&'a str>>;
fn libraries(info: &Report) -> LibraryVersions<'_> {
    let mut result = LibraryVersions::new();
    for component in &info.components {
        result
            .entry((&component.ecosystem, &component.name))
            .or_default()
            .insert(&component.version);
    }
    result
}

// Keep the full v1 projection byte-for-byte, including its legacy reason.
// The approval token never covers a translated string or label metadata.
struct Difference {
    proof: Value,
    reason: Option<Msg>,
}
impl Difference {
    fn new(mut proof: Value, reason: Option<(&'static str, Msg)>) -> Self {
        proof["reason"] = json!(reason.map_or("", |(wire, _)| wire));
        Self {
            proof,
            reason: reason.map(|(_, message)| message),
        }
    }
    fn display(self) -> Value {
        let mut row = self.proof;
        if let Some(reason) = self.reason {
            row["reason"] = json!(reason);
            row["labels"] = json!({"reason":reason.presentation()});
        }
        row
    }
}

fn compare(current: &Report, target: &Report) -> Difference {
    let available = !current.files.is_empty()
        && !target.files.is_empty()
        && current.warnings.is_empty()
        && target.warnings.is_empty();
    let mut rows = Vec::new();
    let mut count = 0;
    if available {
        let old = libraries(current);
        let new = libraries(target);
        let keys = old.keys().chain(new.keys()).collect::<BTreeSet<_>>();
        let empty = BTreeSet::new();
        for key in keys {
            let before = old.get(key).unwrap_or(&empty);
            let after = new.get(key).unwrap_or(&empty);
            if before == after {
                continue;
            }
            count += 1;
            if rows.len() < 48 {
                let versions = |set: &BTreeSet<&str>| {
                    let mut list = set.iter().copied().take(6).collect::<Vec<_>>().join(", ");
                    if set.len() > 6 {
                        list.push_str(", …");
                    }
                    list
                };
                rows.push(json!({"ecosystem":key.0,"name":key.1,"before":versions(before),"after":versions(after)}));
            }
        }
    }
    let reason = if target.files.is_empty() {
        Some((
            "В целевом коммите нет читаемого lock-файла или SBOM.",
            Msg("server.dep_update.missing"),
        ))
    } else if current.files.is_empty() {
        Some((
            "Для установленного коммита нет снимка зависимостей.",
            Msg("server.dep_update.absent"),
        ))
    } else if !available {
        Some((
            "Не все файлы удалось прочитать полностью.",
            Msg("server.dep_update.partial"),
        ))
    } else {
        None
    };
    Difference::new(
        json!({"available":available,"count":count,"rows":rows,"files":target.files,
           "before":current.components.len(),"after":target.components.len()}),
        reason,
    )
}

struct Source {
    revision: Option<String>,
    compose: Vec<u8>,
    diff: Difference,
}

async fn inspect(root: &Path, old: &Deployment, cfg: &Config) -> Result<Source> {
    let mut source = Source {
        revision: None,
        compose: vec![],
        diff: Difference::new(
            json!({"available":false}),
            Some((
                "В манифесте образа нет списка библиотек. Для новой сборки загрузите SBOM из CI.",
                Msg("server.dep_update.image"),
            )),
        ),
    };
    if cfg.repo.is_empty() {
        if cfg.method == Method::Compose {
            source.compose = runtime::compose_source(old)?;
        }
        return Ok(source);
    }
    let (dir, revision) = runtime::review_checkout(root, cfg).await?;
    let base = runtime::inside(&dir.path().join("repo"), &cfg.directory)?;
    ensure!(
        base.is_dir(),
        crate::language::Msg("server.apps.app_missing")
    );
    match cfg.method {
        Method::Compose => {
            let file = runtime::inside(&base, &cfg.source)
                .map_err(|e| crate::language::Msg("server.apps.compose_missing").because(e))?;
            source.compose = runtime::read_limited(&file, 256 * 1024)?;
            let plan = compose::plan(&source.compose, cfg, "preview")
                .map_err(|e| crate::language::Msg("server.apps.launch_settings").because(e))?;
            crate::sources::check_builds(
                file.parent()
                    .ok_or(crate::language::Msg("server.apps.compose_folder"))?,
                &plan,
            )?;
        }
        Method::Docker => {
            let file = if cfg.source.is_empty() {
                "Dockerfile"
            } else {
                &cfg.source
            };
            ensure!(
                runtime::inside(&base, file).is_ok_and(|p| p.is_file()),
                crate::language::Msg("server.apps.dockerfile")
            );
        }
        Method::Systemd if cfg.start.trim().is_empty() && cfg.build.trim().is_empty() => {
            ensure!(
                runtime::inside(&base, &cfg.source).is_ok_and(|p| p.is_file()),
                crate::language::Msg("server.apps.binary")
            );
        }
        _ => {}
    }
    let stored = runtime::control_dir(root, old).join("components.json");
    let mut current = Report::default();
    if stored.try_exists()? {
        let mut data: Value = serde_json::from_slice(&runtime::read_limited(&stored, 540 * 1024)?)?;
        if data["revision"] == old.runtime.revision {
            current = serde_json::from_value(data["report"].take())?;
        }
    }
    source.diff = compare(
        &current,
        &dependencies::inspect_locks(dir.path(), &cfg.directory)?,
    );
    source.revision = Some(revision);
    Ok(source)
}

fn compatible(before: &[u8], after: &[u8], cfg: &Config) -> Result<compose::Plan> {
    ensure!(
        !cfg.repo.is_empty() || before == after,
        crate::language::Msg("server.apps.compose_changed")
    );
    let mut previous = compose::plan(before, cfg, "preview")
        .map_err(|e| crate::language::Msg("server.apps.old_compose").because(e))?;
    let new = compose::plan(after, cfg, "preview")
        .map_err(|e| crate::language::Msg("server.apps.new_compose").because(e))?;
    ensure!(
        !cfg.repo.is_empty() || new.builds.is_empty(),
        crate::language::Msg("server.apps.local_build")
    );
    ensure!(
        new.missing.is_empty(),
        crate::language::Msg("server.apps.variables")
    );
    for (name, row) in previous.model["services"]
        .as_object_mut()
        .ok_or(crate::language::Msg("server.ops.compose_services"))?
    {
        let reference = field(&new.model["services"][name], "image");
        ensure!(
            valid_image(field(row, "image"), reference),
            crate::language::Msg("server.apps.compose_source")
        );
        row["image"] = json!(reference);
    }
    ensure!(
        previous.model == new.model
            && previous.selected == new.selected
            && previous.pull == new.pull
            && previous.changes == new.changes
            && previous.builds == new.builds,
        crate::language::Msg("server.apps.compose_settings")
    );
    Ok(new)
}

async fn resolve(
    auth: &Auth,
    service: &str,
    reference: &str,
    current: &str,
    pull: Pull,
) -> Result<Pin> {
    ensure!(
        versions::image_id(current) && valid_image(reference, reference),
        crate::language::Msg("server.apps.image_ids")
    );
    let local = pull == Pull::Never
        || reference.ends_with(":local")
        || (pull != Pull::Always
            && !reference.contains('@')
            && versions::inspect("image", current)
                .await
                .map_err(|e| crate::language::Msg("server.apps.image_source").because(e))?["RepoDigests"]
                .as_array()
                .is_none_or(|rows| rows.is_empty()));
    if !local {
        return Pin::resolve(auth, service, reference).await;
    }
    let image = versions::inspect("image", reference)
        .await
        .map_err(|error| {
            Text {
                key: "server.dep_update.local",
                args: json!({"service":service}),
            }
            .because(error)
        })?;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let id = field(&image, "Id");
    ensure!(
        versions::image_id(id) && image["Os"] == "linux" && image["Architecture"] == arch,
        crate::language::Text {
            key: "server.checks.platform",
            args: serde_json::json!({"arch": arch.to_string()})
        }
    );
    Ok(Pin {
        service: service.into(),
        reference: reference.into(),
        config: id.into(),
        manifest: String::new(),
    })
}

struct Review {
    pins: Vec<Pin>,
    artifacts: Vec<Value>,
    changed: bool,
    volumes: usize,
}
impl Review {
    fn record(&mut self, label: &str, current: &str, target: &str, manifest: &str) {
        self.changed |= !target.is_empty() && target != current;
        self.artifacts
            .push(json!({"label":label,"current":current,"target":target,"manifest":manifest}));
    }
    async fn image(
        &mut self,
        auth: &Auth,
        name: &str,
        reference: &str,
        current: &str,
        pull: Pull,
    ) -> Result<()> {
        let pin = resolve(auth, name, reference, current, pull).await?;
        self.record(name, current, pin.target(current), &pin.manifest);
        self.pins.push(pin);
        Ok(())
    }
}

async fn review_images(
    dir: &Path,
    old: &Deployment,
    cfg: &Config,
    source: &Source,
    auth: &Auth,
) -> Result<Review> {
    let mut review = Review {
        pins: vec![],
        artifacts: vec![],
        changed: false,
        volumes: 0,
    };
    if let Some(revision) = &source.revision {
        review.record("Git", &old.runtime.revision, revision, "");
    }
    if cfg.method == Method::Docker {
        let current = String::from_utf8(runtime::read_limited(&dir.join("image"), 128)?)?;
        ensure!(
            versions::image_id(current.trim()),
            crate::language::Msg("server.apps.current")
        );
        if source.revision.is_none() {
            review
                .image(
                    auth,
                    &cfg.instance,
                    &cfg.source,
                    current.trim(),
                    Pull::Missing,
                )
                .await?;
        } else {
            review.record("Docker", current.trim(), "", "");
        }
    } else if cfg.method == Method::Compose {
        let frozen = runtime::read_limited(&dir.join("compose-source.yaml"), 256 * 1024)
            .map_err(|error| crate::language::Msg("server.apps.previous").because(error))?;
        let plan = compatible(&frozen, &source.compose, cfg)?;
        let hashes: BTreeMap<String, String> = serde_json::from_slice(&runtime::read_limited(
            &dir.join("compose-images.json"),
            64 * 1024,
        )?)?;
        let services = plan.model["services"]
            .as_object()
            .ok_or(crate::language::Msg("server.ops.compose_services"))?;
        ensure!(
            hashes.keys().eq(services.keys()) && hashes.values().all(|id| versions::image_id(id)),
            crate::language::Msg("server.apps.project_changed")
        );
        review.volumes = plan.model["volumes"].as_object().map_or(0, |o| o.len());
        for (name, row) in services {
            let reference = field(row, "image");
            let current = &hashes[name];
            if plan.builds.iter().any(|(image, _, _)| image == reference) {
                ensure!(
                    reference == format!("{}-{}:preview", cfg.runtime(), name.to_lowercase()),
                    crate::language::Msg("server.apps.compose_image")
                );
                review.record(name, current, "", "");
            } else {
                review
                    .image(
                        auth,
                        name,
                        reference,
                        current,
                        plan.pull.get(name).copied().unwrap_or_default(),
                    )
                    .await?;
            }
        }
    }
    Ok(review)
}

pub(crate) async fn execute(root: &Path, mut req: Request) -> Result<Value> {
    let apply = req.confirm;
    req.validate(apply, crate::now())?;
    // Only the executor's active deployment and its credentials are authoritative.
    let _hold = runtime::lock(root)?;
    let old = runtime::active(root, &req.id)?;
    ensure!(
        old.runtime.release == req.release,
        crate::language::Msg("server.apps.changed")
    );
    let mut cfg = candidate(&old, &req.reference)?;
    runtime::configure_access(root, &mut cfg)?;
    ensure!(
        old.config.direct == cfg.direct,
        crate::language::Msg("server.deploy.proxy_review")
    );
    let reference = if !cfg.repo.is_empty() {
        &cfg.branch
    } else if cfg.method == Method::Docker {
        &cfg.source
    } else {
        ""
    };
    ensure!(
        !apply || reference == req.reference,
        crate::language::Msg("server.apps.confirm_version")
    );
    let auth = Auth::from_config(root, &cfg)?;
    let source = inspect(root, &old, &cfg).await?;
    let dir = runtime::control_dir(root, &old);
    let review = review_images(&dir, &old, &cfg, &source, &auth).await?;
    let (_, _, free, _) = crate::metrics::space(root)?;
    ensure!(
        free > 100 * 1024 * 1024,
        crate::language::Msg("server.apps.space")
    );
    if req.expires == 0 {
        req.expires = crate::now() + 900
    }
    req.validate(apply, crate::now())?;
    let old_stamp = old.fingerprint()?;
    let hash = digest(&source.compose);
    let token = digest(serde_json::to_vec(&(
        env!("CARGO_PKG_VERSION"),
        &old_stamp,
        reference,
        &hash,
        &review.artifacts,
        &review.pins,
        &source.diff.proof,
        req.expires,
    ))?);
    if !apply {
        return Ok(
            json!({"id":req.id,"release":req.release,"reference":reference,
            "changed":review.changed,"artifacts":review.artifacts,"volumes":review.volumes,
            "build":source.revision.is_some(),"http":!cfg.health.is_empty(),
            "diff":source.diff.display(),"expires":req.expires,"plan":token}),
        );
    }
    ensure!(
        token == req.plan,
        crate::language::Msg("server.apps.outdated")
    );
    ensure!(review.changed, crate::language::Msg("server.apps.already"));
    let mut images = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    for pin in review.pins {
        let id = pin.fetch(&auth).await?;
        if !pin.manifest.is_empty() {
            manifests.insert(pin.service.clone(), pin.manifest);
        }
        images.insert(pin.service, id);
    }
    ensure!(
        runtime::active(root, &req.id)?.fingerprint()? == old_stamp,
        crate::language::Msg("server.apps.instance_change")
    );
    let images =
        (cfg.method == Method::Compose || !images.is_empty()).then_some(Reviewed { hash, images });
    let next = runtime::apply_dependency_update(
        root,
        old,
        cfg,
        images.as_ref(),
        source.revision.as_deref(),
        manifests,
    )
    .await?;
    Ok(json!(next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::Runtime;
    use std::fs;

    fn item(method: Method) -> Result<Deployment> {
        let config = serde_json::from_value(
            json!({"project":"shop","instance":"prod","method":method,
            "source":if method==Method::Compose{"compose.yaml"}else{"registry.example:5000/team/app:1"},
            "service":"web","port":8080,"publish":10080,"health":"/ready","memory":512,
            "env":{"PRIVATE":"must-stay"},"domains":["shop.example.test"]}),
        )?;
        Ok(Deployment {
            config,
            runtime: Runtime {
                running: true,
                release: "a".repeat(32),
                ..Runtime::default()
            },
        })
    }

    #[test]
    fn only_a_ref_can_change_and_template_and_local_binary_are_protected() -> Result<()> {
        let mut old = item(Method::Docker)?;
        let target = format!("registry.example:5000/team/app@sha256:{}", "e".repeat(64));
        let next = candidate(&old, &target)?;
        let mut expected = old.config.clone();
        expected.source = target;
        assert_eq!(json!(expected), json!(next));
        for invalid in [
            "other:latest",
            "registry.example:5000/team/app@bad",
            "registry.example:5000/team/app:other;cmd",
            "registry.example:5000/team/app/foo:next",
        ] {
            assert!(candidate(&old, invalid).is_err());
        }
        old.config.repo = "https://git.example.test/team/shop.git".into();
        old.config.source = "Dockerfile".into();
        old.config.branch = "main".into();
        old.runtime.revision = "4".repeat(40);
        old.config.version = "4".repeat(12);
        let release = candidate(&old, "release/next")?;
        assert_eq!(release.branch, "release/next");
        assert_eq!(release.version, "");
        assert_eq!(release.env, old.config.env);
        assert!(candidate(&old, "--file").is_err());
        assert!(candidate(&old, "https://other.invalid/app.git").is_err());
        old.config.template = "catalog".into();
        assert!(candidate(&old, "main").is_err());
        assert!(candidate(&item(Method::Systemd)?, "").is_err());
        assert!(candidate(&item(Method::Compose)?, "ignored").is_err());
        Ok(())
    }

    #[test]
    fn frozen_compose_allows_only_image_versions_with_the_same_launch_settings() -> Result<()> {
        let mut cfg = item(Method::Compose)?.config;
        let old = "services:\n  web:\n    image: site:1\n    pull_policy: never\n    environment: {MODE: prod}\n    volumes: [cache:/data]\nvolumes:\n  cache: {}\n";
        let next = old.replace("site:1", "site:2");
        assert!(compatible(old.as_bytes(), next.as_bytes(), &cfg).is_err());
        cfg.repo = "https://git.example.test/team/shop.git".into();
        cfg.branch = "release".into();
        let approved = compatible(old.as_bytes(), next.as_bytes(), &cfg)?;
        assert_eq!(approved.model["services"]["web"]["image"], "site:2");
        for bad in [
            old.replace("prod", "dev"),
            old.replace("/data", "/other"),
            old.replace("site:1", "else:1"),
            old.replace("never", "always"),
            old.replace("web:", "new:"),
            old.replace("site:1", "site:1\n    ports: ['1234:80']"),
        ] {
            assert!(
                compatible(old.as_bytes(), bad.as_bytes(), &cfg).is_err(),
                "{bad}"
            );
        }
        Ok(())
    }

    #[test]
    fn supports_duplicate_versions_in_lock_reports_but_never_returns_commands_or_locations()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("repo/app");
        fs::create_dir_all(&dir)?;
        let file = dir.join("requirements.txt");
        fs::write(&file, b"alpha==1.0\nalpha==1.1\nbeta==1.1\nold==1.0\n")?;
        let before = dependencies::inspect_locks(temp.path(), "app")?;
        fs::write(
            &file,
            b"alpha==1.1\nbeta==1.1\nnew==1.0\n--index-url https://must-stay@private.invalid\n",
        )?;
        let after = dependencies::inspect_locks(temp.path(), "app")?;
        let delta = compare(&before, &after).proof;
        assert_eq!(delta["count"], 3);
        assert_eq!(delta["rows"][0]["before"], "1.0, 1.1");
        assert_eq!(delta["rows"][0]["after"], "1.1");
        assert!(!delta.to_string().contains("must-stay"));
        assert_eq!(compare(&after, &after).proof["count"], 0);
        assert_eq!(
            compare(&Report::default(), &after).proof["available"],
            false
        );
        fs::write(dir.join("Cargo.lock"), "not toml :::")?;
        let incomplete = dependencies::inspect_locks(temp.path(), "app")?;
        assert_eq!(compare(&before, &incomplete).proof["available"], false);
        Ok(())
    }

    #[tokio::test]
    async fn v1_difference_bytes_remain_independent_of_language_and_include_no_labels() {
        let mut report = Report::default();
        report.files.push("Cargo.lock".into());
        let target = Report::default();
        let original = json!({"available":false,"reason":"В целевом коммите нет читаемого lock-файла или SBOM.",
            "count":0,"rows":[],"files":[],"before":0,"after":0});
        for (tag, caption) in [
            ("en", "target commit"),
            ("ru", "целевом коммите"),
            ("de", "Ziel-Commit"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let diff = compare(&report, &target);
                    assert_eq!(
                        serde_json::to_vec(&diff.proof).unwrap(),
                        serde_json::to_vec(&original).unwrap()
                    );
                    let view = diff.display();
                    assert!(field(&view, "reason").contains(caption));
                    assert_eq!(view["labels"]["reason"]["key"], "server.dep_update.missing");
                    for key in ["available", "count", "rows", "files", "before", "after"] {
                        assert_eq!(view[key], original[key]);
                    }
                })
                .await;
        }
    }

    #[tokio::test]
    async fn stale_or_unconfirmed_input_is_rejected_before_fetching_any_source() -> Result<()> {
        let now = crate::now();
        let old = item(Method::Docker)?;
        let request = json!({"id":old.config.id(),"release":old.runtime.release});
        let mut smuggled = request.clone();
        smuggled["config"] = json!({"repo":"https://other.invalid/extra"});
        assert!(serde_json::from_value::<Request>(smuggled).is_err());
        let mut plan: Request = serde_json::from_value(request)?;
        plan.validate(false, now)?;
        assert!(plan.validate(true, now).is_err());
        plan.confirm = true;
        plan.plan = "old".into();
        plan.expires = now;
        assert!(plan.validate(true, now).is_err());
        plan.expires = now + 901;
        assert!(plan.validate(true, now).is_err());
        plan.expires = now + 899;
        assert!(plan.validate(false, now).is_err());
        let root = tempfile::tempdir()?;
        let dir = runtime::state_dir(root.path(), &plan.id);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("active.json"), serde_json::to_vec(&old)?)?;
        plan.release = "b".repeat(32);
        let error = execute(root.path(), plan).await.unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.apps.changed"
        );
        let src = inspect(root.path(), &old, &old.config).await?;
        assert!(src.revision.is_none());
        assert_eq!(
            src.diff.proof,
            json!({"available":false,"reason":"В манифесте образа нет списка библиотек. Для новой сборки загрузите SBOM из CI."})
        );
        assert!(
            review_images(&dir, &old, &old.config, &src, &Auth::default())
                .await
                .is_err()
        );
        let mut audit = Review {
            changed: false,
            artifacts: vec![],
            pins: vec![],
            volumes: 0,
        };
        audit.record("Git", "a", "b", "");
        assert!(audit.changed);
        assert!(
            audit
                .image(
                    &Auth::default(),
                    "web",
                    "bad/value@",
                    "unverified",
                    Pull::Never
                )
                .await
                .is_err()
        );
        Ok(())
    }
}
