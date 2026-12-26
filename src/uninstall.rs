//! Host-local removal. Never infer ownership from a display name or from the
//! unprivileged panel database. The root-owned deployment manifests and engine
//! labels must agree before the installer removes a workload.
use crate::{
    broker::{output, program},
    deploy::{Config, Deployment, Method},
    runtime::{APPS, read_limited, workload_id},
    util::{ident, print_line, write_atomic},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, IsTerminal, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
const ROOT: &str = "/var/lib/arivo-executor";
const CONFIG: &str = "/etc/arivo";
const HOME: &str = "/var/lib/arivo";
const SYSTEM: &str = "/etc/systemd/system";
const BINARY: &str = "/usr/local/bin/arivo";
const RETAINED: &str = "/var/lib/arivo-executor/kept-apps";
const UNITS: [(&str, &str); 7] = [
    (
        "arivo-network-recover.service",
        "Description=Arivo network rollback on startup",
    ),
    (
        "arivo-cert.timer",
        "Description=Daily Arivo certificate check",
    ),
    (
        "arivo-cert.service",
        "Description=Renew Arivo IP certificate",
    ),
    ("arivo.service", "Description=Arivo panel"),
    ("arivo-agent.service", "Description=Arivo agent"),
    (
        "arivo-broker.socket",
        "Description=Arivo local operation socket",
    ),
    (
        "arivo-broker@.service",
        "Description=Arivo single operation",
    ),
];

#[derive(Default)]
struct App {
    label: String,
    native: bool,
    docker: bool,
    compose: bool,
    volumes: BTreeSet<String>,
    networks: BTreeSet<String>,
    tags: BTreeSet<String>,
    images: BTreeMap<String, String>,
}

fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(m.is_file(), "Ожидался обычный файл {}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn root_directory(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0,
        "Проверьте владельца и права {}",
        path.display()
    );
    Ok(())
}

fn generated_name(name: &str) -> bool {
    name.strip_prefix("arivo-")
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn unit_owned(path: &Path, marker: &str) -> Result<bool> {
    if !regular(path)? {
        return Ok(false);
    }
    let m = fs::metadata(path)?;
    ensure!(
        m.uid() == 0
            && m.mode() & 0o022 == 0
            && fs::read_to_string(path)?.lines().any(|v| v == marker),
        "Чужая или изменённая служба {}. Операция остановлена",
        path.display()
    );
    Ok(true)
}

impl App {
    fn register(&mut self, key: &str, cfg: &Config, release: &str) -> Result<()> {
        ensure!(
            generated_name(key)
                && cfg.runtime() == key
                && self.label == cfg.id()
                && release.len() == 32
                && release.bytes().all(|b| b.is_ascii_hexdigit()),
            "Каталог {key} не совпадает с манифестом"
        );
        match cfg.method {
            Method::Systemd => self.native = true,
            Method::Docker => {
                self.docker = true;
                self.tags.insert(format!("{key}:{}", &release[..12]));
            }
            Method::Compose => self.compose = true,
        }
        Ok(())
    }
    fn compose_assets(&mut self, key: &str, rel: &str, model: &Value) -> Result<()> {
        ensure!(
            rel.len() == 32 && rel.bytes().all(|b| b.is_ascii_hexdigit()),
            "Неверный каталог релиза"
        );
        let services = model["services"]
            .as_object()
            .context("Не удалось прочитать описание Compose")?;
        for (service, value) in services {
            ident(service)?;
            let tag = format!("{key}-{}:{}", service.to_lowercase(), &rel[..12]);
            ensure!(
                value["image"] == tag
                    && value["labels"]["io.arivo.instance"] == key
                    && value["labels"]["io.arivo.release"] == rel[..12],
                "Не удалось подтвердить владельца сервиса {service}"
            );
            self.tags.insert(tag);
        }
        if let Some(volumes) = model["volumes"].as_object() {
            for name in volumes.keys() {
                ident(name)?;
                self.volumes.insert(format!("{key}_{name}"));
            }
        }
        self.networks.insert(format!("{key}_default"));
        if let Some(networks) = model["networks"].as_object() {
            for name in networks.keys() {
                ident(name)?;
                self.networks.insert(format!("{key}_{name}"));
            }
        }
        self.compose = true;
        Ok(())
    }
}

fn inventory(base: &Path) -> Result<BTreeMap<String, App>> {
    let mut apps = BTreeMap::new();
    if !base.is_symlink() && !base.try_exists()? {
        return Ok(apps);
    }
    root_directory(base)?;
    for item in fs::read_dir(base)? {
        let item = item?;
        let key = item.file_name().to_string_lossy().to_string();
        ensure!(
            generated_name(&key) && item.file_type()?.is_dir(),
            "Неизвестный каталог в instances. Удаление отменено"
        );
        let dir = item.path();
        root_directory(&dir)?;
        let mut app = App::default();
        let receipt = dir.join("owner");
        if regular(&receipt)? {
            let text = String::from_utf8(read_limited(&receipt, 256)?)?;
            let (id, kind) = text
                .split_once('\n')
                .context("Неверная запись об инстансе")?;
            ensure!(
                workload_id(id) == key
                    && id.split_once(':').is_some_and(
                        |(project, instance)| ident(project).is_ok() && ident(instance).is_ok()
                    ),
                "Неверный владелец {key}"
            );
            app.label = id.to_owned();
            match kind {
                "systemd" => app.native = true,
                "docker" => app.docker = true,
                "compose" => app.compose = true,
                _ => bail!("Неизвестный способ запуска {key}"),
            }
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let rel = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let manifest = if rel == "active.json" {
                path.clone()
            } else if entry.file_type()?.is_dir() {
                ensure!(
                    rel.len() == 32 && rel.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Неизвестный релиз {key}"
                );
                root_directory(&path)?;
                app.images
                    .extend(crate::containers::release_images(&path, &key, &rel)?);
                let compose = path.join("compose.json");
                if regular(&compose)? {
                    app.compose_assets(
                        &key,
                        &rel,
                        &serde_json::from_slice(&read_limited(&compose, 1024 * 1024)?)?,
                    )?;
                }
                path.join("manifest.json")
            } else if rel == "owner" || rel == "removed" && regular(&path)? {
                continue;
            } else {
                bail!("Неизвестный файл в {}", dir.display())
            };
            if !regular(&manifest)? {
                continue;
            }
            let d: Deployment = serde_json::from_slice(&read_limited(&manifest, 1024 * 1024)?)?;
            ident(&d.config.project)?;
            ident(&d.config.instance)?;
            if rel != "active.json" {
                ensure!(d.runtime.release == rel, "Неверный каталог релиза {key}")
            }
            if app.label.is_empty() {
                app.label = d.config.id()
            }
            app.register(&key, &d.config, &d.runtime.release)?;
        }
        if app.label.is_empty() {
            // Old failed, never-activated deployments may have no manifest.
            // There is no proof of an associated system user or systemd unit.
            app.label = format!("{key} (незавершённая сборка)");
        }
        apps.insert(key, app);
    }
    Ok(apps)
}

async fn docker(args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(
        output(program("/usr/bin/docker").args(args), 90, 2 * 1024 * 1024)
            .await
            .context("Docker не ответил. Проверьте его состояние или выберите --keep-apps")?,
    )?)
}

#[derive(Default)]
struct Objects {
    containers: Vec<String>,
    networks: Vec<String>,
    volumes: Vec<String>,
    tags: BTreeMap<String, String>,
}

impl Objects {
    async fn discover(apps: &BTreeMap<String, App>) -> Result<Self> {
        let mut out = Self::default();
        if !apps.values().any(|a| a.docker || a.compose) {
            return Ok(out);
        }
        let items=docker(&["ps","--all","--no-trunc","--filter","label=io.arivo.instance","--format",
            "{{.ID}}|{{.Names}}|{{.Label \"io.arivo.instance\"}}|{{.Label \"com.docker.compose.project\"}}"]).await?;
        for row in items.lines() {
            let cols = row.split('|').collect::<Vec<_>>();
            let [id, name, key, compose] = cols.as_slice() else {
                bail!("Неверный формат инвентаризации Docker")
            };
            let Some(app) = apps.get(*key) else { continue };
            ensure!(
                id.len() == 64
                    && id.bytes().all(|c| c.is_ascii_hexdigit())
                    && (app.docker && name == key || app.compose && compose == key),
                "Неясный владелец контейнера {name}"
            );
            out.containers.push((*id).into());
        }
        let images = docker(&[
            "image",
            "ls",
            "--no-trunc",
            "--format",
            "{{.Repository}}:{{.Tag}} {{.ID}}",
        ])
        .await?;
        for (key, app) in apps {
            for (tag, id) in images.lines().filter_map(|line| line.split_once(' ')) {
                if app.tags.contains(tag)
                    && app.images.get(tag).is_some_and(|expected| expected == id)
                {
                    out.tags.insert(tag.into(), id.into());
                }
            }
            if app.compose {
                let filter = format!("label=com.docker.compose.project={key}");
                let list =
                    docker(&["volume", "ls", "--filter", &filter, "--format", "{{.Name}}"]).await?;
                for name in list.lines().filter(|v| app.volumes.contains(*v)) {
                    let users = docker(&[
                        "ps",
                        "--all",
                        "--no-trunc",
                        "--filter",
                        &format!("volume={name}"),
                        "--quiet",
                    ])
                    .await?;
                    ensure!(
                        users
                            .lines()
                            .all(|id| out.containers.iter().any(|ours| ours == id)),
                        "Том {name} подключён к стороннему контейнеру"
                    );
                    out.volumes.push(name.into());
                }
                let networks = docker(&[
                    "network",
                    "ls",
                    "--filter",
                    &filter,
                    "--format",
                    "{{.Name}}",
                ])
                .await?;
                for name in networks.lines().filter(|v| app.networks.contains(*v)) {
                    let members = docker(&[
                        "network",
                        "inspect",
                        "--format",
                        "{{range $id, $_ := .Containers}}{{$id}} {{end}}",
                        name,
                    ])
                    .await?;
                    ensure!(
                        members
                            .split_whitespace()
                            .all(|id| out.containers.iter().any(|ours| ours == id)),
                        "В сети {name} есть сторонний контейнер"
                    );
                    out.networks.push(name.into());
                }
            }
        }
        Ok(out)
    }
    async fn purge(&self) -> Result<()> {
        for id in &self.containers {
            docker(&["container", "rm", "--force", "--volumes", id]).await?;
        }
        for name in &self.networks {
            docker(&["network", "rm", name]).await?;
        }
        for name in &self.volumes {
            docker(&["volume", "rm", name]).await?;
        }
        crate::containers::remove_release_tags(&self.tags).await?;
        Ok(())
    }
}

fn remove_file(path: &Path) -> Result<()> {
    if regular(path)? {
        fs::remove_file(path)?;
    }
    Ok(())
}
pub(crate) fn check_tree(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
        Ok(meta) => {
            ensure!(
                meta.is_dir(),
                "{} не является обычным каталогом",
                path.display()
            );
            let mounts = fs::read_to_string("/proc/self/mountinfo")?;
            for entry in mounts
                .lines()
                .filter_map(|s| s.split_ascii_whitespace().nth(4))
            {
                ensure!(
                    !Path::new(entry).starts_with(path),
                    "Есть подключённая файловая система в {}. Сначала отключите её",
                    path.display()
                );
            }
        }
    }
    Ok(())
}
pub(crate) fn purge_tree(path: &Path) -> Result<()> {
    check_tree(path)?;
    if path.try_exists()? {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}
async fn remove_unit(name: &str) -> Result<()> {
    let path = Path::new(SYSTEM).join(name);
    if !regular(&path)? {
        return Ok(());
    }
    if name != "arivo-broker@.service" {
        let args = if name == "arivo-cert.service" {
            vec!["stop", name]
        } else {
            vec!["disable", "--now", name]
        };
        output(program("/usr/bin/systemctl").args(args), 60, 8192)
            .await
            .with_context(|| format!("Не удалось остановить {name}"))?;
    }
    fs::remove_file(path)?;
    Ok(())
}
fn account(name: &str, home: &str) -> Result<Option<u32>> {
    let users = fs::read_to_string("/etc/passwd")?;
    let Some(entry) = users
        .lines()
        .find(|line| line.starts_with(&format!("{name}:")))
    else {
        return Ok(None);
    };
    let fields = entry.split(':').collect::<Vec<_>>();
    ensure!(
        fields.get(5) == Some(&home) && fields.get(6) == Some(&"/usr/sbin/nologin"),
        "Учётная запись {name} не соответствует установке Arivo"
    );
    let uid: u32 = fields[2].parse()?;
    ensure!(uid != 0, "Неверный владелец приложения");
    Ok(Some(uid))
}
async fn remove_user(name: &str, home: &str) -> Result<()> {
    if account(name, home)?.is_some() {
        output(program("/usr/sbin/userdel").args(["--", name]), 30, 8192)
            .await
            .with_context(|| format!("Не удалось удалить пользователя {name}"))?;
    }
    Ok(())
}
fn native_path(key: &str) -> PathBuf {
    Path::new("/var/lib").join(key)
}
fn preflight(apps: &BTreeMap<String, App>) -> Result<()> {
    if Path::new(APPS).is_symlink() || Path::new(APPS).try_exists()? {
        root_directory(Path::new(APPS))?
    }
    for (key, app) in apps {
        let unit = Path::new(SYSTEM).join(format!("{key}.service"));
        if unit_owned(&unit, "# Managed by Arivo")? {
            let text = fs::read_to_string(&unit)?;
            ensure!(
                app.native && text.lines().any(|line| line == format!("User={key}")),
                "Для {key} обнаружена чужая служба"
            );
        }
        let work = Path::new(APPS).join(key);
        if work.is_symlink() || work.try_exists()? {
            root_directory(&work)?;
            check_tree(&work)?;
        }
        let data = native_path(key);
        let uid = account(key, "/nonexistent")?;
        if data.is_symlink() || data.try_exists()? {
            check_tree(&data)?;
            ensure!(
                app.native && uid == Some(fs::symlink_metadata(&data)?.uid()),
                "Не удалось подтвердить принадлежность {}",
                data.display()
            );
        }
    }
    Ok(())
}
fn check_gateway() -> Result<()> {
    crate::traefik::check_removal()?;
    for (name, desc) in [
        (
            crate::gateway_tls::SERVICE,
            "Description=Arivo managed gateway certificate renewal",
        ),
        (
            crate::gateway_tls::TIMER,
            "Description=Arivo gateway certificate renewal schedule",
        ),
    ] {
        unit_owned(Path::new(name), desc)?;
    }
    let helper = Path::new(crate::gateway_tls::RENEW_BIN);
    if regular(helper)? {
        root_directory(
            helper
                .parent()
                .context("Нет каталога помощника продления")?,
        )?;
        let receipt = Path::new(ROOT).join("renew.sha256");
        ensure!(
            regular(&receipt)?
                && [helper, receipt.as_path()].into_iter().all(|path| {
                    fs::symlink_metadata(path).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0)
                })
                && fs::read_to_string(receipt)? == crate::util::digest(fs::read(helper)?),
            "Не удалось подтвердить принадлежность помощника продления"
        );
    }
    if !crate::routes::owned_unit() {
        return Ok(());
    }
    unit_owned(
        &Path::new(SYSTEM).join("arivo-caddy.service"),
        "Description=Arivo managed HTTPS gateway",
    )?;
    for (base, file) in [
        ("/etc/arivo-caddy", "Caddyfile"),
        ("/usr/local/lib/arivo", "caddy"),
    ] {
        let dir = Path::new(base);
        if dir.is_symlink() || dir.try_exists()? {
            root_directory(dir)?;
            regular(&dir.join(file))?;
        }
    }
    let path = Path::new("/var/lib/arivo-caddy");
    if path.is_symlink() {
        ensure!(
            matches!(
                fs::read_link(path)?.to_str(),
                Some("private/arivo-caddy" | "/var/lib/private/arivo-caddy")
            ),
            "Проверьте ссылку {}",
            path.display()
        );
    } else {
        check_tree(path)?;
    }
    check_tree(Path::new("/var/lib/private/arivo-caddy"))
}

// Keep the helper and its receipt until installation has succeeded and
// systemd has switched back to the installed executable.
pub(crate) fn retained_lock() -> Result<Option<fs::File>> {
    let marker = Path::new(RETAINED);
    if !regular(marker)? {
        return Ok(None);
    }
    let root = Path::new(ROOT);
    root_directory(root)?;
    let lock = crate::runtime::lock(root)?;
    let meta = fs::symlink_metadata(marker)?;
    ensure!(
        meta.is_file()
            && meta.uid() == 0
            && meta.mode() & 0o077 == 0
            && fs::read_to_string(marker)?.trim() == "Arivo",
        "Не удалось подтвердить отметку сохранённых приложений"
    );
    check_gateway()?;
    Ok(Some(lock))
}

pub(crate) async fn finish_reinstall() -> Result<()> {
    use crate::gateway_tls::{RENEW_BIN, SERVICE, TIMER, schedule};
    let helper = Path::new(RENEW_BIN);
    if regular(helper)? || regular(Path::new(SERVICE))? || regular(Path::new(TIMER))? {
        check_gateway()?;
        schedule(false)
            .await
            .context("Не удалось вернуть штатную службу продления")?;
    }
    remove_file(helper)?;
    remove_file(&Path::new(ROOT).join("renew.sha256"))?;
    remove_file(Path::new(RETAINED))
}

// A rejected candidate can leave a verified binary before any service exists.
// Never infer ownership from a filename or remove a replaced executable.
fn remove_candidate(root: &Path, binary: &Path, unit: &Path) -> Result<()> {
    if unit.is_symlink() || unit.try_exists()? || !binary.try_exists()? || binary.is_symlink() {
        return Ok(());
    }
    if crate::routes::recorded_binary(root, binary)? {
        fs::remove_file(binary)?;
    }
    Ok(())
}

async fn remove_gateway(keep: bool, root: &Path) -> Result<()> {
    remove_candidate(
        root,
        Path::new(crate::routes::PROXY),
        Path::new(crate::routes::UNIT),
    )?;
    remove_candidate(
        root,
        Path::new(crate::traefik::PROXY),
        Path::new(crate::traefik::UNIT),
    )?;
    if keep && crate::routes::preserve_apps(root).await? {
        if Path::new(crate::gateway_tls::SERVICE).is_file() {
            crate::gateway_tls::schedule(true).await?;
        }
        return Ok(());
    }
    remove_unit("arivo-gateway-renew.timer").await?;
    remove_unit("arivo-gateway-renew.service").await?;
    remove_file(Path::new(crate::gateway_tls::RENEW_BIN))?;
    crate::traefik::remove().await?;
    if !crate::routes::owned_unit() {
        return Ok(());
    }
    remove_unit("arivo-caddy.service").await?;
    remove_file(Path::new("/etc/arivo-caddy/Caddyfile"))?;
    remove_file(Path::new("/usr/local/lib/arivo/caddy"))?;
    let path = Path::new("/var/lib/arivo-caddy");
    if path.is_symlink() {
        let target = fs::read_link(path)?;
        ensure!(
            matches!(
                target.to_str(),
                Some("private/arivo-caddy" | "/var/lib/private/arivo-caddy")
            ),
            "Проверьте ссылку {}",
            path.display()
        );
        fs::remove_file(path)?;
    } else {
        purge_tree(path)?;
    }
    purge_tree(Path::new("/var/lib/private/arivo-caddy"))?;
    for p in ["/etc/arivo-caddy", "/usr/local/lib/arivo"] {
        let _ = fs::remove_dir(p);
    }
    Ok(())
}

async fn panel_container(action: &str) -> Result<()> {
    if regular(&Path::new(CONFIG).join("container-id"))? {
        output(
            program("/bin/sh").args([
                "-ec",
                include_str!("../packaging/panel-container.sh"),
                "arivo-panel",
                action,
            ]),
            45,
            8192,
        )
        .await
        .context("Не удалось проверить контейнер панели. Проверьте Docker и имя arivo-panel")?;
    }
    Ok(())
}

pub async fn uninstall(keep: bool, dry_run: bool, yes: bool) -> Result<()> {
    ensure!(crate::install::root(), "Для удаления нужен sudo");
    let root = Path::new(ROOT);
    let config = Path::new(CONFIG);
    let role = config.join("role");
    let installed = regular(&role)?;
    let retained = regular(Path::new(RETAINED))?;
    if !installed && !retained {
        print_line("Установка Arivo не найдена. Изменений нет.")?;
        return Ok(());
    }
    root_directory(root)?;
    crate::netchange::guard(root)?;
    check_tree(root)?;
    check_gateway()?;
    if installed {
        root_directory(config)?;
        let role = fs::read_to_string(role)?;
        ensure!(
            matches!(role.trim(), "panel" | "agent"),
            "Неизвестная роль Arivo"
        );
        ensure!(
            regular(Path::new(BINARY))?,
            "Не найден установленный файл Arivo"
        );
        check_tree(config)?;
        panel_container("check").await?;
        check_tree(Path::new(HOME))?;
        let uid = account("arivo", HOME)?;
        if regular(&config.join("reader-created"))? {
            account("arivo-reader", "/nonexistent")?;
        }
        if Path::new(HOME).try_exists()? {
            ensure!(
                uid == Some(fs::symlink_metadata(HOME)?.uid()),
                "Неизвестный владелец каталога Arivo"
            );
        }
        for (name, marker) in UNITS {
            unit_owned(&Path::new(SYSTEM).join(name), marker)?;
        }
    }
    // Hold the same lock as deploy/cleanup/upgrade. A preview never creates it.
    let path = root.join("deployment.lock");
    let _guard = if regular(&path)? || !dry_run {
        let file = fs::OpenOptions::new()
            .append(true)
            .create(!dry_run)
            .open(path)?;
        file.try_lock()
            .context("Уже идёт развёртывание или обновление. Повторите после завершения.")?;
        Some(file)
    } else {
        None
    };
    crate::netchange::guard(root)?;
    let apps = inventory(&root.join("instances"))?;
    let panel_rules = installed
        && (regular(&config.join("ufw-https"))?
            || regular(&config.join("ufw-http"))?
            || regular(&config.join("ufw-acme"))?
            || crate::routes::firewall::has_receipts(config));
    let keep_gateway = keep
        && (!apps.is_empty()
            || crate::routes::list(root)?
                .values()
                .any(crate::bindings::custom));
    if !keep {
        preflight(&apps)?;
    }
    let objects = if keep {
        Objects::default()
    } else {
        Objects::discover(&apps).await?
    };
    print_line("Arivo · удаление только с этого сервера")?;
    if panel_rules {
        print_line(if keep_gateway {
            "Будет снято только неизменённое правило UFW панели. Правила сайтов и приложений сохранятся."
        } else {
            "Будут сняты только неизменённые правила UFW, добавленные Arivo."
        })?;
    }
    if installed {
        print_line(
            "Будут удалены служба, панель или агент, настройки входа, история, ключи и локальные резервные копии Arivo.",
        )?;
    }
    print_line(if keep {
        "Приложения, их данные и маршруты будут сохранены."
    } else {
        "Приложения Arivo и их данные будут удалены безвозвратно. Для сохранения используйте --keep-apps."
    })?;
    for (key, app) in &apps {
        print_line(format!("  {} · {key}", app.label))?;
    }
    if !keep {
        print_line(format!(
            "Контейнеров {} · сетей {} · томов {} · тегов образов {}",
            objects.containers.len(),
            objects.networks.len(),
            objects.volumes.len(),
            objects.tags.len()
        ))?;
        for vol in &objects.volumes {
            print_line(format!("  Том {vol}"))?;
        }
    }
    print_line(
        "Сторонние сервисы, файлы /srv/arivo/sources и другие VPS останутся без изменений.",
    )?;
    if dry_run {
        return Ok(());
    }
    if !yes {
        ensure!(
            io::stdin().is_terminal(),
            "Нужно подтверждение в терминале. Проверьте --dry-run, затем повторите с --yes."
        );
        write!(io::stdout(), "Для подтверждения напишите DELETE: ")?;
        io::stdout().flush()?;
        let mut reply = String::new();
        io::stdin().read_line(&mut reply)?;
        if reply.trim() != "DELETE" {
            print_line("Отменено. Ничего не удалено.")?;
            return Ok(());
        }
    }

    if panel_rules {
        let report = output(
            program("/bin/sh").args([
                "-ec",
                concat!(
                    include_str!("../packaging/ufw.sh"),
                    "\narivo_ufw_remove https\narivo_ufw_remove http\nif [ \"$1\" = purge ];then arivo_ufw_remove acme; arivo_ufw_prune;fi"
                ),
                "arivo-ufw",
                if keep_gateway { "keep" } else { "purge" },
            ]),
            30,
            128 * 1024,
        )
        .await
        .context("Не удалось сверить правила UFW. Проверьте sudo ufw show added")?;
        let report = String::from_utf8_lossy(&report);
        if !report.trim().is_empty() {
            print_line(report.trim())?;
        }
    }
    if installed {
        for (name, _) in UNITS {
            remove_unit(name).await?;
        }
        panel_container("clean").await?;
    }
    remove_gateway(keep, root).await?;
    if !keep {
        objects.purge().await?;
        for (key, app) in &apps {
            if app.native {
                remove_unit(&format!("{key}.service")).await?;
                purge_tree(&native_path(key))?;
            }
            purge_tree(&Path::new(APPS).join(key))?;
            if app.native || app.docker || app.compose {
                remove_user(key, "/nonexistent").await?;
            }
        }
        let _ = fs::remove_dir(APPS);
    }
    output(program("/usr/bin/systemctl").arg("daemon-reload"), 30, 8192).await?;
    if installed {
        purge_tree(Path::new(HOME))?;
        remove_user("arivo", HOME).await?;
        if Path::new("/etc/arivo/reader-created").exists() {
            remove_user("arivo-reader", "/nonexistent").await?;
        }
    }
    if keep_gateway {
        write_atomic(Path::new(RETAINED), "Arivo\n", 0o600)?;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !matches!(
                entry.file_name().to_str(),
                Some(
                    "instances"
                        | "routes.json"
                        | "kept-apps"
                        | "gateway"
                        | "gateway-ca"
                        | "gateway-local"
                        | "gateway-public"
                        | "served"
                        | "renew.sha256"
                        | "management"
                )
            ) {
                if entry.file_type()?.is_dir() {
                    purge_tree(&entry.path())?;
                } else {
                    fs::remove_file(entry.path())?;
                }
            }
        }
    } else {
        purge_tree(root)?;
    }
    if installed {
        purge_tree(config)?;
        remove_file(Path::new(BINARY))?;
    }
    let _ = fs::remove_dir(crate::runtime::SOURCES);
    let _ = fs::remove_dir("/srv/arivo");
    print_line(if keep {
        "Arivo удалена. Приложения сохранены."
    } else {
        "Arivo и её приложения удалены."
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_manifest_derived_names_and_private_tags_are_owned() -> Result<()> {
        let mut cfg: Config = serde_json::from_value(json!({
            "project":"site", "instance":"prod","method":"docker", "source":"owner/app:latest"
        }))?;
        let key = cfg.runtime();
        let release = "abcdef0123456789abcdef0123456789";
        let mut app = App {
            label: cfg.id(),
            ..Default::default()
        };
        assert!(!generated_name("arivo-reader"));
        assert!(!generated_name("arivo-../../var/lib/other"));
        assert!(
            app.register("arivo-0000000000000000", &cfg, release)
                .is_err()
        );
        assert!(app.register(&key, &cfg, "../release").is_err());
        app.register(&key, &cfg, release)?;
        assert_eq!(app.tags, BTreeSet::from([format!("{key}:abcdef012345")]));
        assert!(!app.tags.contains("owner/app:latest"));
        cfg.repo = "https://example.test/owner/app".into();
        app.register(&key, &cfg, release)?;
        assert_eq!(app.tags, BTreeSet::from([format!("{key}:abcdef012345")]));
        let mut model = json!({
            "services":{"web":{"image":format!("{key}-web:abcdef012345"),
                "labels":{"io.arivo.instance":key,"io.arivo.release":"abcdef012345"}}},
            "volumes":{"data":{}},"networks":{"internal":{}}
        });
        app.compose_assets(&key, release, &model)?;
        assert_eq!(app.volumes, BTreeSet::from([format!("{key}_data")]));
        assert!(app.networks.contains(&format!("{key}_internal")));
        assert!(app.networks.contains(&format!("{key}_default")));
        model["services"]["web"]["image"] = json!("owner/app:latest");
        assert!(app.compose_assets(&key, release, &model).is_err());
        assert!(!app.tags.contains("owner/app:latest"));
        model["services"]["web"]["image"] = json!(format!("{key}-web:abcdef012345"));
        model["services"]["web"]["labels"]["io.arivo.instance"] = json!("another");
        assert!(app.compose_assets(&key, release, &model).is_err());
        Ok(())
    }

    #[test]
    fn remove_only_the_recorded_candidate_without_a_unit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        let stage = root.join("stage");
        let dest = root.join("traefik");
        let unit = root.join("arivo-traefik.service");
        write_atomic(&stage, "signed executable", 0o755)?;
        crate::routes::publish_binary(root, &stage, &dest)?;
        assert!(crate::routes::publish_binary(root, &stage, &dest).is_err());
        fs::write(&unit, "installed")?;
        remove_candidate(root, &dest, &unit)?;
        assert!(dest.exists());
        fs::remove_file(&unit)?;
        remove_candidate(root, &dest, &unit)?;
        assert!(!dest.exists());

        crate::routes::publish_binary(root, &stage, &dest)?;
        write_atomic(&dest, "signed executable", 0o755)?;
        remove_candidate(root, &dest, &unit)?;
        assert_eq!(fs::read_to_string(&dest)?, "signed executable");
        fs::remove_file(&dest)?;
        std::os::unix::fs::symlink(&stage, &dest)?;
        remove_candidate(root, &dest, &unit)?;
        assert!(dest.is_symlink() && stage.exists());
        Ok(())
    }

    #[test]
    fn refuse_symlinks_and_mounts_before_removing_anything() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("unrelated");
        fs::write(&file, b"keep")?;
        let alias = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &alias)?;
        assert!(regular(&alias).is_err());
        assert!(remove_file(&alias).is_err());
        assert!(purge_tree(&alias).is_err());
        assert!(check_tree(Path::new("/proc")).is_err());
        assert!(check_tree(Path::new("/")).is_err());
        assert_eq!(fs::read(&file)?, b"keep");
        Ok(())
    }
}
