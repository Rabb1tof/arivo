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
            "Для переноса с проверкой томов обновите панель и оба агента Arivo"
        );
        valid_id(&self.id)?;
        valid_id(&self.target)?;
        ensure!(
            self.id.split(':').next() == self.target.split(':').next(),
            "Имя проекта при переносе не меняется"
        );
        ensure!(
            self.bind == 0 || self.bind >= 1024 && !matches!(self.bind,8731..=8733 | 28731..=28732),
            "Выберите свободный локальный порт от 1024, вне портов Arivo"
        );
        Ok(())
    }

    pub(super) fn private_config(&self, original: &Config, source: &[u8]) -> Result<Config> {
        self.validate()?;
        ensure!(
            original.dns.is_none()
                && !matches!(original.template.as_str(), "adguard-home" | "headscale"),
            "Выберите сеть и адреса этого приложения в каталоге на новом сервере"
        );
        ensure!(
            original.id() == self.id && original.method == Method::Compose,
            "Перенос данных доступен для Compose с именованными томами"
        );
        let mut cfg = original.clone();
        cfg.instance = self
            .target
            .split_once(':')
            .context("Нет имени инстанса")?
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
                "Шаблон с особыми портами требует отдельной настройки. Выберите перенос только настроек"
            );
            ensure!(
                crate::recipes::bytes(&cfg)?.as_ref() == source
                    && cfg.template_hash == digest(source),
                "Сохранённая редакция шаблона недоступна на сервере"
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
                .context("Фоновой службе локальный порт не нужен")?;
            port.host = self.bind;
        }
        runtime::validate_received(&cfg).context("Шаблон нельзя запустить без внешнего адреса или специальных разрешений. Выберите перенос настроек")?;
        let plan = crate::compose::plan(source, &cfg, "migration")?;
        ensure!(
            plan.builds.is_empty() && plan.missing.is_empty(),
            "Для переноса нужен самодостаточный Compose без сборки и незаданных переменных"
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
        self.long_exports == Some(true) || !self.registry_manifests.is_empty()
    }

    pub(crate) fn destination_payload(&self) -> Result<Value> {
        ensure!(
            self.long_exports.is_some()
                || !self.running
                || self.request.moving
                || self.databases == 0
                || !self.images.keys().any(|name| may_exceed_limit(name)),
            "Для проверки имён дампов работающей базы обновите агент и исполнитель источника"
        );
        let mut payload = serde_json::to_value(self)?;
        // A checked short export still uses the original destination format.
        if self.long_exports == Some(false) {
            payload
                .as_object_mut()
                .context("Не удалось подготовить сведения для переноса")?
                .remove("long_exports");
        }
        Ok(payload)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.request.validate()?;
        ensure!(
            matches!(self.arch.as_str(), "x86_64" | "aarch64"),
            "Архитектура не поддерживается"
        );
        ensure!(
            self.release.len() == 32
                && self.release.bytes().all(|c| c.is_ascii_hexdigit())
                && valid_hash(&self.identity)
                && valid_hash(&self.stamp)
                && valid_hash(&self.archive_hash),
            "Неверная версия инстанса"
        );
        ensure!(
            !self.volumes.is_empty()
                && self.volumes.len() <= 128
                && self
                    .volumes
                    .values()
                    .try_fold(0u64, |acc, n| acc.checked_add(*n))
                    == Some(self.bytes),
            "Объём томов не подтверждён"
        );
        for name in self.volumes.keys() {
            ident(name)?;
        }
        ensure!(
            !self.images.is_empty() && self.images.len() <= 128,
            "Некорректный список образов"
        );
        for (service, img) in &self.images {
            ident(service)?;
            ensure!(
                versions::image_id(&img.id),
                "Не удалось подтвердить образ {service}"
            );
            if !img.fetch.is_empty() {
                ensure!(
                    digest_ref(&img.fetch),
                    "Требуется образ по неизменяемой ссылке"
                );
            }
        }
        ensure!(
            self.registry_manifests
                .iter()
                .all(|(name, manifest)| self.images.contains_key(name)
                    && versions::image_id(manifest)),
            "Проверьте манифесты образов исходного проекта"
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
                && self.release == item.runtime.release
                && self.archive_hash == payload_hash(&item.config, yaml, images)?
                && self.images.len() == images.len()
                && self
                    .images
                    .iter()
                    .all(|(k, img)| images.get(k) == Some(&img.id)),
            "Состав приложения в копии не совпадает с проверенным"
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
            "Манифесты образов изменились после проверки"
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
            "Во время создания копии изменились тома или описание источника"
        );
        Ok(())
    }

    pub(crate) fn limit(&self) -> u64 {
        self.bytes.saturating_mul(2).saturating_add(MIN_SPACE)
    }
    pub(crate) fn unchanged(&self, other: &Self) -> Result<()> {
        ensure!(
            self.request.id == other.request.id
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
            "Источник, его тома или версии изменились. Проверьте перенос заново"
        );
        ensure!(
            other.bytes
                <= self
                    .bytes
                    .saturating_add((self.bytes / 10).max(16 * 1024 * 1024)),
            "Данные заметно выросли. Повторите оценку свободного места"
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
}

pub(crate) fn check_target(a: &Target, b: &Target) -> Result<()> {
    ensure!(
        a.protected
            && b.protected
            && a.transfer_v2 == b.transfer_v2
            && a.arch == b.arch
            && a.docker == b.docker
            && a.compose == b.compose
            && a.restic == b.restic
            && a.bind == b.bind
            && a.proxy == b.proxy
            && b.missing <= a.missing,
        "Параметры нового сервера изменились. Нужна повторная проверка"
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
            "Служба или манифест образа не соответствуют релизу"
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
        .context("Нет доступа к Docker")?;
    let compose = data::docker(&["compose", "version", "--short"])
        .await
        .context("Не найден Docker Compose v2")?;
    let raw = output(
        program(
            store::restic()
                .to_str()
                .context("Проверьте путь к restic")?,
        )
        .arg("version"),
        10,
        8192,
    )
    .await
    .context("Установите restic на обоих серверах через «Сервисы → Компоненты»")?;
    let restic = std::str::from_utf8(&raw)?
        .split_whitespace()
        .nth(1)
        .context("Не удалось определить версию restic")?
        .to_owned();
    ensure!(
        crate::dependencies::tag(&docker)
            && crate::dependencies::tag(&compose)
            && crate::dependencies::tag(&restic)
            && supported_compose(&compose)
            && semver::Version::parse(&restic).is_ok_and(|v| v >= semver::Version::new(0, 16, 0)),
        "Для переноса нужны Docker Compose 2 или новее и restic 0.16 или новее"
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
        "Проверьте архитектуру и версию образа"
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
) -> Result<BTreeSet<String>> {
    let mut planned = BTreeMap::new();
    for spec in service["volumes"].as_array().into_iter().flatten() {
        let (name, rest) = spec
            .as_str()
            .and_then(|v| v.split_once(':'))
            .context("Проверьте именованные тома Compose")?;
        let path = rest.split(':').next().unwrap_or("").trim_end_matches('/');
        ensure!(
            path.starts_with('/')
                && !path.contains("//")
                && !path.split('/').any(|p| matches!(p, "." | ".."))
                && planned
                    .insert(path, format!("{key}_{}", ident(name)?))
                    .is_none(),
            "Для каждой точки данных нужен отдельный именованный том"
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
            path
        } else {
            "неподтверждённая точка хранения"
        };
        missing.insert(label.to_owned());
    };
    let declared = &image["Config"]["Volumes"];
    ensure!(
        image["Config"].is_object() && (declared.is_null() || declared.is_object()),
        "Не удалось подтвердить тома образа"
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
            "Не удалось подтвердить точки подключения работающего сервиса"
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
            missing.insert("PGDATA вне именованного тома".into());
        }
    }
    Ok(missing)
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
        .context("В приложении нет именованных томов. Выберите перенос настроек")?
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        !volume_names.is_empty(),
        "Для приложения без томов выберите перенос настроек"
    );
    let mut pins = BTreeMap::new();
    let mut databases = 0;
    let mut excluded = Vec::new();
    for (name, id) in &images {
        ensure!(versions::image_id(id), "Сохранённый образ не найден");
        let mounts = if let Some(container) = living.get(name) {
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
                .context("Не удалось сверить тома контейнера")?;
            ensure!(
                current == id,
                "Запущенный образ не совпадает с закреплённой версией службы"
            );
            Some(
                serde_json::from_str::<Value>(mounts)
                    .context("Не удалось прочитать список томов контейнера")?,
            )
        } else {
            None
        };
        let image = versions::inspect("image", id)
            .await
            .context("Не найден исходный образ Docker")?;
        platform(&image, id)?;
        for path in uncovered(
            &cfg.runtime(),
            &model["services"][name],
            &image,
            mounts.as_ref(),
        )? {
            excluded.push(format!("{name} · {path}"));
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
        "Не все данные попадут в копию. Подключите именованные тома и повторите проверку. {}",
        excluded
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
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
        .context("Не удалось оценить объём тома")?;
        let size = std::str::from_utf8(&size)?
            .split_whitespace()
            .next()
            .context("Нет размера тома")?
            .parse::<u64>()?;
        bytes = bytes
            .checked_add(size)
            .context("Слишком большой объём данных")?;
        volumes.insert(name.clone(), size);
        stamps.insert(name, stamp);
    }
    let identity = crate::placement::identity(&app)?;
    let archive_hash = payload_hash(cfg, &yaml, &images)?;
    let stamp = digest(serde_json::to_vec(&(&archive_hash, &stamps, &pins))?);
    let free = crate::metrics::space(root)?.2;
    ensure!(
        free > bytes.saturating_mul(4).saturating_add(MIN_SPACE),
        "На источнике мало места для временной копии. Освободите место в разделе исполнителя"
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
        "На новом сервере уже есть инстанс или сохранённые данные с таким именем. Укажите другое имя"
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
        "Найден посторонний том с именем нового проекта. Выберите другое имя инстанса"
    );
    let names = data::docker(&[
        "ps",
        "-aq",
        "--filter",
        &format!("label=com.docker.compose.project={key}"),
    ])
    .await?;
    ensure!(names.is_empty(), "Проект Docker уже занят на новом сервере");
    let direct = crate::gateway::engine(root)? == crate::gateway::Engine::None;
    let port = Method::Compose.host_port(info.port, info.local_port, direct);
    if port > 0 {
        ensure!(
            port >= 1024 && !matches!(port,8731..=8733|28731..=28732),
            "Запрещённый локальный порт"
        );
        let all = runtime::reservations(root)?;
        ensure!(
            !all.iter().any(|r| r.host == port
                || r.published == port
                || r.ports
                    .iter()
                    .any(|p| p.protocol == Protocol::Tcp && p.host == port)),
            "Локальный порт {port} уже закреплён за другим инстансом"
        );
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).with_context(|| {
            format!("Локальный порт {port} занят на новом сервере. Выберите другой")
        })?;
    }
    Ok(port)
}

pub(super) async fn destination(root: &Path, info: &Source, pull: bool) -> Result<Target> {
    info.validate()?;
    ensure!(
        info.arch == std::env::consts::ARCH,
        "Архитектура серверов различается. Подготовьте совместимую сборку вручную"
    );
    let (docker, compose, restic) = tools().await?;
    let bind = ensure_empty(root, info).await?;
    let storage = data::docker(&["info", "--format", "{{.DockerRootDir}}"]).await?;
    let storage = Path::new(&storage);
    ensure!(
        storage.is_absolute() && storage.is_dir(),
        "Не найдено локальное хранилище Docker"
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
            "Установите на новом сервере исходный образ службы {name} с ID {} и повторите проверку",
            &img.id[..19]
        );
        required = required.saturating_add(img.bytes);
        missing.push(img);
    }
    ensure!(
        free > required,
        "Недостаточно места для копии, её проверки и томов. Требуется минимум {} МиБ",
        required / 1024 / 1024 + 1
    );
    let count = missing.len();
    if pull && !missing.is_empty() {
        for img in missing {
            versions::docker(&["image","pull","--quiet","--",&img.fetch],480).await
                .context("Не удалось получить точный образ. Для закрытого реестра заранее загрузите его на новый сервер")?;
            platform(&versions::inspect("image", &img.id).await?, &img.id)?;
        }
        free = crate::metrics::space(root)?
            .2
            .min(crate::metrics::space(storage)?.2);
        ensure!(
            free > info.bytes.saturating_mul(5).saturating_add(MIN_SPACE),
            "После загрузки образов на новом сервере недостаточно места для данных"
        );
    }
    Ok(Target {
        transfer_v2: info.requires_v2(),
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
                    "сторонним контейнером"
                } else {
                    "каталог данных"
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
    fn every_service_must_cover_both_live_mounts_and_dockerfile_volumes() -> Result<()> {
        let pg = json!({"Config":{"Volumes":{"/var/lib/postgresql/data":{}}}});
        let anonymous = json!({"Type":"volume","Name":"unattached","Driver":"local","Destination":"/var/lib/postgresql/data"});
        let db = json!({"image":"postgres:17"});
        let auth = json!({"image":"demo","volumes":["uploads:/files"]});
        let existing = json!([{"Type":"volume","Driver":"local","Name":"project_uploads","Destination":"/files"}]);
        assert!(uncovered("project", &auth, &json!({"Config":{}}), Some(&existing))?.is_empty());
        for actual in [Some(json!([anonymous])), None] {
            let missing = uncovered("project", &db, &pg, actual.as_ref())?;
            assert!(missing.contains("/var/lib/postgresql/data"));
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
