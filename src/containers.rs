use crate::{
    broker::{output, program},
    compose::Pull,
    deploy::{Deployment, Method},
    runtime::{compose_path, control_dir, inside, read_limited, working_dir},
    util::{ident, write_atomic},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::fs;
use std::path::Path;
use tokio::process::Command;

fn docker() -> Command {
    program("/usr/bin/docker")
}
async fn command(cmd: &mut Command, secs: u64) -> Result<String> {
    Ok(
        String::from_utf8(output(cmd, secs, 4 * 1024 * 1024).await?)?
            .trim()
            .to_owned(),
    )
}
async fn build(dir: &Path, file: &str, name: &str) -> Result<()> {
    let dockerfile = inside(dir, file)?;
    ensure!(dockerfile.is_file() && dir.is_dir(), "Не найден Dockerfile");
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
    .arg(dockerfile)
    .arg(dir);
    command(&mut cmd, 600)
        .await
        .context("Не удалось собрать Docker-образ")?;
    Ok(())
}
async fn pinned(image: &str, policy: Pull) -> Result<String> {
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
                "Образ отсутствует, а pull_policy запрещает загрузку"
            );
            command(docker().args(["pull", image]), 300)
                .await
                .context("Образ недоступен. Проверьте адрес и тег")?;
            lookup().await?
        }
    };
    ensure!(
        id.starts_with("sha256:") && id.len() == 71,
        "Не удалось проверить образ"
    );
    Ok(id)
}
fn compose_cmd(root: &Path, item: &Deployment) -> Command {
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
pub async fn prepare(root: &Path, item: &mut Deployment, preview: Option<&str>) -> Result<()> {
    let cfg = &item.config;
    let dir = control_dir(root, item);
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
                )
                .await?;
                target
            };
            let id = pinned(&image, Pull::Missing).await?;
            write_atomic(&dir.join("image"), id, 0o600)?;
        }
        Method::Compose => {
            let path = compose_path(item)?;
            let source = read_limited(&path, 256 * 1024)?;
            ensure!(
                preview.is_none_or(|hash| hash == crate::util::digest(&source)),
                "Файл Compose изменился. Откройте предпросмотр заново"
            );
            let mut plan = crate::compose::plan(&source, cfg, tag)?;
            ensure!(
                plan.missing.is_empty(),
                "Заполните обязательные переменные Compose: {}",
                plan.missing.join(", ")
            );
            item.config.service = plan.selected;
            for (image, context, file) in plan.builds {
                let dir = inside(path.parent().unwrap(), &context)?;
                build(&dir, &file, &image).await?;
            }
            // Pin a private local tag per service/release so a mutable tag cannot
            // turn an application rollback into an upgrade.
            for (service, v) in plan.model["services"].as_object_mut().unwrap() {
                let id = pinned(
                    v["image"].as_str().context("Нет образа")?,
                    plan.pull.get(service).copied().unwrap_or_default(),
                )
                .await?;
                let local = format!("{name}-{}:{tag}", service.to_lowercase());
                command(docker().args(["tag", &id, &local]), 30).await?;
                v["image"] = json!(local);
                v["labels"] = json!({"io.arivo.instance":name,"io.arivo.release":tag});
            }
            write_atomic(
                &dir.join("compose.json"),
                serde_json::to_vec(&plan.model)?,
                0o600,
            )?;
            command(compose_cmd(root, item).args(["config", "-q"]), 12)
                .await
                .context("Не прошла проверка итоговой конфигурации Compose")?;
        }
        _ => bail!("Ожидается контейнер"),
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
    ensure!(value == name, "Контейнер не принадлежит инстансу");
    Ok(())
}
async fn endpoint(container: &str, port: u16, bind: u16) -> Result<Option<String>> {
    if port == 0 {
        return Ok(None);
    }
    if bind != 0 {
        return Ok(Some(format!("127.0.0.1:{bind}")));
    }
    let value = command(
        docker().args([
            "inspect",
            "--format",
            "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}",
            container,
        ]),
        8,
    )
    .await?;
    let ip = value
        .split_whitespace()
        .next()
        .context("Нет адреса контейнера")?
        .parse::<std::net::Ipv4Addr>()
        .context("Контейнер не получил сетевой адрес. Проверьте запуск приложения")?;
    ensure!(ip.is_private(), "Ожидался внутренний адрес контейнера");
    Ok(Some(format!("{ip}:{port}")))
}
async fn compose_container(root: &Path, item: &Deployment, service: &str) -> Result<String> {
    ident(service)?;
    let hash = command(compose_cmd(root, item).args(["ps", "--quiet", service]), 10).await?;
    let id = hash
        .lines()
        .next()
        .with_context(|| format!("Сервис {service} не запущен"))?;
    ensure!(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Неверный ID контейнера Compose"
    );
    let name = command(docker().args(["inspect", "--format", "{{.Name}}", id]), 10).await?;
    let name = name.trim_start_matches('/');
    owner(&item.config.runtime(), name).await?;
    Ok(name.to_string())
}

pub async fn start(root: &Path, item: &mut Deployment) -> Result<()> {
    let dir = control_dir(root, item);
    let c = &item.config;
    let name = c.runtime();
    let target = match c.method {
        Method::Docker => {
            let image = fs::read_to_string(dir.join("image"))?;
            let mut cmd = docker();
            let restart = match c.restart.as_str() {
                "no" => "no",
                "on-failure" => "on-failure",
                "always" => "always",
                _ => "unless-stopped",
            };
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
            .args([
                "--security-opt",
                "no-new-privileges",
                "--log-driver",
                "json-file",
                "--log-opt",
                "max-size=10m",
                "--log-opt",
                "max-file=3",
                "--env-file",
            ])
            .arg(dir.join("env"));
            if c.memory > 0 {
                cmd.arg("--memory").arg(format!("{}m", c.memory));
            }
            if c.cpu > 0. {
                cmd.arg("--cpus").arg(c.cpu.to_string());
            }
            if c.bind > 0 {
                cmd.arg("--publish")
                    .arg(format!("127.0.0.1:{}:{}", c.bind, c.port));
            }
            cmd.arg(image);
            if !c.start.is_empty() {
                cmd.args(["/bin/sh", "-c", &c.start]);
            }
            command(&mut cmd, 80)
                .await
                .context("Docker не запустил контейнер. Проверьте порт и образ")?;
            item.runtime.targets = vec![format!("docker:{name}")];
            name
        }
        Method::Compose => {
            command(
                compose_cmd(root, item).args([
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
            .context("Docker Compose не смог запустить проект")?;
            let names = command(
                compose_cmd(root, item).args(["ps", "--all", "--format", "{{.Name}}"]),
                15,
            )
            .await?;
            ensure!(!names.is_empty(), "Compose не вернул контейнеры");
            item.runtime.targets = names.lines().map(|n| format!("docker:{n}")).collect();
            let primary = compose_container(root, item, &c.service).await?;
            let mut others = std::collections::BTreeMap::new();
            let mut targets = std::collections::BTreeMap::new();
            for route in &c.paths {
                if !others.contains_key(&route.service) {
                    others.insert(
                        route.service.clone(),
                        compose_container(root, item, &route.service).await?,
                    );
                }
                let target = endpoint(&others[&route.service], route.port, 0)
                    .await?
                    .context("Нет адреса сервиса Compose")?;
                targets.insert(route.prefix.clone(), target);
            }
            item.runtime.path_targets = targets;
            primary
        }
        _ => bail!("Ожидался контейнер"),
    };
    owner(&c.runtime(), &target).await?;
    item.runtime.endpoint = endpoint(&target, c.port, c.bind).await?;
    Ok(())
}
pub async fn running(item: &Deployment) -> Result<bool> {
    let owner_id = item.config.runtime();
    for target in &item.runtime.targets {
        let name = target
            .strip_prefix("docker:")
            .context("Ожидался контейнер")?;
        ident(name)?;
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
            .context("Некорректный идентификатор")?;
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
                _ => bail!("Контейнер {id} не прошёл проверку запуска"),
            }
        }
        ensure!(ready, "Превышено время ожидания готовности {id}");
    }
    Ok(())
}
pub async fn stop(root: &Path, item: &Deployment) -> Result<()> {
    let name = item.config.runtime();
    if item.config.method == Method::Docker {
        if command(docker().args(["inspect", "--format", "{{.Id}}", &name]), 5)
            .await
            .is_ok()
        {
            owner(&name, &name).await?;
            command(docker().args(["stop", "--time", "12", &name]), 24).await?;
            command(docker().args(["rm", &name]), 12).await?;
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
    }
    Ok(())
}
