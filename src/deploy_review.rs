//! Make deployment changes reviewable without copying environment values,
//! shell literals or the original Compose file into a durable receipt.
use super::*;
use crate::language::{Msg, Text};

#[path = "deploy_labels.rs"]
pub(crate) mod labels;
use labels::Line;
use std::collections::{BTreeMap, BTreeSet};

const REVIEW: crate::language::Msg = crate::language::Msg("server.deploy.review");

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
    ensure!(
        bytes.len() <= 256 * 1024,
        crate::language::Msg("server.deploy.build_size")
    );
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
            crate::language::Msg("server.deploy.build_changed")
        );
        if local && !files.builds.is_empty() {
            ensure!(
                preview.is_some() && preview == files.compose.as_deref(),
                crate::language::Msg("server.deploy.confirm_build")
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
        .ok_or(crate::language::Msg("server.deploy.compose_directory"))?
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
                .ok_or(crate::language::Msg("server.ops.compose_services"))?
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
            crate::language::Msg("server.deploy.dockerfile")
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
                crate::language::Msg("server.deploy.previous_images")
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
        let source = bytes.context(crate::language::Msg("server.deploy.original_compose"))?;
        !frozen_compose(root, old).is_ok_and(|saved| saved == source)
    };
    if !changed {
        return Ok(None);
    }
    let report = describe(root, &old.config, bytes, base).unwrap_or_else(|_| {
        let mut summary = json!({});
        let mut labels = json!({});
        note(
            &mut summary,
            &mut labels,
            Msg("server.launch.review"),
            Msg("server.launch.verify_file"),
        );
        Review {
            summary,
            labels,
            build: None,
            plan: json!({"blocked":true,"storage":"unknown","items":[]}),
            visible: BTreeSet::new(),
        }
    });
    let message = Msg("server.compose.settings");
    Ok(Some(json!({"kind":"settings", "available":false,
        "message":message.english(),"labels":{"message":message.presentation()},
        "deployment_review":report.summary,"deployment_labels":report.labels,
        "deployment_fields":report.visible,"launch_plan":report.plan})))
}

// Only known program and task names are safe to display. In particular,
// shell assignment values, arbitrary arguments, URLs, expansions and quoted
// scripts must never be copied into an inbox record.
pub(crate) fn command(raw: &Value) -> Line {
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
        ([], _) => Msg("server.launch.no_command").into(),
        (["…"], _) => Msg("server.launch.hidden").into(),
        (_, true) => Line::new(Text {
            key: "server.launch.partial",
            args: json!({"command":shown.join(" ")}),
        }),
        _ => shown.join(" ").into(),
    }
}

fn build_description(bytes: &[u8]) -> Line {
    let mut actions = Vec::new();
    for line in String::from_utf8_lossy(bytes).lines() {
        let Some((kind, body)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let kind = kind.to_ascii_uppercase();
        if matches!(kind.as_str(), "RUN" | "CMD" | "ENTRYPOINT") {
            let data = serde_json::from_str(body).unwrap_or_else(|_| json!(body));
            actions.push(Line::join([kind.into(), command(&data)], " "));
        }
        if actions.len() == 8 {
            actions.push("…".into());
            break;
        }
    }
    if actions.is_empty() {
        "Dockerfile".into()
    } else {
        Line::join(std::iter::once("Dockerfile".into()).chain(actions), " · ")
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
type Fields = BTreeMap<Key, (Line, String)>;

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
    fn label(self, target: &str) -> Line {
        let title: Line = Msg(match self {
            Self::Addresses => "server.launch.addresses",
            Self::Variable => "server.launch.variable",
            Self::Port => "server.launch.port",
            Self::Directory => "server.launch.directory",
            Self::Rotation => "server.launch.rotation",
            Self::Restart => "server.launch.restart",
            Self::Build => "server.launch.build",
            Self::Start => "server.launch.start",
            Self::Image => "server.launch.image",
            Self::Services => "server.launch.services",
            Self::Primary => "server.launch.primary",
            Self::ComposeLogs => "server.launch.compose_logs",
            Self::Context => "server.launch.context",
            Self::Entrypoint => "server.launch.entrypoint",
            Self::Healthcheck => "server.launch.healthcheck",
            Self::Volumes => "server.launch.volumes",
        })
        .into();
        if target.is_empty() {
            title
        } else {
            Line::join([title, target.into()], " · ")
        }
    }
}

fn note(summary: &mut Value, labels: &mut Value, name: Msg, body: impl Into<Line>) {
    let title: Line = name.into();
    let value = body.into();
    let id = &title.source;
    summary[id] = json!(value.source);
    title.save(&mut labels[id], "name");
    value.save(&mut labels[id], "value");
}

fn add(fields: &mut Fields, key: Key, value: impl Into<Line>) {
    let value = value.into();
    let checked = value.source.clone();
    fields.insert(key, (value, checked));
}

fn compose_restart(fields: &mut Fields, name: &str, raw: &Value, env: &str) -> Result<()> {
    let title = Field::Restart.on(name);
    match raw.as_str() {
        Some(policy @ ("always" | "on-failure" | "unless-stopped" | "no")) => {
            add(fields, title, policy)
        }
        Some(policy)
            if policy
                .strip_prefix("on-failure:")
                .is_some_and(|n| n.parse::<u32>().is_ok()) =>
        {
            add(fields, title, policy)
        }
        _ if raw.is_null() => add(fields, title, "no"),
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
                    Msg("server.launch.compose_variables").into(),
                    digest(serde_json::to_vec(&(policy, inputs))?),
                ),
            );
        }
        _ => {
            // Do not copy expressions or arbitrary YAML values to approvals.
            fields.insert(
                title,
                (
                    Msg("server.launch.compose_settings").into(),
                    digest(raw.to_string()),
                ),
            );
        }
    }
    Ok(())
}

fn addresses(cfg: &Config) -> Line {
    let mut lines = cfg
        .domains
        .iter()
        .map(|name| Line::from(format!("https://{name}")))
        .collect::<Vec<_>>();
    if cfg.redirect_aliases
        && let Some(main) = cfg.domains.first()
    {
        lines.push(Line::new(Text {
            key: "server.launch.redirect",
            args: json!({"domain":main}),
        }));
    }
    if cfg.publish > 0 && !cfg.direct_public {
        lines.push(Line::new(Text {
            key: "server.launch.http",
            args: json!({"host":cfg.publish.to_string(),"port":cfg.port.to_string()}),
        }));
    }
    if cfg.method == Method::Systemd && cfg.port > 0 {
        lines.push(
            format!(
                "{}:{}",
                if cfg.direct_public {
                    "0.0.0.0"
                } else {
                    "localhost"
                },
                cfg.port
            )
            .into(),
        );
    } else {
        lines.extend(cfg.mappings().into_iter().map(|binding| {
            if let Some((host, target)) = binding.rsplit_once(':') {
                format!("{host} → {target}").into()
            } else {
                Line::from(binding)
            }
        }));
    }
    for path in &cfg.paths {
        lines.push(format!("{} → {}:{}", path.prefix, path.service, path.port).into());
    }
    if !lines.is_empty() {
        Line::join(lines, " · ")
    } else if cfg.port > 0 {
        Line::new(Text {
            key: "server.launch.internal",
            args: json!({"port":cfg.port.to_string()}),
        })
    } else {
        Msg("server.launch.private").into()
    }
}

fn mount(value: &Value) -> Line {
    value
        .as_str()
        .filter(|s| {
            !s.starts_with('/')
                && s.len() <= 512
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:/+".contains(&b))
        })
        .map_or_else(|| Msg("server.launch.mount_hidden").into(), Line::from)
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
            Msg("server.launch.saved").into(),
            receipt.cloned().unwrap_or_default(),
        )
    };
    fields.insert(
        key,
        (
            Line::join([path.into(), rendered], " · "),
            format!("{path}:{checked}"),
        ),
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
        fields.insert(
            Field::Variable.on(key),
            (Msg("server.launch.set").into(), digest(value)),
        );
    }
    if cfg.port != 0 {
        add(&mut fields, Field::Port.on(""), cfg.port.to_string());
    }
    if !cfg.directory.is_empty() {
        add(&mut fields, Field::Directory.on(""), cfg.directory.clone());
    }
    if let Some(rotation) = cfg.log_rotation {
        let line = Line::new(Text {
            key: "server.launch.log_rotation",
            args: json!({"size":rotation.size_mib.to_string(),"files":rotation.files.to_string()}),
        });
        debug_assert_eq!(line.source, rotation.summary());
        add(&mut fields, Field::Rotation.on(""), line);
    }
    if cfg.method != Method::Compose {
        if cfg.method == Method::Docker {
            add(
                &mut fields,
                Field::Restart.on(""),
                crate::containers::docker_restart(&cfg.restart),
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
                    Line::new(Text {
                        key: "server.launch.file",
                        args: json!({"path":cfg.source}),
                    })
                } else {
                    Line::from(Msg("server.launch.image_command"))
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
            .ok_or(crate::language::Msg("server.ops.compose_services"))?;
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
                    Line::join(
                        [
                            format!(
                                "{} · {} × {}",
                                field(v, "driver"),
                                field(options, "max-size"),
                                field(options, "max-file")
                            )
                            .into(),
                            Msg(match field(options, "compress") {
                                "true" => "server.launch.compress_on",
                                "false" => "server.launch.compress_off",
                                _ => "server.launch.compress_default",
                            })
                            .into(),
                        ],
                        " · ",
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
                add(&mut fields, Field::Context.on(name), context);
            } else if let Some(image) = service["image"].as_str() {
                add(&mut fields, Field::Image.on(name), image);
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
                        (Msg("server.launch.set").into(), digest(value)),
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
                mounts.sort_unstable_by(|a, b| a.source.cmp(&b.source));
                fields.insert(
                    Field::Volumes.on(name),
                    (
                        Line::join(mounts, ", "),
                        digest(serde_json::to_vec(&sources)?),
                    ),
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
        mut labels,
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
            .ok_or(crate::language::Msg("server.ops.compose_services"))?
        {
            if keep.contains_key(name) || service_build(&model, row).is_some() {
                continue;
            }
            if matches!(model.pull.get(name), Some(crate::compose::Pull::Always)) {
                resolve.push(format!("{name} (pull_policy: always)"));
            } else {
                resolve.push(name.to_owned());
            }
        }
        if !resolve.is_empty() {
            let key =
                if !cfg.repo.is_empty() && proposed.runtime.revision != current.runtime.revision {
                    "server.launch.resolve_new"
                } else {
                    "server.launch.resolve"
                };
            note(
                &mut review,
                &mut labels,
                Msg("server.launch.images"),
                Line::new(Text {
                    key,
                    args: json!({"services":resolve.join(", ")}),
                }),
            );
        }
    }
    reply["deployment_labels"] = labels;
    reply["deployment_review"] = review;
    reply["build_review"] = json!(hash);
    Ok(())
}

pub(super) struct Review {
    pub(super) summary: Value,
    labels: Value,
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
    let mut labels = json!({});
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
                note(
                    &mut result,
                    &mut labels,
                    Msg("server.launch.review"),
                    Msg("server.launch.no_record"),
                );
            }
        }
    }
    let mut items = Vec::new();
    let mut changed_storage = false;
    for key in before.keys().chain(next.keys()).collect::<BTreeSet<_>>() {
        let value = match (before.get(key), next.get(key)) {
            (Some((_, a)), Some((_, b))) if a == b => continue,
            (Some((a, _)), Some((b, _))) if a.source == b.source => {
                Line::join([b.clone(), Msg("server.launch.changed").into()], " · ")
            }
            (Some((a, _)), Some((b, _))) => Line::join([a.clone(), b.clone()], " → "),
            (Some((a, _)), None) => {
                Line::join([a.clone(), Msg("server.launch.removed").into()], " → ")
            }
            (None, Some((b, _))) => b.clone(),
            (None, None) => continue,
        };
        let (kind, target) = key;
        let label = kind.label(target);
        let name = &label.source;
        if previous.is_some() {
            let left = before.get(key).map(|p| &p.0);
            let right = next.get(key).map(|p| &p.0);
            changed_storage |= *kind == Field::Volumes;
            let effect = kind.effect();
            let action = match (left, right) {
                (Some(_), None) => "removed",
                (None, Some(_)) => "added",
                _ => "changed",
            };
            items.push(
                json!({"field":name,"field_id":kind,"before":left.map(|l|&l.source),
                    "after":right.map(|l|&l.source),"effect":effect,"change":action}),
            );
            if *kind == Field::Variable {
                // Variables only have a title in the existing-instance plan.
                // Keep their contents and private comparison out of all labels.
                label.save(&mut labels[name], "name");
            } else {
                for (field, part) in [("before", left), ("after", right)] {
                    if let Some(line) = part {
                        line.save(&mut labels[name], field);
                    }
                }
            }
        }
        if *kind != Field::Variable {
            visible.insert(*kind);
            result[name] = json!(value.source);
            label.save(&mut labels[name], "name");
            value.save(&mut labels[name], "value");
        } else if previous.is_some() {
            note(
                &mut result,
                &mut labels,
                Msg("server.launch.variables"),
                Msg("server.launch.values"),
            );
        }
    }
    if let Some(old) = &previous
        && old.config.env != cfg.env
    {
        note(
            &mut result,
            &mut labels,
            Msg("server.launch.variables"),
            Msg("server.launch.values"),
        );
    }
    if result.as_object().is_some_and(|obj| obj.is_empty()) {
        note(
            &mut result,
            &mut labels,
            Msg("server.launch.launch_settings"),
            Msg("server.launch.same"),
        );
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
        crate::language::Msg("server.deploy.review_limit")
    );
    Ok(Review {
        summary: result,
        labels,
        build: if base.is_some() {
            build_hash(&builds)?
        } else {
            None
        },
        plan,
        visible,
    })
}

// Project only data that has already passed the caller's access checks.
// Preserve the original summary and launch plan for older API consumers.
pub(crate) fn present(action: &str, reply: &mut Value) {
    fn explanation(row: &mut Value, field: &str, namespace: &str) {
        let label = row
            .get_mut("labels")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.remove(field));
        let Some(source) = row[field].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let message = label
            .as_ref()
            .and_then(Text::from_server)
            .filter(|t| {
                t.key.starts_with(namespace) && t.args == json!({}) && t.english() == source
            })
            .unwrap_or_else(|| Text::original(source));
        row[field] = json!(message.to_string());
        if !row["labels"].is_object() {
            row["labels"] = json!({});
        }
        row["labels"][field] = json!(message);
    }
    match action {
        "package-requirements" => {
            explanation(reply, "reason", "server.prerequisite.");
            if let Some(tools) = reply.get_mut("tools").and_then(Value::as_array_mut) {
                for tool in tools {
                    explanation(tool, "reason", "server.prerequisite.");
                }
            }
        }
        "detect" => {
            if let Some(files) = reply.get_mut("compose").and_then(Value::as_object_mut) {
                for hint in files.values_mut() {
                    explanation(hint, "issue", "server.compose.");
                }
            }
        }
        "preview" | "project-version" => {
            if action == "project-version" && reply["kind"] == "settings" {
                explanation(reply, "message", "server.compose.");
            }
            if let Some(hint) = reply.get_mut("compose") {
                explanation(hint, "issue", "server.compose.");
            }
            if let Some(changes) = reply.get_mut("changes").and_then(Value::as_array_mut) {
                for change in changes {
                    let Some(fields) = change.as_object_mut() else {
                        continue;
                    };
                    let Some(proposed) = fields.remove("hidden_ports") else {
                        continue;
                    };
                    if let Some(indices) = proposed.as_array()
                        && let Some(ports) = fields
                            .get_mut("removed_ports")
                            .and_then(Value::as_array_mut)
                    {
                        let marker = Msg("server.compose.hidden");
                        let source = Line::from(marker).source;
                        let mut valid = BTreeSet::new();
                        for index in indices.iter().filter_map(Value::as_u64) {
                            if let Some(value) = ports.get_mut(index as usize)
                                && value == &source
                            {
                                *value = json!(marker);
                                valid.insert(index);
                            }
                        }
                        if !valid.is_empty() {
                            fields.insert("hidden_ports".into(), json!(valid));
                        }
                    }
                }
            }
            labels::present(reply);
        }
        "compose-review" | "compose-plan" => {
            let Some(report) = reply.get_mut("review") else {
                return;
            };
            for list in ["members", "issues"] {
                for member in report
                    .get_mut(list)
                    .and_then(Value::as_array_mut)
                    .into_iter()
                    .flatten()
                {
                    let Some(row) = member.as_object_mut() else {
                        continue;
                    };
                    row.remove("display");
                    let Some(labels) = row.remove("display_labels") else {
                        continue;
                    };
                    let mut view = json!({});
                    for key in [
                        "name",
                        "image",
                        "command",
                        "entrypoint",
                        "ports",
                        "mounts",
                        "networks",
                        "current",
                        "proposed",
                    ] {
                        let Some(value) = row.get(key) else {
                            continue;
                        };
                        let source = if let Some(values) = value.as_array() {
                            let Some(list) =
                                values.iter().map(Value::as_str).collect::<Option<Vec<_>>>()
                            else {
                                continue;
                            };
                            list.join(", ")
                        } else if let Some(value) = value.as_str() {
                            value.to_owned()
                        } else {
                            continue;
                        };
                        if let Some(line) = Line::checked(&source, &labels[key]) {
                            line.display(&mut view, key);
                        }
                    }
                    if view.as_object().is_some_and(|o| !o.is_empty()) {
                        row.insert("display".into(), view);
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "../tests/cases/deploy_review.rs"]
mod tests;
