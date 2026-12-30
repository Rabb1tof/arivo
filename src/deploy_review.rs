//! Make deployment changes reviewable without copying environment values,
//! shell literals or the original Compose file into a durable receipt.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const REVIEW: &str = "Изменились параметры запуска. Сравните команды, тома и адреса в настройках запуска и подтвердите развёртывание вручную";

/// The webhook may select a branch and create a private sibling. Keep the
/// server-derived instance, branch and address pattern, never caller supplied
/// commands or a different source. Existing targets have no such exceptions.
pub(super) fn require_unchanged(old: &Deployment, next: &Config, child: bool) -> Result<()> {
    let mut allowed = old.config.clone();
    allowed.version.clone_from(&next.version);
    if child {
        ensure!(
            next.automatic && next.instance != old.config.instance,
            REVIEW
        );
        allowed.instance.clone_from(&next.instance);
        allowed.automatic = true;
        allowed.branch.clone_from(&next.branch);
        allowed.env.clear();
        allowed.domains.clone_from(&next.domains);
        allowed.redirect_aliases = false;
        allowed.publish = 0;
        allowed.ports.clear();
        allowed.direct_public = false;
        allowed.bind = 0;
        if allowed.port > 0 && allowed.method == Method::Systemd {
            ensure!((18080..30000).contains(&next.port), REVIEW);
            allowed.port = next.port;
        } else if allowed.port > 0 && allowed.direct {
            ensure!((18080..30000).contains(&next.bind), REVIEW);
            allowed.bind = next.bind;
        }
    }
    ensure!(
        !old.runtime.publication_pending
            && serde_json::to_value(allowed)? == serde_json::to_value(next)?,
        REVIEW
    );
    Ok(())
}

#[derive(Default)]
pub(super) struct Files {
    pub compose: Option<String>,
    pub builds: BTreeMap<String, String>,
    needs_registry_pins: bool,
}

pub(crate) struct BuildInput {
    pub recipe: Vec<u8>,
    pub ignore: Option<Vec<u8>>,
    pub stamp: String,
}

fn input_bytes(dir: &Path, file: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    crate::sources::open(dir, file, true)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 256 * 1024, "Файл сборки больше 256 КиБ");
    Ok(bytes)
}

pub(crate) fn build_input(dir: &Path, file: &str) -> Result<BuildInput> {
    let recipe = input_bytes(dir, file)?;
    let mut ignore = None;
    for name in [format!("{file}.dockerignore"), ".dockerignore".into()] {
        if dir.join(&name).try_exists()? {
            ignore = Some(input_bytes(dir, &name)?);
            break;
        }
    }
    let stamp = digest(serde_json::to_vec(&(
        file,
        digest(&recipe),
        ignore.as_ref().map(digest),
    ))?);
    Ok(BuildInput {
        recipe,
        ignore,
        stamp,
    })
}

fn build_hash(inputs: &BTreeMap<String, String>) -> Result<Option<String>> {
    if inputs.is_empty() {
        return Ok(None);
    }
    Ok(Some(digest(serde_json::to_vec(inputs)?)))
}

pub(super) fn verify_builds(
    files: &Files,
    preview: Option<&str>,
    expected: Option<&str>,
    local: bool,
) -> Result<()> {
    // Git commits have an independent SHA check. A local context is mutable:
    // never accept a build there without both the reviewed YAML and files.
    if local || expected.is_some() {
        ensure!(
            build_hash(&files.builds)?.as_deref() == expected,
            "Состав сборки, Dockerfile или .dockerignore изменились. Получите новый предпросмотр"
        );
        if local && !files.builds.is_empty() {
            ensure!(
                preview.is_some() && preview == files.compose.as_deref(),
                "Подтвердите проверенную конфигурацию Compose перед локальной сборкой"
            );
        }
    }
    Ok(())
}

fn dockerfile(cfg: &Config) -> &str {
    if cfg.source.is_empty() {
        "Dockerfile"
    } else {
        &cfg.source
    }
}

fn service_build<'a>(
    plan: &'a crate::compose::Plan,
    service: &Value,
) -> Option<(&'a str, &'a str)> {
    plan.builds
        .iter()
        .find(|(image, _, _)| service["image"] == *image)
        .map(|(_, directory, file)| (directory.as_str(), file.as_str()))
}

fn compose_folder(base: &Path, cfg: &Config) -> Result<PathBuf> {
    Ok(inside(base, &cfg.source)?
        .parent()
        .context("Нет каталога Compose")?
        .to_owned())
}

/// Record Dockerfiles with the release, never by trusting the live project
/// directory when a later push arrives.
pub(super) fn git_files(cfg: &Config, base: &Path) -> Result<Files> {
    let mut files = Files::default();
    match cfg.method {
        Method::Systemd => {}
        Method::Docker => {
            files.builds.insert(
                "Dockerfile".into(),
                build_input(base, dockerfile(cfg))?.stamp,
            );
        }
        Method::Compose => {
            let source = input_bytes(base, &cfg.source)?;
            files.compose = Some(digest(&source));
            let plan = crate::compose::plan(&source, cfg, "preview")?;
            let context = compose_folder(base, cfg)?;
            for (name, service) in plan.model["services"]
                .as_object()
                .context("Нет сервисов Compose")?
            {
                if let Some((folder, file)) = service_build(&plan, service) {
                    let input = build_input(&inside(&context, folder)?, file)?;
                    files.builds.insert(name.clone(), input.stamp);
                } else if !matches!(plan.pull.get(name), Some(crate::compose::Pull::Always)) {
                    files.needs_registry_pins = true;
                }
            }
        }
    }
    Ok(files)
}

pub(super) fn verify_files(
    root: &Path,
    baseline: Option<&Deployment>,
    files: &Files,
) -> Result<Option<String>> {
    if let Some(old) = baseline {
        ensure!(
            old.runtime.build_inputs == files.builds,
            "Изменился Dockerfile или у старого релиза нет проверенной копии. Проверьте сборку в настройках запуска"
        );
        if let Some(source) = &files.compose {
            ensure!(*source == digest(frozen_compose(root, old)?), REVIEW);
            // Without the old receipt an automatic update could only guess
            // which image a mutable registry tag meant on the last launch.
            ensure!(
                !files.needs_registry_pins
                    || control_dir(root, old)
                        .join("compose-images.json")
                        .try_exists()?,
                "Нет подтверждённых образов предыдущего релиза. Сверьте образы в настройках запуска и подтвердите развёртывание вручную"
            );
        }
    }
    Ok(files.compose.clone())
}

pub(crate) fn changed_settings(
    root: &Path,
    old: &Deployment,
    bytes: Option<&[u8]>,
    base: Option<&Path>,
) -> Result<Option<Value>> {
    let changed = if let Some(dir) = base {
        let files = git_files(&old.config, dir)?;
        verify_files(root, Some(old), &files).is_err()
    } else {
        let source = bytes.context("Проверьте исходный Compose")?;
        !frozen_compose(root, old).is_ok_and(|saved| saved == source)
    };
    if !changed {
        return Ok(None);
    }
    let report = describe(root, &old.config, bytes, base).unwrap_or_else(|_| Review {
        summary: json!({"Проверка":"Новый файл требует ручной проверки в настройках запуска"}),
        build: None,
        plan: json!({"blocked":true,"storage":"unknown","items":[]}),
        visible: BTreeSet::new(),
    });
    Ok(Some(json!({"kind":"settings", "available":false,
        "message":"Изменилась конфигурация проекта. Для обновления проверьте настройки запуска",
        "deployment_review":report.summary,"deployment_fields":report.visible,"launch_plan":report.plan})))
}

// Only known program and task names are safe to display. In particular,
// shell assignment values, arbitrary arguments, URLs, expansions and quoted
// scripts must never be copied into an inbox record.
pub(crate) fn command(raw: &Value) -> String {
    let tokens = match raw {
        Value::Array(values) => values
            .iter()
            .map(|s| s.as_str().unwrap_or(""))
            .collect::<Vec<_>>(),
        Value::String(s) => s.split_whitespace().collect(),
        _ => Vec::new(),
    };
    let mut shown = vec![];
    let mut hidden = false;
    for word in tokens {
        if matches!(
            word,
            "exec"
                | "sh"
                | "/bin/sh"
                | "bash"
                | "/bin/bash"
                | "-c"
                | "-ec"
                | "npm"
                | "npx"
                | "pnpm"
                | "yarn"
                | "bun"
                | "node"
                | "server.js"
                | "app.js"
                | "index.js"
                | "python"
                | "python3"
                | "pip"
                | "pip3"
                | "uv"
                | "gunicorn"
                | "uvicorn"
                | "manage.py"
                | "app.py"
                | "java"
                | "dotnet"
                | "cargo"
                | "go"
                | "make"
                | "ruby"
                | "bundle"
                | "php"
                | "composer"
                | "chmod"
                | "+x"
                | "curl"
                | "wget"
                | "cp"
                | "mv"
                | "rm"
                | "echo"
                | "sleep"
                | "sudo"
                | "ci"
                | "install"
                | "run"
                | "build"
                | "start"
                | "test"
                | "serve"
                | "dev"
                | "production"
                | "migrate"
                | "worker"
                | "publish"
                | "restore"
                | "--release"
                | "--production"
                | "&&"
                | ";"
                | "||"
                | "|"
                | "./app"
                | "./run"
                | "./start.sh"
                | "./app.sh"
        ) && shown.len() < 24
        {
            shown.push(word);
        } else {
            hidden = true;
            if shown.last() != Some(&"…") && shown.len() < 24 {
                shown.push("…");
            }
        }
    }
    match (shown.as_slice(), hidden) {
        ([], _) => "без команды".into(),
        (["…"], _) => "собственная команда, содержимое скрыто".into(),
        (_, true) => format!("{} (часть аргументов скрыта)", shown.join(" ")),
        _ => shown.join(" "),
    }
}

fn build_description(bytes: &[u8]) -> String {
    let mut actions = Vec::new();
    for line in String::from_utf8_lossy(bytes).lines() {
        let Some((kind, body)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let kind = kind.to_ascii_uppercase();
        if matches!(kind.as_str(), "RUN" | "CMD" | "ENTRYPOINT") {
            let data = serde_json::from_str(body).unwrap_or_else(|_| json!(body));
            actions.push(format!("{kind} {}", command(&data)));
        }
        if actions.len() == 8 {
            actions.push("…".into());
            break;
        }
    }
    if actions.is_empty() {
        "Dockerfile".into()
    } else {
        format!("Dockerfile · {}", actions.join(" · "))
    }
}

// The typed key is independent of the compatibility label and rendered value.
// The second value is used only for local equality checks. Never expose it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Field {
    Addresses,
    Variable,
    Port,
    Directory,
    Rotation,
    Restart,
    Build,
    Start,
    Image,
    Services,
    Primary,
    ComposeLogs,
    Context,
    Entrypoint,
    Healthcheck,
    Volumes,
}
type Key = (Field, String);
type Fields = BTreeMap<Key, (String, String)>;

impl Field {
    fn on(self, target: &str) -> Key {
        (self, target.to_owned())
    }
    fn effect(self) -> &'static str {
        match self {
            Self::Volumes => "storage",
            Self::Variable => "variable",
            Self::Addresses | Self::Port => "address",
            Self::Image => "image",
            Self::Start | Self::Entrypoint | Self::Build => "command",
            _ => "configuration",
        }
    }
    fn label(self, target: &str) -> String {
        let title = match self {
            Self::Addresses => "Адреса",
            Self::Variable => "Переменная",
            Self::Port => "Порт приложения",
            Self::Directory => "Папка",
            Self::Rotation => "Ротация логов Docker",
            Self::Restart => "Перезапуск",
            Self::Build => "Сборка",
            Self::Start => "Запуск",
            Self::Image => "Образ",
            Self::Services => "Сервисы",
            Self::Primary => "Основной сервис",
            Self::ComposeLogs => "Логи Compose",
            Self::Context => "Контекст",
            Self::Entrypoint => "Точка входа",
            Self::Healthcheck => "Проверка",
            Self::Volumes => "Тома",
        };
        if target.is_empty() {
            title.to_owned()
        } else {
            format!("{title} · {target}")
        }
    }
}

fn add(fields: &mut Fields, key: Key, value: String) {
    fields.insert(key, (value.clone(), value));
}

fn compose_restart(fields: &mut Fields, name: &str, raw: &Value, env: &str) -> Result<()> {
    let title = Field::Restart.on(name);
    match raw.as_str() {
        Some(policy @ ("always" | "on-failure" | "unless-stopped" | "no")) => {
            add(fields, title, policy.into())
        }
        Some(policy)
            if policy
                .strip_prefix("on-failure:")
                .is_some_and(|n| n.parse::<u32>().is_ok()) =>
        {
            add(fields, title, policy.into())
        }
        _ if raw.is_null() => add(fields, title, "no".into()),
        Some(policy) if policy.contains('$') => {
            // Compose resolves this expression later with --env-file. Compare
            // only its inputs, including nested defaults, without publishing
            // the variable names, their values or the comparison digest.
            let names = policy
                .split('$')
                .skip(1)
                .map(|rest| {
                    let part = rest.strip_prefix('{').unwrap_or(rest);
                    part.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .next()
                        .unwrap_or("")
                })
                .collect::<BTreeSet<_>>();
            let inputs = env
                .lines()
                .filter(|line| {
                    line.split_once('=')
                        .is_some_and(|(key, _)| names.contains(key))
                })
                .collect::<Vec<_>>();
            fields.insert(
                title,
                (
                    "Зависит от переменных Compose, значения скрыты".into(),
                    digest(serde_json::to_vec(&(policy, inputs))?),
                ),
            );
        }
        _ => {
            // Do not copy expressions or arbitrary YAML values to approvals.
            fields.insert(
                title,
                ("По настройкам Compose".into(), digest(raw.to_string())),
            );
        }
    }
    Ok(())
}

fn addresses(cfg: &Config) -> String {
    let mut lines = cfg
        .domains
        .iter()
        .map(|name| format!("https://{name}"))
        .collect::<Vec<_>>();
    if cfg.redirect_aliases
        && let Some(main) = cfg.domains.first()
    {
        lines.push(format!("перенаправление на {main}"));
    }
    if cfg.publish > 0 && !cfg.direct_public {
        lines.push(format!("HTTP на IP сервера:{} → {}", cfg.publish, cfg.port));
    }
    if cfg.method == Method::Systemd && cfg.port > 0 {
        lines.push(format!(
            "{}:{}",
            if cfg.direct_public {
                "0.0.0.0"
            } else {
                "localhost"
            },
            cfg.port
        ));
    } else {
        lines.extend(cfg.mappings().into_iter().map(|binding| {
            if let Some((host, target)) = binding.rsplit_once(':') {
                format!("{host} → {target}")
            } else {
                binding
            }
        }));
    }
    for path in &cfg.paths {
        lines.push(format!("{} → {}:{}", path.prefix, path.service, path.port));
    }
    if lines.is_empty() {
        if cfg.port > 0 {
            format!("Внутренняя сеть · порт {}", cfg.port)
        } else {
            "Без публикации".into()
        }
    } else {
        lines.join(" · ")
    }
}

fn mount(value: &Value) -> &str {
    value
        .as_str()
        .filter(|s| {
            !s.starts_with('/')
                && s.len() <= 512
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/+".contains(&b))
        })
        .unwrap_or("путь скрыт")
}

fn file_field(
    fields: &mut Fields,
    key: Key,
    base: Option<&Path>,
    path: &str,
    receipt: Option<&String>,
) -> Result<String> {
    let (rendered, checked) = if let Some(dir) = base {
        let input = build_input(dir, path)?;
        (build_description(&input.recipe), input.stamp)
    } else {
        (
            "сохранённая сборка".into(),
            receipt.cloned().unwrap_or_default(),
        )
    };
    fields.insert(
        key,
        (format!("{path} · {rendered}"), format!("{path}:{checked}")),
    );
    Ok(checked)
}

fn fields(
    cfg: &Config,
    source: Option<&[u8]>,
    base: Option<&Path>,
    runtime: Option<&Runtime>,
) -> Result<(Fields, BTreeMap<String, String>)> {
    let mut fields = Fields::new();
    let mut builds = BTreeMap::new();
    add(&mut fields, Field::Addresses.on(""), addresses(cfg));
    for (key, value) in &cfg.env {
        fields.insert(Field::Variable.on(key), ("задана".into(), digest(value)));
    }
    if cfg.port != 0 {
        add(&mut fields, Field::Port.on(""), cfg.port.to_string());
    }
    if !cfg.directory.is_empty() {
        add(&mut fields, Field::Directory.on(""), cfg.directory.clone());
    }
    if let Some(rotation) = cfg.log_rotation {
        add(&mut fields, Field::Rotation.on(""), rotation.summary());
    }
    if cfg.method != Method::Compose {
        if cfg.method == Method::Docker {
            add(
                &mut fields,
                Field::Restart.on(""),
                crate::containers::docker_restart(&cfg.restart).into(),
            );
        }
        if cfg.method == Method::Docker && !cfg.repo.is_empty() {
            let stamp = file_field(
                &mut fields,
                Field::Build.on(""),
                base,
                dockerfile(cfg),
                runtime.and_then(|r| r.build_inputs.get("Dockerfile")),
            )?;
            builds.insert("Dockerfile".into(), stamp);
        } else if cfg.method == Method::Systemd && !cfg.build.trim().is_empty() {
            fields.insert(
                Field::Build.on(""),
                (command(&json!(cfg.build)), digest(&cfg.build)),
            );
        }
        if !cfg.start.trim().is_empty() {
            fields.insert(
                Field::Start.on(""),
                (command(&json!(cfg.start)), digest(&cfg.start)),
            );
        } else {
            add(
                &mut fields,
                Field::Start.on(""),
                if cfg.method == Method::Systemd {
                    format!("файл {}", cfg.source)
                } else {
                    "команда образа".into()
                },
            );
        }
        if cfg.method == Method::Docker && cfg.repo.is_empty() {
            add(&mut fields, Field::Image.on(""), cfg.source.clone());
        }
    } else if let Some(bytes) = source {
        let plan = crate::compose::plan(bytes, cfg, "preview")?;
        let services = plan.model["services"]
            .as_object()
            .context("Нет сервисов Compose")?;
        add(
            &mut fields,
            Field::Services.on(""),
            services.keys().cloned().collect::<Vec<_>>().join(", "),
        );
        add(&mut fields, Field::Primary.on(""), plan.selected.clone());
        let env = cfg.env_text();
        for (name, service) in services {
            compose_restart(&mut fields, name, &service["restart"], &env)?;
            if plan.declared_logs.contains(name) {
                use crate::util::field;
                let v = &service["logging"];
                let options = &v["options"];
                add(
                    &mut fields,
                    Field::ComposeLogs.on(name),
                    format!(
                        "{} · {} × {} · сжатие {}",
                        field(v, "driver"),
                        field(options, "max-size"),
                        field(options, "max-file"),
                        match field(options, "compress") {
                            "true" => "включено",
                            "false" => "выключено",
                            _ => "по умолчанию",
                        }
                    ),
                );
            }
            if let Some((context, path)) = service_build(&plan, service) {
                let folder = base
                    .map(|dir| inside(&compose_folder(dir, cfg)?, context))
                    .transpose()?;
                let stamp = file_field(
                    &mut fields,
                    Field::Build.on(name),
                    folder.as_deref(),
                    path,
                    runtime.and_then(|r| r.build_inputs.get(name)),
                )?;
                builds.insert(name.clone(), stamp);
                add(&mut fields, Field::Context.on(name), context.into());
            } else if let Some(image) = service["image"].as_str() {
                add(&mut fields, Field::Image.on(name), image.into());
            }
            for (field, raw) in [
                (Field::Start, &service["command"]),
                (Field::Entrypoint, &service["entrypoint"]),
                (Field::Healthcheck, &service["healthcheck"]["test"]),
            ] {
                if !raw.is_null() {
                    fields.insert(field.on(name), (command(raw), digest(raw.to_string())));
                }
            }
            // Compare the values privately. A user-supplied key must itself
            // be a variable name, never a free-form expression.
            let mut variable = |key: &str, value: &str| {
                if !key.is_empty()
                    && key.len() <= 128
                    && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    fields.insert(
                        (Field::Variable, format!("{name} · {key}")),
                        ("задана".into(), digest(value)),
                    );
                }
            };
            if let Some(map) = service["environment"].as_object() {
                for (key, value) in map {
                    variable(key, &value.to_string());
                }
            }
            if let Some(entries) = service["environment"].as_array() {
                for entry in entries.iter().filter_map(Value::as_str) {
                    let (key, value) = entry.split_once('=').unwrap_or((entry, ""));
                    variable(key, value);
                }
            }
            if let Some(mounts) = service["volumes"].as_array().filter(|v| !v.is_empty()) {
                let mut sources = mounts.iter().map(Value::to_string).collect::<Vec<_>>();
                sources.sort_unstable();
                let mut mounts = mounts.iter().map(mount).collect::<Vec<_>>();
                mounts.sort_unstable();
                fields.insert(
                    Field::Volumes.on(name),
                    (mounts.join(", "), digest(serde_json::to_vec(&sources)?)),
                );
            }
        }
    }
    Ok((fields, builds))
}

pub(super) fn attach(
    reply: &mut Value,
    root: &Path,
    cfg: &Config,
    source: Option<&[u8]>,
    base: Option<&Path>,
) -> Result<()> {
    let Review {
        summary: mut review,
        build: hash,
        plan,
        visible,
    } = describe(root, cfg, source, base)?;
    reply["deployment_fields"] = json!(visible);
    if !plan.is_null() {
        reply["launch_plan"] = plan;
    }
    if let Some(bytes) = source
        && cfg.method == Method::Compose
        && cfg.template.is_empty()
        && state_dir(root, &cfg.id())
            .join("active.json")
            .try_exists()?
    {
        let current = active(root, &cfg.id())?;
        let proposed = Deployment {
            config: cfg.clone(),
            runtime: Runtime {
                revision: reply["revision"].as_str().unwrap_or("").into(),
                ..Default::default()
            },
        };
        let model = crate::compose::plan(bytes, cfg, "preview")?;
        let keep = crate::versions::retained_compose(root, &current, &proposed, bytes, &model)?;
        let mut resolve = Vec::new();
        for (name, row) in model.model["services"]
            .as_object()
            .context("Нет сервисов Compose")?
        {
            if keep.contains_key(name) || service_build(&model, row).is_some() {
                continue;
            }
            if matches!(model.pull.get(name), Some(crate::compose::Pull::Always)) {
                resolve.push(format!("{name} (обновлять всегда)"));
            } else {
                resolve.push(name.to_owned());
            }
        }
        if !resolve.is_empty() {
            let reason =
                if !cfg.repo.is_empty() && proposed.runtime.revision != current.runtime.revision {
                    "Новый коммит Git. "
                } else {
                    ""
                };
            review["Образы Compose"] = json!(format!(
                "{reason}Для {} образ будет выбран заново по правилам Compose. Версия может измениться",
                resolve.join(", ")
            ));
        }
    }
    reply["deployment_review"] = review;
    reply["build_review"] = json!(hash);
    Ok(())
}

pub(super) struct Review {
    pub(super) summary: Value,
    build: Option<String>,
    plan: Value,
    visible: BTreeSet<Field>,
}

pub(super) fn describe(
    root: &Path,
    cfg: &Config,
    source: Option<&[u8]>,
    base: Option<&Path>,
) -> Result<Review> {
    let (next, builds) = fields(cfg, source, base, None)?;
    let previous = if state_dir(root, &cfg.id())
        .join("active.json")
        .try_exists()?
    {
        Some(active(root, &cfg.id())?)
    } else {
        None
    };
    let mut result = json!({});
    let mut before = Fields::new();
    let mut unknown = false;
    let mut visible = BTreeSet::new();
    if let Some(old) = &previous {
        let bytes = (old.config.method == Method::Compose)
            .then(|| frozen_compose(root, old))
            .transpose();
        match bytes
            .and_then(|prior| fields(&old.config, prior.as_deref(), None, Some(&old.runtime)))
        {
            Ok((fields, _)) => before = fields,
            Err(_) => {
                unknown = true;
                result["Проверка"] =
                    json!("Нет сохранённого описания. Сверьте все параметры запуска")
            }
        }
    }
    let mut items = Vec::new();
    let mut changed_storage = false;
    for key in before.keys().chain(next.keys()).collect::<BTreeSet<_>>() {
        let value = match (before.get(key), next.get(key)) {
            (Some((_, a)), Some((_, b))) if a == b => continue,
            (Some((a, _)), Some((b, _))) if a == b => format!("{b} · параметры изменились"),
            (Some((a, _)), Some((b, _))) => format!("{a} → {b}"),
            (Some((a, _)), None) => format!("{a} → убрано"),
            (None, Some((b, _))) => b.clone(),
            (None, None) => continue,
        };
        let (kind, target) = key;
        let label = kind.label(target);
        if previous.is_some() {
            let left = before.get(key).map(|p| p.0.as_str());
            let right = next.get(key).map(|p| p.0.as_str());
            changed_storage |= *kind == Field::Volumes;
            let effect = kind.effect();
            let action = match (left, right) {
                (Some(_), None) => "removed",
                (None, Some(_)) => "added",
                _ => "changed",
            };
            items.push(
                json!({"field":label,"field_id":kind,"before":left,"after":right,"effect":effect,"change":action}),
            );
        }
        if *kind != Field::Variable {
            visible.insert(*kind);
            result[label] = json!(value);
        } else if previous.is_some() {
            result["Переменные"] = json!("Значения изменятся, содержимое скрыто");
        }
    }
    if let Some(old) = &previous
        && old.config.env != cfg.env
    {
        result["Переменные"] = json!("Значения изменятся, содержимое скрыто");
    }
    if result.as_object().is_some_and(|obj| obj.is_empty()) {
        result["Настройки запуска"] = json!("Команды, тома и адреса без изменений");
    }
    let plan = if let Some(old) = previous {
        let storage = if unknown {
            "unknown"
        } else if changed_storage {
            "changed"
        } else {
            "same"
        };
        json!({"instance":cfg.id(),"items":items,"storage":storage,"blocked":unknown||changed_storage,
            "downtime":old.runtime.running,"targets":old.runtime.targets,"current":old.runtime.revision})
    } else {
        Value::Null
    };
    ensure!(
        serde_json::to_vec(&result)?.len() <= 64 * 1024
            && serde_json::to_vec(&plan)?.len() <= 128 * 1024,
        "Слишком много изменений для согласования. Разделите обновление"
    );
    Ok(Review {
        summary: result,
        build: if base.is_some() {
            build_hash(&builds)?
        } else {
            None
        },
        plan,
        visible,
    })
}

#[cfg(test)]
#[path = "../tests/cases/deploy_review.rs"]
mod tests;
