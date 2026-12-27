//! Redeploy an existing app from a reviewed Git revision or immutable images.
//! The client can select a ref, but cannot supply a repository, configuration,
//! credential, command, Compose document or a replacement set of image IDs.
use crate::{
    broker::Task,
    compose::{self, Pull},
    connections::registry::Auth,
    dependencies::{self, Report},
    deploy::{self, Config, Deployment, Method},
    node::Node,
    runtime,
    template_update::{Pin, repository},
    util::{digest, field},
    versions::{self, Reviewed},
};
use anyhow::{Context, Result, bail, ensure};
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
    confirm: bool,
}

impl Request {
    fn validate(&self, apply: bool, now: i64) -> Result<()> {
        ensure!(
            !self.release.is_empty() && self.release.len() <= 64 && self.reference.len() <= 240,
            "Укажите текущий релиз и проверьте длину названия версии"
        );
        ensure!(
            self.confirm == apply
                && if apply {
                    !self.plan.is_empty()
                } else {
                    self.plan.is_empty()
                },
            "Получите план и подтвердите обновление приложения отдельно"
        );
        ensure!(
            (!apply && self.expires == 0) || (self.expires > now && self.expires <= now + 900),
            "План истёк. Проверьте сборку заново"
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
                .context("Уже идёт проверка приложений")?,
        )
    } else {
        None
    };
    let request_id = data
        .as_object_mut()
        .context("Ожидается объект JSON")?
        .remove("request_id");
    let request: Request = serde_json::from_value(data)
        .context("Передайте только инстанс, релиз и проверенную версию с подтверждением")?;
    request.validate(apply, crate::now())?;
    let item = node.deployment(&request.id).await?;
    ensure!(
        item.runtime.release == request.release,
        "Текущая сборка изменилась. Обновите отчёт"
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
        let message = format!(
            "{id} · приложение обновлено, запуск проверен · {}",
            installed.config.version
        );
        node.db
            .record_change(
                "deploy",
                Some((&id, "owner", "done")),
                message.clone(),
                crate::timeline::delta(
                    &crate::timeline::instance(&item),
                    &crate::timeline::instance(&installed),
                ),
            )
            .await?;
        task.finish(true, &message);
        Ok(
            json!({"id":id,"version":installed.config.version,"release":installed.runtime.release,
            "previous":item.runtime.release,"revision":installed.runtime.revision,
            "healthy":installed.runtime.running,"http":!installed.config.health.is_empty()}),
        )
    }
    .await;
    if let Err(e) = &result {
        task.finish(false, &e.to_string());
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
        "Для шаблона откройте сравнение в карточке инстанса. Произвольная замена образов недоступна"
    );
    ensure!(item.runtime.running, "Перед обновлением запустите инстанс");
    if !cfg.repo.is_empty() {
        if !reference.is_empty() {
            cfg.branch = reference.into();
        }
        ensure!(
            deploy::branch(&cfg.branch),
            "Укажите ветку, тег или полный SHA коммита Git"
        );
    } else {
        match cfg.method {
            Method::Docker => {
                if !reference.is_empty() {
                    ensure!(
                        valid_image(&cfg.source, reference),
                        "Можно выбрать только другой тег или digest того же образа Docker"
                    );
                    cfg.source = reference.into();
                }
            }
            Method::Compose => ensure!(
                reference.is_empty(),
                "Для Compose без Git проверяются образы из сохранённого файла"
            ),
            Method::Systemd => bail!(
                "У этой программы нет источника Git. Замените файл на сервере и обновите инстанс из настроек запуска"
            ),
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

fn compare(current: &Report, target: &Report) -> Value {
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
        "В целевом коммите нет читаемого lock-файла или SBOM."
    } else if current.files.is_empty() {
        "Для установленного коммита нет снимка зависимостей."
    } else if !available {
        "Не все файлы удалось прочитать полностью."
    } else {
        ""
    };
    json!({"available":available,"reason":reason,"count":count,"rows":rows,"files":target.files,
           "before":current.components.len(),"after":target.components.len()})
}

struct Source {
    revision: Option<String>,
    compose: Vec<u8>,
    diff: Value,
}

async fn inspect(root: &Path, old: &Deployment, cfg: &Config) -> Result<Source> {
    let mut source = Source {
        revision: None,
        compose: vec![],
        diff: json!({"available":false,"reason":"В манифесте образа нет списка библиотек. Для новой сборки загрузите SBOM из CI."}),
    };
    if cfg.repo.is_empty() {
        if cfg.method == Method::Compose {
            source.compose = runtime::compose_source(old)?;
        }
        return Ok(source);
    }
    let (dir, revision) = runtime::review_checkout(root, cfg).await?;
    let base = runtime::inside(&dir.path().join("repo"), &cfg.directory)?;
    ensure!(base.is_dir(), "Папка приложения не найдена в этом коммите");
    match cfg.method {
        Method::Compose => {
            let file = runtime::inside(&base, &cfg.source)
                .context("Файл Compose не найден в выбранном коммите")?;
            source.compose = runtime::read_limited(&file, 256 * 1024)?;
            let plan = compose::plan(&source.compose, cfg, "preview")
                .context("Проверьте файл Compose и настройки запуска в карточке инстанса")?;
            crate::sources::check_builds(
                file.parent().context("Не найдена папка Compose")?,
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
                "Dockerfile не найден в выбранном коммите"
            );
        }
        Method::Systemd if cfg.start.trim().is_empty() && cfg.build.trim().is_empty() => {
            ensure!(
                runtime::inside(&base, &cfg.source).is_ok_and(|p| p.is_file()),
                "Файл приложения не найден в выбранном коммите"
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
        "Файл Compose на сервере изменён. Сначала откройте предпросмотр в настройках запуска"
    );
    let mut previous = compose::plan(before, cfg, "preview")
        .context("Проверьте сохранённый Compose в настройках запуска")?;
    let new = compose::plan(after, cfg, "preview")
        .context("Проверьте новый Compose в настройках запуска")?;
    ensure!(
        !cfg.repo.is_empty() || new.builds.is_empty(),
        "Файл содержит локальную сборку. Используйте настройки запуска для проверки исходников"
    );
    ensure!(
        new.missing.is_empty(),
        "Для новой сборки не хватает переменных. Откройте настройки запуска"
    );
    for (name, row) in previous.model["services"]
        .as_object_mut()
        .context("Нет сервисов Compose")?
    {
        let reference = field(&new.model["services"][name], "image");
        ensure!(
            valid_image(field(row, "image"), reference),
            "Изменился сервис или источник образа Compose. Сравните настройки запуска"
        );
        row["image"] = json!(reference);
    }
    ensure!(
        previous.model == new.model
            && previous.selected == new.selected
            && previous.pull == new.pull
            && previous.changes == new.changes
            && previous.builds == new.builds,
        "Изменились параметры Compose. Сравните сервисы, тома, порты и переменные в настройках запуска"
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
        "Проверьте идентификаторы образов и настройку источника"
    );
    let local = pull == Pull::Never
        || reference.ends_with(":local")
        || (pull != Pull::Always
            && !reference.contains('@')
            && versions::inspect("image", current)
                .await
                .context("Не удалось проверить источник текущего образа")?["RepoDigests"]
                .as_array()
                .is_none_or(|rows| rows.is_empty()));
    if !local {
        return Pin::resolve(auth, service, reference).await;
    }
    let image=versions::inspect("image",reference).await.with_context(||format!("{service} · локальный образ не найден. Подготовьте его на этом сервере и повторите проверку"))?;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    let id = field(&image, "Id");
    ensure!(
        versions::image_id(id) && image["Os"] == "linux" && image["Architecture"] == arch,
        "Проверьте идентификатор образа и платформу Linux/{arch}"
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
            "Неизвестен текущий образ"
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
        let frozen = runtime::read_limited(&dir.join("compose-source.yaml"), 256 * 1024).context(
            "Нет исходного Compose предыдущего релиза. Сначала проверьте настройки запуска",
        )?;
        let plan = compatible(&frozen, &source.compose, cfg)?;
        let hashes: BTreeMap<String, String> = serde_json::from_slice(&runtime::read_limited(
            &dir.join("compose-images.json"),
            64 * 1024,
        )?)?;
        let services = plan.model["services"]
            .as_object()
            .context("Нет сервисов Compose")?;
        ensure!(
            hashes.keys().eq(services.keys()) && hashes.values().all(|id| versions::image_id(id)),
            "Состав установленного проекта изменился. Проверьте настройки запуска"
        );
        review.volumes = plan.model["volumes"].as_object().map_or(0, |o| o.len());
        for (name, row) in services {
            let reference = field(row, "image");
            let current = &hashes[name];
            if plan.builds.iter().any(|(image, _, _)| image == reference) {
                ensure!(
                    reference == format!("{}-{}:preview", cfg.runtime(), name.to_lowercase()),
                    "Проверьте имя образа для сборки Compose"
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
        "Сборка изменилась. Откройте новый отчёт"
    );
    let mut cfg = candidate(&old, &req.reference)?;
    runtime::configure_access(root, &mut cfg)?;
    ensure!(
        old.config.direct == cfg.direct,
        "Режим прокси изменился. Проверьте публикацию в настройках запуска"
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
        "Подтвердите выбранную версию"
    );
    let auth = Auth::from_config(root, &cfg)?;
    let source = inspect(root, &old, &cfg).await?;
    let dir = runtime::control_dir(root, &old);
    let review = review_images(&dir, &old, &cfg, &source, &auth).await?;
    let (_, _, free, _) = crate::metrics::space(root)?;
    ensure!(
        free > 100 * 1024 * 1024,
        "Для обновления нужно не менее 100 МиБ свободного места"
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
        &source.diff,
        req.expires,
    ))?);
    if !apply {
        return Ok(
            json!({"id":req.id,"release":req.release,"reference":reference,
            "changed":review.changed,"artifacts":review.artifacts,"volumes":review.volumes,
            "build":source.revision.is_some(),"http":!cfg.health.is_empty(),
            "diff":source.diff,"expires":req.expires,"plan":token}),
        );
    }
    ensure!(
        token == req.plan,
        "Сборка, ветка, образ или настройки изменились. Проверьте план заново"
    );
    ensure!(review.changed, "Указанная версия уже запущена");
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
        "Во время подготовки изменился инстанс"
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
        let delta = compare(&before, &after);
        assert_eq!(delta["count"], 3);
        assert_eq!(delta["rows"][0]["before"], "1.0, 1.1");
        assert_eq!(delta["rows"][0]["after"], "1.1");
        assert!(!delta.to_string().contains("must-stay"));
        assert_eq!(compare(&after, &after)["count"], 0);
        assert_eq!(compare(&Report::default(), &after)["available"], false);
        fs::write(dir.join("Cargo.lock"), "not toml :::")?;
        let incomplete = dependencies::inspect_locks(temp.path(), "app")?;
        assert_eq!(compare(&before, &incomplete)["available"], false);
        Ok(())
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
        assert!(error.to_string().contains("Сборка изменилась"));
        let src = inspect(root.path(), &old, &old.config).await?;
        assert!(src.revision.is_none());
        assert_eq!(src.diff["available"], false);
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
