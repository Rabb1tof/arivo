use crate::{
    broker::{output, program},
    compose::Pull,
    deploy::{Deployment, Method},
    runtime::{compose_path, compose_source, control_dir, inside, read_limited, working_dir},
    util::{docker_name, ident, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tokio::process::Command;

#[path = "container_logs.rs"]
pub(crate) mod logs;
#[path = "containers_recovery.rs"]
pub(crate) mod recovery;

pub(crate) fn docker() -> Command {
    #[cfg(test)]
    if let Ok(cmd) = crate::runtime::lifecycle_tests::SANDBOX.try_with(|dir| {
        let mut cmd = program("/bin/sh");
        cmd.arg(dir.join("docker.sh")).env("FIXTURE", dir);
        cmd
    }) {
        return cmd;
    }
    program("/usr/bin/docker")
}
async fn command(cmd: &mut Command, secs: u64) -> Result<String> {
    Ok(
        String::from_utf8(output(cmd, secs, 4 * 1024 * 1024).await?)?
            .trim()
            .to_owned(),
    )
}
fn checked_dockerfile(
    root: &Path,
    dir: &Path,
    file: &str,
    expected: &str,
) -> Result<tempfile::TempDir> {
    let input = crate::runtime::deploy_review::build_input(dir, file)?;
    ensure!(
        expected == input.stamp,
        crate::language::Msg("server.ops.dockerfile_changed")
    );
    // The checkout is writable by the workload account. Hand the builder
    // the exact checked Dockerfile, outside the mutable context. Preserve a
    // file-specific Docker ignore file, when present.
    let safe = tempfile::Builder::new()
        .prefix("checked-build-")
        .tempdir_in(root)?;
    write_atomic(&safe.path().join("Dockerfile"), input.recipe, 0o600)?;
    write_atomic(
        &safe.path().join("Dockerfile.dockerignore"),
        input.ignore.unwrap_or_default(),
        0o600,
    )?;
    Ok(safe)
}

async fn build(
    dir: &Path,
    file: &str,
    name: &str,
    root: &Path,
    cfg: &crate::deploy::Config,
    expected: Option<&String>,
) -> Result<()> {
    let checked = if cfg.template.is_empty() {
        Some(checked_dockerfile(
            root,
            dir,
            file,
            expected.ok_or(crate::language::Msg("server.ops.dockerfile_check"))?,
        )?)
    } else {
        None
    };
    let dockerfile = if let Some(snapshot) = &checked {
        snapshot.path().join("Dockerfile")
    } else {
        inside(dir, file)?
    };
    ensure!(
        dockerfile.is_file() && dir.is_dir(),
        crate::language::Msg("server.ops.dockerfile_missing")
    );
    let mut cmd = docker();
    cmd.args([
        "build",
        "--label",
        "io.arivo.managed=true",
        "--network",
        "default",
        "--tag",
        name,
        "-f",
    ])
    .arg(&dockerfile)
    .arg(dir);
    cmd.env("BUILDKIT_PROGRESS", "plain");
    let auth = crate::connections::registry::Auth::from_config(root, cfg)?;
    if auth.enabled() {
        for base in crate::connections::registry::bases(&read_limited(&dockerfile, 256 * 1024)?) {
            crate::connections::registry::verify_private(&auth, cfg, &base, "Dockerfile · FROM")
                .await?;
        }
    }
    auth.apply(&mut cmd);
    crate::broker::download::build(cmd, root, cfg).await
}
async fn pinned(
    image: &str,
    policy: Pull,
    auth: &crate::connections::registry::Auth,
) -> Result<String> {
    let lookup = || async {
        command(
            docker().args(["image", "inspect", "--format", "{{.Id}}", image]),
            15,
        )
        .await
    };
    let present = if policy == Pull::Always {
        None
    } else {
        lookup().await.ok()
    };
    let id = match present {
        Some(id) => id,
        None => {
            ensure!(
                policy != Pull::Never,
                crate::language::Msg("server.ops.pull_policy")
            );
            auth.pull(image, 300)
                .await
                .map_err(|error| anyhow::anyhow!(crate::language::Text{key:"server.detail.pull",args:serde_json::json!({"image": image.to_string(),"error": crate::problem::detail(&error)})}))?;
            lookup().await?
        }
    };
    ensure!(
        id.starts_with("sha256:") && id.len() == 71,
        crate::language::Msg("server.ops.image_check")
    );
    Ok(id)
}

// Older clients install the catalog tag with the recipe's normal pull policy.
// Validate the full release, including database mounts, by local ID
// before tagging any service.
pub(crate) async fn catalog_group(
    cfg: &crate::deploy::Config,
    plan: &crate::compose::Plan,
    auth: &crate::connections::registry::Auth,
) -> Result<crate::versions::Reviewed> {
    crate::template_tags::check_group(&cfg.template, &plan.model)?;
    let mut pins = Vec::new();
    for (name, spec) in plan.model["services"]
        .as_object()
        .ok_or(crate::language::Msg("server.ops.compose_services"))?
    {
        let reference = crate::util::text(spec, "image")?;
        let policy = plan.pull.get(name).copied().unwrap_or_default();
        pins.push(crate::template_update::Pin {
            service: name.clone(),
            reference: reference.into(),
            manifest: String::new(),
            config: pinned(reference, policy, auth).await?,
        });
    }
    Ok(
        crate::template_update::fetch_images(cfg, auth, &pins, &BTreeMap::new())
            .await?
            .review,
    )
}

pub(crate) fn compose_cmd(root: &Path, item: &Deployment) -> Command {
    let mut cmd = docker();
    let dir = control_dir(root, item);
    cmd.current_dir(&dir).args([
        "compose",
        "--project-name",
        &item.config.runtime(),
        "--file",
        "compose.json",
        "--env-file",
        "env",
    ]);
    cmd
}
// A release owns a private rollback tag, never the source tag. Only use
// names derived from the validated instance and release, and retain the
// original image ID to detect a tag that was repointed outside Arivo.
pub(crate) fn release_images(
    dir: &Path,
    name: &str,
    release: &str,
) -> Result<BTreeMap<String, String>> {
    let mut images = BTreeMap::new();
    ensure!(
        release.len() == 32 && release.bytes().all(|b| b.is_ascii_hexdigit()),
        crate::language::Msg("server.ops.invalid_release")
    );
    let tag = &release[..12];
    let image = dir.join("image");
    if image.try_exists()? {
        images.insert(
            format!("{name}:{tag}"),
            String::from_utf8(read_limited(&image, 128)?)?,
        );
    }
    let pins = dir.join("compose-images.json");
    if pins.try_exists()? {
        let services: BTreeMap<String, String> =
            serde_json::from_slice(&read_limited(&pins, 16384)?)?;
        for (service, id) in services {
            ident(&service)?;
            images.insert(format!("{name}-{}:{tag}", service.to_ascii_lowercase()), id);
        }
    }
    ensure!(
        images.values().all(|id| crate::versions::image_id(id)),
        crate::language::Msg("server.ops.unknown_image")
    );
    Ok(images)
}

pub(crate) async fn remove_release_tags(images: &BTreeMap<String, String>) -> Result<()> {
    for (tag, id) in images {
        let current = command(
            docker().args(["image", "ls", "--no-trunc", "--quiet", tag]),
            15,
        )
        .await?;
        if current == *id {
            command(docker().args(["image", "rm", "--no-prune", tag]), 60).await?;
        }
    }
    Ok(())
}

pub async fn prepare(
    root: &Path,
    item: &mut Deployment,
    preview: Option<&str>,
    reviewed: Option<&crate::versions::Reviewed>,
    previous: Option<&Deployment>,
) -> Result<()> {
    let cfg = &item.config;
    let dir = control_dir(root, item);
    let auth = crate::connections::registry::Auth::from_config(root, cfg)?;
    let name = cfg.runtime();
    let tag = &item.runtime.release[..12];
    write_atomic(&dir.join("env"), cfg.env_text(), 0o600)?;
    match cfg.method {
        Method::Docker => {
            let image = if cfg.repo.is_empty() {
                cfg.source.clone()
            } else {
                let target = format!("{name}:{tag}");
                build(
                    &working_dir(item)?,
                    if cfg.source.is_empty() {
                        "Dockerfile"
                    } else {
                        &cfg.source
                    },
                    &target,
                    root,
                    cfg,
                    item.runtime.build_inputs.get("Dockerfile"),
                )
                .await?;
                target
            };
            let id = if let Some(review) = reviewed {
                review
                    .images
                    .get(&cfg.instance)
                    .ok_or(crate::language::Msg("server.ops.repeat_check"))?
                    .clone()
            } else {
                crate::connections::registry::verify_private(&auth, cfg, &image, &cfg.instance)
                    .await?;
                pinned(&image, Pull::Missing, &auth).await?
            };
            if cfg.repo.is_empty() {
                // Retain a reference for rollback even when the owner rebuilds
                // the same local tag outside Arivo.
                command(
                    docker().args(["image", "tag", &id, &format!("{name}:{tag}")]),
                    20,
                )
                .await?;
            }
            write_atomic(&dir.join("image"), id, 0o600)?;
        }
        Method::Compose => {
            let source = compose_source(item)?;
            // A file on the server or in the checkout may be edited after
            // this deployment. Backups must use exactly the reviewed source.
            let frozen = if cfg.template.is_empty() {
                "compose-source.yaml"
            } else {
                "template.yaml"
            };
            write_atomic(&dir.join(frozen), &source, 0o600)?;
            ensure!(
                preview.is_none_or(|hash| hash == crate::util::digest(&source)),
                crate::language::Msg("server.ops.compose_changed")
            );
            let mut plan = crate::compose::plan(&source, cfg, tag)?;
            if cfg.template.is_empty()
                && let Some(old) = previous.filter(|d| d.config.id() == cfg.id())
            {
                crate::runtime::launch_state::require_same_storage(root, old, &plan.model)?;
            }
            let retained = if let Some(old) = previous {
                let pins =
                    crate::versions::matching_pins(root, old, item, &source, &plan, reviewed)?;
                item.runtime.registry_manifests = old
                    .runtime
                    .registry_manifests
                    .iter()
                    .filter(|(service, _)| pins.contains_key(*service))
                    .map(|(name, manifest)| (name.clone(), manifest.clone()))
                    .collect();
                pins
            } else {
                BTreeMap::new()
            };
            if auth.enabled() {
                for (service, entry) in plan.model["services"]
                    .as_object()
                    .ok_or(crate::language::Msg("server.ops.compose_services"))?
                {
                    if let Some(raw) = entry["image"].as_str()
                        && !matches!(plan.pull.get(service), Some(Pull::Never))
                    {
                        crate::connections::registry::verify_private(&auth, cfg, raw, service)
                            .await?;
                    }
                }
            }
            ensure!(
                plan.missing.is_empty(),
                crate::language::Text {
                    key: "server.checks.variables",
                    args: serde_json::json!({"names": (plan.missing.join(", ")).to_string()})
                }
            );
            let catalog = if reviewed.is_none()
                && previous.is_none()
                && crate::template_tags::protects_data(&cfg.template)
            {
                Some(catalog_group(cfg, &plan, &auth).await?)
            } else {
                None
            };
            let reviewed = reviewed.or(catalog.as_ref());
            item.config.service = plan.selected;
            let mut pins = BTreeMap::new();
            let mut built = std::collections::BTreeSet::new();
            for (image, context, file) in plan.builds {
                let base = if item.config.template.is_empty() {
                    compose_path(item)?
                        .parent()
                        .ok_or(crate::language::Msg("server.ops.project_directory"))?
                        .to_owned()
                } else {
                    working_dir(item)?
                };
                let dir = inside(&base, &context)?;
                let expected = item
                    .runtime
                    .build_inputs
                    .iter()
                    .find(|(service, _)| {
                        image == format!("{name}-{}:{tag}", service.to_lowercase())
                    })
                    .map(|(_, hash)| hash);
                build(&dir, &file, &image, root, &item.config, expected).await?;
                built.insert(image);
            }
            // Pin a private local tag per service/release so a mutable tag cannot
            // turn an application rollback into an upgrade.
            for (service, v) in plan.model["services"].as_object_mut().unwrap() {
                let id = if let Some(review) = reviewed {
                    // A checked Git Compose can combine registry digests and
                    // freshly built services. A missing pin never enables a pull.
                    let local = format!("{name}-{}:{tag}", service.to_lowercase());
                    if item.config.template.is_empty()
                        && !item.config.repo.is_empty()
                        && v["image"] == local
                        && built.contains(&local)
                    {
                        pinned(&local, Pull::Never, &auth).await?
                    } else {
                        review
                            .images
                            .get(service)
                            .ok_or(crate::language::Msg("server.ops.repeat_checks"))?
                            .clone()
                    }
                } else if let Some(id) = retained.get(service) {
                    id.clone()
                } else {
                    pinned(
                        v["image"]
                            .as_str()
                            .ok_or(crate::language::Msg("server.ops.image"))?,
                        plan.pull.get(service).copied().unwrap_or_default(),
                        &auth,
                    )
                    .await?
                };
                let local = format!("{name}-{}:{tag}", service.to_lowercase());
                command(docker().args(["tag", &id, &local]), 30).await?;
                if service == "app" && !item.config.template.is_empty() {
                    item.runtime.template_image_id = Some(id.clone());
                }
                pins.insert(service.clone(), id);
                write_atomic(
                    &dir.join("compose-images.json"),
                    serde_json::to_vec(&pins)?,
                    0o600,
                )?;
                v["image"] = json!(local);
                v["labels"] = json!({"io.arivo.instance":name,"io.arivo.release":tag});
            }
            if item.config.template == "outline" {
                crate::templates::outline_identity(root, item)?;
            }
            crate::network_templates::write_config(&dir, &item.config)?;
            write_atomic(
                &dir.join("compose.json"),
                serde_json::to_vec(&plan.model)?,
                0o600,
            )?;
            command(compose_cmd(root, item).args(["config", "-q"]), 12)
                .await
                .map_err(|_| crate::language::Msg("server.ops.compose_validation"))?;
        }
        _ => bail!(crate::language::Msg("server.ops.expected_container")),
    }
    Ok(())
}
async fn owner(name: &str, container: &str) -> Result<()> {
    ident(container)?;
    let value = command(
        docker().args([
            "inspect",
            "--format",
            "{{index .Config.Labels \"io.arivo.instance\"}}",
            container,
        ]),
        5,
    )
    .await?;
    ensure!(
        value == name,
        crate::language::Msg("server.ops.instance_container")
    );
    Ok(())
}
/// Reconcile the current access policy with the immutable release. This
/// also applies to a stopped deployment and to older rollback manifests.
/// The original Compose file may have changed. Never re-read it here.
pub(crate) fn sync_ports(root: &Path, item: &Deployment) -> Result<()> {
    let c = &item.config;
    let dir = control_dir(root, item);
    if !c.template.is_empty() {
        let env = dir.join("env");
        let contents = c.env_text();
        if read_limited(&env, 1024 * 1024)? != contents.as_bytes() {
            write_atomic(&env, contents, 0o600)?;
        }
    }
    let path = dir.join("compose.json");
    let mut model: serde_json::Value = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)?;
    if matches!(c.template.as_str(), "adguard-home" | "headscale") {
        // Recreate the current listener and policy on restart or rollback.
        // Never restore the old DNS allow-list or control domain.
        crate::network_templates::render(&mut model, c)?;
        crate::network_templates::write_config(&dir, c)?;
        write_atomic(&path, serde_json::to_vec(&model)?, 0o600)?;
        return Ok(());
    }
    let service = model["services"]
        .get_mut(&c.service)
        .and_then(serde_json::Value::as_object_mut)
        .ok_or(crate::language::Msg("server.ops.main_service"))?;
    let ports = c.mappings();
    let desired = (!ports.is_empty()).then(|| json!(ports));
    if service.get("ports") != desired.as_ref() {
        if let Some(value) = desired {
            service.insert("ports".into(), value);
        } else {
            service.remove("ports");
        }
        write_atomic(&path, serde_json::to_vec(&model)?, 0o600)?;
    }
    Ok(())
}

pub(crate) fn docker_restart(policy: &str) -> &'static str {
    match policy {
        "no" => "no",
        "on-failure" => "on-failure",
        "always" => "always",
        _ => "unless-stopped",
    }
}

pub async fn start(root: &Path, item: &mut Deployment) -> Result<()> {
    let dir = control_dir(root, item);
    let c = &item.config;
    let name = c.runtime();
    match c.method {
        Method::Docker => {
            let image = fs::read_to_string(dir.join("image"))?;
            let mut cmd = docker();
            let rotation = c.log_rotation.unwrap_or_default();
            rotation.validate()?;
            let restart = docker_restart(&c.restart);
            cmd.args([
                "run",
                "-d",
                "--pull",
                "never",
                "--name",
                &name,
                "--restart",
                restart,
                "--label",
            ])
            .arg(format!("io.arivo.instance={name}"))
            .arg("--label")
            .arg(format!("io.arivo.release={}", item.runtime.release))
            .args([
                "--security-opt",
                "no-new-privileges",
                "--log-driver",
                "json-file",
                "--log-opt",
                &format!("max-size={}m", rotation.size_mib),
                "--log-opt",
                &format!("max-file={}", rotation.files),
                "--env-file",
            ])
            .arg(dir.join("env"));
            if c.memory > 0 {
                cmd.arg("--memory").arg(format!("{}m", c.memory));
            }
            if c.cpu > 0. {
                cmd.arg("--cpus").arg(c.cpu.to_string());
            }
            for binding in c.mappings() {
                cmd.arg("--publish").arg(binding);
            }
            cmd.arg(image);
            if !c.start.is_empty() {
                cmd.args(["/bin/sh", "-c", &c.start]);
            }
            command(&mut cmd, 80)
                .await
                .map_err(|error| crate::language::Msg("server.ops.docker_launch").because(error))?;
            item.runtime.targets = vec![format!("docker:{name}")];
        }
        Method::Compose => {
            sync_ports(root, item)?;
            if item.config.template == "adguard-home" {
                crate::network_templates::initialize(root, item).await?;
            }
            let mut up = compose_cmd(root, item);
            if crate::template_tags::catalog_only(&c.template).is_none() {
                // Preserve ownership and removal evidence in compose.json.
                // Only this launch consumes the immutable image override.
                up.args(["--file", "-"]).stdin(image_override(root, item)?);
            }
            command(
                up.args([
                    "up",
                    "--detach",
                    "--no-build",
                    "--pull",
                    "never",
                    "--remove-orphans",
                ]),
                150,
            )
            .await
            .map_err(|error| crate::language::Msg("server.ops.compose_launch").because(error))?;
            let names = command(
                compose_cmd(root, item).args(["ps", "--all", "--format", "{{.Name}}"]),
                15,
            )
            .await?;
            ensure!(
                !names.is_empty(),
                crate::language::Msg("server.ops.no_containers")
            );
            item.runtime.targets = names.lines().map(|n| format!("docker:{n}")).collect();
        }
        _ => bail!(crate::language::Msg("server.ops.container_expected")),
    }
    resolve_endpoints(item).await
}

/// A running container may have obtained a different IP since the last deploy.
/// Resolve only containers owned by the instance before opening a listener.
pub async fn resolve_endpoints(item: &mut Deployment) -> Result<()> {
    // One inspect for the entire stack. Do not query or retain environment values.
    let mut cmd = docker();
    cmd.args(["container", "inspect", "--format", r#"{{.Name}}|{{index .Config.Labels "io.arivo.instance"}}|{{index .Config.Labels "com.docker.compose.service"}}|{{.State.Running}}|{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}"#]);
    for target in &item.runtime.targets {
        cmd.arg(docker_name(target.strip_prefix("docker:").ok_or(
            crate::language::Msg("server.ops.container_expected"),
        )?)?);
    }
    let raw = command(&mut cmd, 10).await?;
    select_endpoints(item, &raw)
}

fn select_endpoints(item: &mut Deployment, raw: &str) -> Result<()> {
    let c = &item.config;
    let owner = c.runtime();
    let mut services = std::collections::BTreeMap::new();
    for line in raw.lines() {
        let fields = line.split('|').collect::<Vec<_>>();
        let [name, label, service, running, ips] = fields.as_slice() else {
            bail!(crate::language::Msg("server.ops.docker_reply"));
        };
        let name = docker_name(name.trim_start_matches('/'))?;
        ensure!(
            *label == owner && item.runtime.targets.contains(&format!("docker:{name}")),
            crate::language::Msg("server.ops.instance_container")
        );
        if *running == "true" {
            let key = if c.method == Method::Docker {
                name
            } else {
                ident(service)?
            };
            ensure!(
                services.insert(key, (name, *ips)).is_none(),
                crate::language::Msg("server.ops.multiple_containers")
            );
        }
    }
    let endpoint = |service: &str, port: u16| -> Result<String> {
        let (_, ips) = services.get(service).ok_or_else(|| crate::language::Text {
            key: "server.service_action.stopped",
            args: serde_json::json!({"service":service}),
        })?;
        let ip = ips
            .split_whitespace()
            .next()
            .ok_or(crate::language::Msg("server.ops.container_address"))?
            .parse::<std::net::Ipv4Addr>()
            .map_err(|error| crate::language::Msg("server.ops.app_address").because(error))?;
        ensure!(
            ip.is_private(),
            crate::language::Msg("server.ops.internal_address")
        );
        Ok(format!("{ip}:{port}"))
    };
    let primary = if c.method == Method::Docker {
        &owner
    } else {
        &c.service
    };
    let (name, _) = services
        .get(primary.as_str())
        .ok_or(crate::language::Msg("server.ops.container_off"))?;
    let mut paths = std::collections::BTreeMap::new();
    for route in &c.paths {
        paths.insert(route.prefix.clone(), endpoint(&route.service, route.port)?);
    }
    item.runtime.endpoint = match (c.port, c.host_port()) {
        (0, _) => None,
        (port, 0) => Some(endpoint(primary, port)?),
        (_, local) => Some(format!("127.0.0.1:{local}")),
    };
    item.runtime.primary = Some(format!("docker:{name}"));
    item.runtime.path_targets = paths;
    // Keep Traefik on the verified container address, never an arbitrary host
    // socket. Other built-in recipes may have a private management API or DB.
    item.runtime.tcp_targets.clear();
    if matches!(c.template.as_str(), "" | "3x-ui") {
        for binding in &c.ports {
            if binding.protocol == crate::deploy::Protocol::Tcp
                && binding.target != c.port
                && !c.ports.iter().any(|other| {
                    other.protocol == binding.protocol
                        && other.target == binding.target
                        && other.public
                })
            {
                item.runtime
                    .tcp_targets
                    .insert(binding.target, endpoint(primary, binding.target)?);
            }
        }
    }
    Ok(())
}
fn image_override(root: &Path, item: &Deployment) -> Result<fs::File> {
    use std::io::Seek;
    let pins = crate::template_update::saved_images(root, item)?;
    let mut overlay = json!({"services":{}});
    for (name, id) in pins {
        ident(&name)?;
        overlay["services"][name] = json!({"image":id});
    }
    let mut file = tempfile::tempfile()?;
    serde_json::to_writer(&mut file, &overlay)?;
    file.rewind()?;
    Ok(file)
}

/// Validate every private rollback tag before the current app is stopped.
pub(crate) async fn preflight_images(root: &Path, item: &Deployment) -> Result<()> {
    let dir = control_dir(root, item);
    let images = release_images(&dir, &item.config.runtime(), &item.runtime.release)?;
    let mismatch = crate::language::Msg("server.apps.compare_images");
    let model: serde_json::Value =
        serde_json::from_slice(&read_limited(&dir.join("compose.json"), 1024 * 1024)?)?;
    let services = model["services"].as_object().ok_or(mismatch)?;
    ensure!(
        !images.is_empty()
            && images.len() == services.len()
            && services.keys().all(|s| images.contains_key(&format!(
                "{}-{}:{}",
                item.config.runtime(),
                s.to_ascii_lowercase(),
                &item.runtime.release[..12]
            ))),
        mismatch
    );
    let ids = command(
        docker()
            .args(["image", "inspect", "--format", "{{.Id}}", "--"])
            .args(images.keys()),
        12,
    )
    .await
    .map_err(|e| mismatch.because(e))?;
    ensure!(
        ids.lines().eq(images.values().map(String::as_str)),
        mismatch
    );
    Ok(())
}

/// Check the exact release and images without copying container environment variables.
pub(crate) async fn verify_template_images(
    item: &Deployment,
    expected: &BTreeMap<String, String>,
) -> Result<()> {
    let mismatch = crate::language::Msg("server.apps.compare_images");
    ensure!(
        !expected.is_empty() && item.runtime.targets.len() == expected.len(),
        mismatch
    );
    let mut cmd = docker();
    cmd.args(["container","inspect","--format",
        r#"{{index .Config.Labels "io.arivo.instance"}}|{{index .Config.Labels "io.arivo.release"}}|{{index .Config.Labels "com.docker.compose.service"}}|{{.Image}}|{{.State.Running}}"#,
        "--"]);
    for target in &item.runtime.targets {
        cmd.arg(docker_name(
            target.strip_prefix("docker:").ok_or(mismatch)?,
        )?);
    }
    let raw = command(&mut cmd, 12).await?;
    check_template_images(item, expected, &raw)
}

fn check_template_images(
    item: &Deployment,
    expected: &BTreeMap<String, String>,
    raw: &str,
) -> Result<()> {
    let mismatch = crate::language::Msg("server.apps.compare_images");
    let owner = item.config.runtime();
    let release = item.runtime.release.get(..12).ok_or(mismatch)?;
    let mut remaining = expected.clone();
    for line in raw.lines() {
        let fields = line.split('|').collect::<Vec<_>>();
        let [instance, rev, service, image, "true"] = fields.as_slice() else {
            bail!(mismatch);
        };
        ensure!(
            *instance == owner
                && *rev == release
                && remaining.remove(*service).as_deref() == Some(*image),
            mismatch
        );
    }
    ensure!(remaining.is_empty(), mismatch);
    Ok(())
}

pub async fn running(item: &Deployment) -> Result<bool> {
    let owner_id = item.config.runtime();
    for target in &item.runtime.targets {
        let name = target
            .strip_prefix("docker:")
            .ok_or(crate::language::Msg("server.ops.container_expected"))?;
        docker_name(name)?;
        let status = command(
            docker().args([
                "ps",
                "--no-trunc",
                "--filter",
                &format!("name=^/{name}$"),
                "--filter",
                &format!("label=io.arivo.instance={owner_id}"),
                "--format",
                "{{.Names}} {{.State}}",
            ]),
            10,
        )
        .await?;
        if status != format!("{name} running") {
            return Ok(false);
        }
    }
    Ok(!item.runtime.targets.is_empty())
}

pub async fn probe(item: &Deployment) -> Result<()> {
    for unit in &item.runtime.targets {
        let id = unit
            .strip_prefix("docker:")
            .ok_or(crate::language::Msg("server.ops.invalid_id"))?;
        let mut ready = false;
        for _ in 0..120 {
            let format = "{{.State.Status}} {{.RestartCount}} {{if .State.Health}}{{.State.Health.Status}}{{end}}";
            let report = command(docker().args(["inspect", "--format", format, id]), 5).await?;
            match report.as_str() {
                "running 0" | "running 0 healthy" => {
                    ready = true;
                    break;
                }
                "running 0 starting" => tokio::time::sleep(std::time::Duration::from_secs(1)).await,
                _ => bail!(crate::language::Text {
                    key: "server.checks.container",
                    args: serde_json::json!({"id": id.to_string()})
                }),
            }
        }
        ensure!(
            ready,
            crate::language::Text {
                key: "server.checks.timeout",
                args: serde_json::json!({"id": id.to_string()})
            }
        );
    }
    Ok(())
}
// An empty *successful* inventory is proof of absence. An inspect error
// could be a timeout, a permissions problem or a daemon restart.
async fn container_id(name: &str) -> Result<Option<String>> {
    let line = command(
        docker().args([
            "ps",
            "--all",
            "--no-trunc",
            "--filter",
            &format!("name=^/{name}$"),
            "--format",
            "{{.ID}}|{{.Names}}",
        ]),
        10,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ops.stop_unconfirmed").because(error))?;
    if line.is_empty() {
        return Ok(None);
    }
    let (id, actual) = line
        .split_once('|')
        .ok_or(crate::language::Msg("server.ops.docker_reply"))?;
    ensure!(
        actual == name && id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        crate::language::Msg("server.ops.container_identity")
    );
    Ok(Some(id.into()))
}

pub async fn stop(root: &Path, item: &Deployment) -> Result<()> {
    if item.runtime.launch_unverified() {
        return recovery::stop(root, item).await;
    }
    let name = item.config.runtime();
    if item.config.method == Method::Docker {
        if let Some(id) = container_id(&name).await? {
            // Pin both operations to the inspected object, even if a different
            // container acquires the name between these commands.
            owner(&name, &id).await.map_err(|error| {
                crate::language::Msg("server.ops.stop_cancelled").because(error)
            })?;
            command(docker().args(["stop", "--time", "12", &id]), 24).await?;
            command(docker().args(["rm", &id]), 12).await?;
            ensure!(
                container_id(&name).await?.is_none(),
                crate::language::Msg("server.ops.name_reused")
            );
        }
    } else {
        // Intentionally keep volumes. Only this instance owns the project name.
        let ids = command(compose_cmd(root, item).args(["ps", "--all", "--quiet"]), 10).await?;
        for id in ids.lines() {
            owner(&name, id).await?
        }
        command(
            compose_cmd(root, item).args(["down", "--timeout", "15"]),
            90,
        )
        .await?;
        ensure!(
            command(compose_cmd(root, item).args(["ps", "--all", "--quiet"]), 10)
                .await?
                .is_empty(),
            crate::language::Msg("server.ops.still_running")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn docker_build_uses_an_immutable_copy_of_the_checked_recipe() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let context = root.join("context");
        fs::create_dir(&context)?;
        let dockerfile = context.join("Custom");
        fs::write(&dockerfile, "FROM scratch\n")?;
        fs::write(context.join("Custom.dockerignore"), "secrets\n")?;
        let receipt = crate::runtime::deploy_review::build_input(&context, "Custom")?.stamp;
        let snapshot = checked_dockerfile(root, &context, "Custom", &receipt)?;
        fs::write(&dockerfile, "FROM different\n")?;
        assert!(checked_dockerfile(root, &context, "Custom", &receipt).is_err());
        assert_eq!(
            fs::read_to_string(snapshot.path().join("Dockerfile"))?,
            "FROM scratch\n"
        );
        assert_eq!(
            fs::read_to_string(snapshot.path().join("Dockerfile.dockerignore"))?,
            "secrets\n"
        );
        Ok(())
    }

    #[test]
    fn rollback_tags_require_a_valid_image_receipt_and_never_include_the_original_image()
    -> Result<()> {
        let d = tempfile::tempdir()?;
        let name = crate::runtime::workload_id("api:prod");
        let release = "fedcba6543211234567890abcdef1234";
        assert!(release_images(d.path(), &name, release)?.is_empty());
        let hash = format!("sha256:{}", "a".repeat(64));
        fs::write(d.path().join("image"), &hash)?;
        assert_eq!(
            release_images(d.path(), &name, release)?,
            BTreeMap::from([(format!("{name}:fedcba654321"), hash.clone())])
        );
        let other = tempfile::tempdir()?;
        let path = other.path().join("compose-images.json");
        fs::write(&path, serde_json::to_vec(&json!({"Web":hash}))?)?;
        assert_eq!(
            release_images(other.path(), &name, release)?,
            BTreeMap::from([(format!("{name}-web:fedcba654321"), hash)])
        );
        fs::write(path, br#"{"owner/app:latest":"wrong"}"#)?;
        assert!(release_images(other.path(), &name, release).is_err());
        Ok(())
    }
    #[test]
    fn stopped_compose_and_rollback_cannot_resurrect_a_revoked_public_port() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let mut item = Deployment {
            config: serde_json::from_value(
                json!({"project":"a","instance":"prod","method":"compose","service":"web","source":"app.yaml","port":8080,"direct":true,"direct_public":true,"publish":18080}),
            )?,
            runtime: Default::default(),
        };
        let dir = control_dir(root, &item);
        fs::create_dir_all(&dir)?;
        let file = dir.join("compose.json");
        let saved = json!({"services":{"web":{"image":"web:pinned","volumes":["files:/data"]},"db":{"image":"db:pinned"}}});
        fs::write(&file, serde_json::to_vec(&saved)?)?;
        let read =
            || -> Result<serde_json::Value> { Ok(serde_json::from_slice(&fs::read(&file)?)?) };
        sync_ports(root, &item)?;
        assert_eq!(
            read()?["services"]["web"]["ports"],
            json!(["0.0.0.0:18080:8080", "127.0.0.1:8080:8080"])
        );
        item.config.direct = false;
        item.config.direct_public = false;
        item.config.publish = 0;
        item.config.bind = 8080;
        sync_ports(root, &item)?;
        assert_eq!(
            read()?["services"]["web"]["ports"],
            json!(["127.0.0.1:8080:8080"])
        );
        item.config.bind = 0;
        item.config.ports = serde_json::from_value(
            json!([{"host":51820,"target":51820,"protocol":"udp","public":true}]),
        )?;
        sync_ports(root, &item)?;
        assert_eq!(
            read()?["services"]["web"]["ports"],
            json!(["0.0.0.0:51820:51820/udp"])
        );
        assert_eq!(read()?["services"]["db"], saved["services"]["db"]);
        item.config.ports.clear();
        sync_ports(root, &item)?;
        assert_eq!(read()?, saved);
        item.config.service = "missing".into();
        assert!(sync_ports(root, &item).is_err());
        assert_eq!(read()?, saved);
        Ok(())
    }

    #[test]
    fn route_discovery_uses_the_owned_service_even_after_address_reuse() -> Result<()> {
        let mut item = Deployment {
            config: serde_json::from_value(json!({
                "project":"site", "instance":"prod", "method":"compose",
                "source":"compose.yaml", "service":"web", "port":80,
                "paths":[{"prefix":"/api","service":"api","port":5000}],
                "ports":[{"host":15443,"target":9443,"protocol":"tcp"},
                    {"host":15444,"target":9444,"protocol":"udp"},
                    {"host":15445,"target":9445,"protocol":"tcp","public":true}]
            }))?,
            runtime: Default::default(),
        };
        let owner = item.config.runtime();
        item.runtime.targets = vec![
            "docker:front".into(),
            "docker:backend".into(),
            "docker:db".into(),
        ];
        item.runtime.endpoint = Some("172.19.0.4:80".into());
        let live = format!(
            "/db|{owner}|db|true|172.19.0.4\n/backend|{owner}|api|true|172.19.0.2\n/front|{owner}|web|true|172.19.0.3"
        );
        select_endpoints(&mut item, &live)?;
        assert_eq!(item.runtime.primary.as_deref(), Some("docker:front"));
        assert_eq!(
            json!(item.runtime.tcp_targets),
            json!({"9443":"172.19.0.3:9443"})
        );
        assert_eq!(item.runtime.endpoint.as_deref(), Some("172.19.0.3:80"));
        assert_eq!(item.runtime.path_targets["/api"], "172.19.0.2:5000");
        let before = item.runtime.clone();
        for invalid in [
            live.replace(&owner, "foreign"),
            live.replace("/front", "/unknown"),
            live.replace("api|true", "api|false"),
            live.replace("web|true", "web|false"),
            live.replace("172.19.0.2", "203.0.113.1"),
            live.replace("db|true", "web|true"),
            String::from("/malformed"),
        ] {
            assert!(select_endpoints(&mut item, &invalid).is_err());
            assert!(item.runtime == before);
        }
        Ok(())
    }
}
