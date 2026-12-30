//! Server capabilities are selected by the local administrator only.
//! The unprivileged panel and the agent can inspect this document, never replace it.
use crate::{broker::Task, util::write_atomic};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, IsTerminal, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

const DIR: &str = "/etc/arivo";
const FILE: &str = "permissions.json";

macro_rules! features {
    ($($id:ident, $name:literal, $title:literal, $since:expr;)+) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize, ValueEnum)]
        pub(crate) enum Feature {
            $(#[serde(rename=$name)] #[value(name=$name)] $id,)+
        }
        impl Feature {
            pub fn key(self)-> &'static str { match self { $(Self::$id=>$name,)+ } }
            fn title(self)-> &'static str { match self { $(Self::$id=>$title,)+ } }
            fn since(self)-> (u64,u64,u64) { match self { $(Self::$id=>$since,)+ } }
        }
    };
}

features! {
    Apps, "apps", "Приложения и шаблоны, включая запуск и удаление", (0,1,0);
    Connections, "connections", "Подключения к Git и реестрам образов", (0,4,0);
    GitWrite, "git-write", "Запись изменений зависимостей в отдельную ветку Git", (0,11,2);
    Backups, "backups", "Резервные копии и тестовое восстановление", (0,7,0);
    Migration, "migration", "Передача приложения и данных между узлами", (0,14,0);
    Logs, "logs", "Чтение журналов сервера и служб", (0,1,0);
    Requests, "requests", "Сбор обращений к панели и сайтам", (0,6,0);
    Packages, "packages", "Установка и обновление системных пакетов", (0,8,0);
    Services, "services", "Управление службами и внешними контейнерами", (0,1,0);
    Network, "network", "Сеть, домены, прокси и публикация портов", (0,1,0);
    Firewall, "firewall", "Изменение правил межсетевого экрана UFW", (0,1,0);
    Ssh, "ssh", "Временный доступ по SSH", (0,12,0);
    SshAdmin, "ssh-admin", "Настройки SSH, ключи без ограничения срока и завершение сеансов", (0,18,0);
    SshPassword, "ssh-password", "Смена паролей управляемых пользователей Linux", (0,18,0);
    SshMfa, "ssh-mfa", "Двухфакторный вход SSH (также нужны настройки SSH)", (0,18,0);
    SshProtection, "ssh-protection", "Защита SSH и блокировки Fail2ban", (0,18,0);
    SshTerminal, "ssh-terminal", "Веб-терминал SSH для обычных пользователей Linux", (0,18,0);
    LinuxUsers, "linux-users", "Управление пользователями и группами Linux", (0,12,1);
    Clients, "clients", "Доступ клиентов VPN и прокси", (0,17,0);
    Mount, "mount", "Монтирование подготовленных разделов", (0,10,0);
    Cleanup, "cleanup", "Удаление выбранных данных при очистке", (0,1,0);
    HostCleanup, "host-cleanup", "Обслуживание журнала systemd, файлов журналов и кэша сервера", (0,18,0);
    Reboot, "reboot", "Перезагрузка сервера", (0,8,0);
    Updates, "updates", "Установка версий панели и агента", (0,1,0);
    Rollback, "rollback", "Ручной возврат версии панели и агента", (0,1,0);
    DpkgRecovery, "dpkg-recovery", "Завершение настройки всех распакованных пакетов dpkg (также нужны пакеты)", (0,18,1);
    AutoDeploy, "auto-deploy", "Автодеплой по одобренной конфигурации", (0,1,0);
    AutoCleanup, "auto-cleanup", "Автоочистка по расписанию", (0,17,0);
    AutoRestart, "auto-restart", "Автоперезапуск по правилам", (0,17,0);
    UnlimitedWrites, "unlimited-writes", "Бессрочные ключи API и MCP с правом записи", (0,17,0);
    ComposeLink, "compose-link", "Сверка файлов и привязка внешнего Compose без запуска", (0,19,0);
    AppDeploy, "app-deploy", "Установка и обновление приложений без удаления", (0,19,0);
    AppLogs, "app-logs", "Журналы приложений Arivo и их сборок", (0,19,0);
    AppBackups, "app-backups", "Ручные копии приложений и тестовая проверка", (0,19,0);
    Monitoring, "monitoring", "Запись истории нагрузки без управления службами", (0,19,0);
}

#[derive(ValueEnum, Clone, Copy, Debug, Default)]
pub enum Profile {
    #[default]
    Observe,
    Basic,
    Apps,
    Manual,
    All,
}

#[derive(Args, Default, Clone, Debug)]
pub struct Choice {
    /// Fresh panels default to basic, agents to observe. Explicit flags start from observe unless a profile is selected.
    #[arg(long, value_enum)]
    profile: Option<Profile>,
    /// Enable selected features on this server (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    enable: Vec<Feature>,
    /// Disable selected features on this server (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    disable: Vec<Feature>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    schema: u8,
    enabled: BTreeSet<Feature>,
    review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
}

impl Feature {
    // Pre-existing grants keep their original capabilities. A narrower
    // grant must never satisfy a request for the entire feature.
    fn broader(self) -> Option<Self> {
        match self {
            Self::AppDeploy => Some(Self::Apps),
            Self::AppLogs => Some(Self::Logs),
            Self::AppBackups => Some(Self::Backups),
            Self::Monitoring => Some(Self::Services),
            _ => None,
        }
    }

    fn manual(self) -> bool {
        !matches!(
            self,
            Self::AutoDeploy | Self::AutoCleanup | Self::AutoRestart | Self::UnlimitedWrites
        )
    }
}

impl Profile {
    fn selected(self) -> BTreeSet<Feature> {
        use Feature::*;
        match self {
            Self::Observe => BTreeSet::new(),
            Self::Basic => {
                BTreeSet::from([AppDeploy, Connections, AppLogs, AppBackups, Monitoring])
            }
            Self::Apps => BTreeSet::from([Apps, Connections, Backups, Logs]),
            Self::All => Feature::value_variants().iter().copied().collect(),
            Self::Manual => Feature::value_variants()
                .iter()
                .copied()
                .filter(|f| f.manual())
                .collect(),
        }
    }
}

impl Choice {
    fn explicit(&self) -> bool {
        self.profile.is_some() || !self.enable.is_empty() || !self.disable.is_empty()
    }
    fn apply(&self, mut limits: Limits) -> Result<Limits> {
        if let Some(profile) = self.profile {
            limits.enabled = profile.selected();
        }
        for f in &self.disable {
            limits.disable(*f);
        }
        for f in &self.enable {
            ensure!(
                !self
                    .disable
                    .iter()
                    .any(|d| d == f || d.broader() == Some(*f)),
                "Разрешение {} одновременно включено и выключено",
                f.key()
            );
            limits.enabled.insert(*f);
        }
        limits.review = false;
        Ok(limits)
    }
}

impl Limits {
    fn observe() -> Self {
        Self {
            schema: 4,
            enabled: BTreeSet::new(),
            review: false,
            previous: None,
        }
    }

    fn legacy(version: Option<&str>) -> Self {
        let mut limits = Self {
            review: true,
            ..Self::observe()
        };
        if let Some(version) = version
            && let Ok(v) = semver::Version::parse(version)
            && (v.major, v.minor, v.patch) < (0, 17, 0)
        {
            limits.previous = Some(version.to_owned());
            limits.enabled.extend(
                Feature::value_variants()
                    .iter()
                    .copied()
                    .filter(|f| f.since() <= (v.major, v.minor, v.patch)),
            );
        }
        limits
    }

    fn disable(&mut self, f: Feature) {
        // --profile all --disable logs must also revoke application logs.
        // An explicitly re-enabled narrower permission is applied afterwards.
        self.enabled
            .retain(|g| *g != f && g.broader() != Some(f) && f.broader() != Some(*g));
    }

    fn grants(&self, f: Feature) -> bool {
        self.enabled.contains(&f)
            || f.broader()
                .is_some_and(|parent| self.enabled.contains(&parent))
    }

    pub(crate) fn require(&self, f: Feature) -> Result<()> {
        ensure!(
            self.grants(f),
            "На этом сервере отключено «{}». Локальный администратор может разрешить действие командой sudo arivo settings --enable {}",
            f.title(),
            f.key()
        );
        Ok(())
    }

    fn gate(&self, task: &Task) -> Result<()> {
        use Feature::*;
        if let Task::Cleanup { rules, .. }
        | Task::SelectedCleanup { rules, .. }
        | Task::AutoCleanup { rules, .. } = task
            && rules.host_files()
        {
            self.require(HostCleanup)?;
        }
        match task {
            Task::Migration { .. } => self.require(Migration),
            Task::ComposeReview { .. } => self.require(ComposeLink),
            Task::DockerLogs {
                instance: Some(_), ..
            } => self.require(AppLogs),
            Task::Logs { .. }
            | Task::CheckLog { .. }
            | Task::LogHistory { .. }
            | Task::ExportLogs { .. }
            | Task::DockerLogs { .. } => self.require(Logs),
            Task::Deploy {
                config,
                automatic_from,
                ..
            } => {
                self.require(AppDeploy)?;
                if automatic_from.is_some() {
                    self.require(AutoDeploy)?;
                }
                if config.publish != 0
                    || !config.domains.is_empty()
                    || config.direct_public
                    || config.dns.is_some()
                    || config.ports.iter().any(|p| p.public)
                {
                    self.require(Network)?;
                }
                Ok(())
            }
            Task::Bind { .. } => {
                self.require(AppDeploy)?;
                self.require(Network)
            }
            Task::RemoveInstance { .. }
            | Task::FinishRemoval { .. }
            | Task::Lifecycle {
                action: crate::deploy::Change::Remove,
                ..
            } => self.require(Apps),
            Task::Lifecycle { .. } | Task::RecipeUpdate { .. } | Task::DependencyUpdate { .. } => {
                self.require(AppDeploy)
            }
            Task::SourceAccess { action, .. } => match action.as_str() {
                "expire" | "list" => Ok(()),
                _ => self.require(Connections),
            },
            Task::DependencyEdit { publish: true, .. } => {
                self.require(Connections)?;
                self.require(GitWrite)
            }
            Task::Backup { action, data, .. }
                if matches!(
                    action.as_str(),
                    "backup-save" | "backup-refresh" | "backup-create" | "backup-verify"
                ) && data.get("start_before").is_none()
                    && data["keep"] != true =>
            {
                self.require(AppBackups)
            }
            Task::Backup { action, .. } if action != "backup-status" => self.require(Backups),
            Task::Packages { action, .. } => match action.as_str() {
                "server-reboot" => self.require(Reboot),
                "package-configure-checked"
                | "package-configure-checked-plan"
                | "package-configure"
                | "package-configure-plan" => {
                    self.require(Packages)?;
                    self.require(DpkgRecovery)
                }
                "package-list"
                | "system-boot"
                | "package-install-plan"
                | "package-upgrade-plan" => Ok(()),
                _ => self.require(Packages),
            },
            Task::ServiceControl { operation, .. }
                if *operation != crate::external::Operation::Check =>
            {
                self.require(Services)
            }
            Task::Systemd { action, .. } if action != "unit-info" && action != "unit-plan" => {
                self.require(Services)
            }
            Task::AllowRestart { .. } | Task::Restart { .. } => self.require(Services),
            Task::Network { action, .. } => match action.as_str() {
                "ports"
                | "ports-preview"
                | "proxy"
                | "proxy-ca"
                | "proxy-preview"
                | "route-check"
                | "ports-cancel"
                | "proxy-cancel"
                | "network-rollback-log" => Ok(()),
                "ports-apply" | "ports-confirm" => self.require(Firewall),
                _ => self.require(Network),
            },
            Task::RouteFirewall {
                confirmation: Some(_),
                ..
            } => self.require(Firewall),
            Task::PrivateAccess { .. } | Task::PanelDomain { .. } | Task::RetryHttps { .. } => {
                self.require(Network)
            }
            Task::SshTerminal(_) => self.require(SshTerminal),
            Task::SshAccess { action, .. } => match action.as_str() {
                "ssh-users" | "ssh-access" | "ssh-plan" | "ssh-config-revert"
                | "ssh-mfa-revert" => Ok(()),
                "ssh-apply" => self.require(Ssh),
                "ssh-protection"
                | "ssh-protection-sample"
                | "ssh-protection-plan"
                | "ssh-protection-apply" => self.require(SshProtection),
                "ssh-password-plan" | "ssh-password-apply" => {
                    self.require(LinuxUsers)?;
                    self.require(SshPassword)
                }
                "ssh-admin-access" | "ssh-key-plan" | "ssh-key-apply" | "ssh-session-plan"
                | "ssh-session-apply" | "ssh-config" | "ssh-config-plan" | "ssh-config-apply"
                | "ssh-config-confirm" | "ssh-diagnose" => self.require(SshAdmin),
                "ssh-mfa-plan" | "ssh-mfa-apply" | "ssh-mfa-confirm" => {
                    self.require(SshAdmin)?;
                    self.require(SshMfa)
                }
                _ => anyhow::bail!("Неизвестное действие SSH"),
            },
            Task::LinuxAccounts { action, .. }
                if action == "linux-account-apply" || action == "linux-account-delete" =>
            {
                self.require(LinuxUsers)
            }
            Task::ClientAccess { .. } => self.require(Clients),
            Task::Disks { action, .. } if action == "disk-mount" => self.require(Mount),
            Task::Cleanup {
                confirm: Some(_), ..
            }
            | Task::SelectedCleanup {
                confirm: Some(_), ..
            } => self.require(Cleanup),
            Task::AutoCleanup { .. } => {
                self.require(Cleanup)?;
                self.require(AutoCleanup)
            }
            Task::AutoRestart { .. } => {
                self.require(Services)?;
                self.require(AutoRestart)
            }
            Task::Observe { settings, .. } if *settings != Some(false) => self.require(Requests),
            Task::Update { action, .. } => match action {
                crate::update::Op::Status | crate::update::Op::Check => Ok(()),
                crate::update::Op::Apply => self.require(Updates),
                crate::update::Op::Rollback => self.require(Rollback),
            },
            // Inspection, dry runs, existing route reconciliation and recovery remain available.
            Task::Permissions
            | Task::Disks { .. }
            | Task::SelectedCleanup { .. }
            | Task::Systemd { .. }
            | Task::Diagnosis { .. }
            | Task::DnsOptions { .. }
            | Task::MonitorSites
            | Task::Infrastructure
            | Task::LinuxAccounts { .. }
            | Task::Advisories { .. }
            | Task::PersonalPreview { .. }
            | Task::DependencyEdit { publish: false, .. }
            | Task::Dependencies { .. }
            | Task::ApplicationUpdate { .. }
            | Task::Backup { .. }
            | Task::Observe { .. }
            | Task::Software
            | Task::Inventory { .. }
            | Task::DockerEvents { .. }
            | Task::DeploymentIndex
            | Task::PendingRemovals
            | Task::DeployTools { .. }
            | Task::ReadDeployment { .. }
            | Task::SystemUnits
            | Task::BootSources { .. }
            | Task::Routes
            | Task::RefreshRoutes
            | Task::GatewayPeer { .. }
            | Task::CheckLocalDomain { .. }
            | Task::HostSpace
            | Task::Cleanup { .. }
            | Task::PortStatus { .. }
            | Task::ProjectVersion { .. }
            | Task::ServiceControl { .. }
            | Task::Preview { .. }
            | Task::CheckInstance { .. }
            | Task::CheckWorkerSource { .. }
            | Task::SourceFiles { .. }
            | Task::Detect { .. }
            | Task::Security
            | Task::RouteFirewall { .. } => Ok(()),
        }
    }
}

pub fn allowed(public: &Value, feature: Feature) -> bool {
    public["enabled"].as_array().is_some_and(|list| {
        list.iter().any(|id| {
            id == feature.key() || feature.broader().is_some_and(|parent| id == parent.key())
        })
    })
}
/// Narrow the advertised operations. The broker always checks the live
/// permissions again, including fields that depend on the precise request.
pub fn advertised(node: &Value, op: &crate::permission::Op) -> bool {
    let access = &node["snapshot"]["privileges"];
    if !access["enabled"].is_array() {
        return true;
    }
    use Feature::*;
    let permission = match op.name {
        "client-list" | "client-plan" | "client-issue" | "client-user" | "client-revoke" => Clients,
        "remove-instance" => Apps,
        "deploy" | "lifecycle" | "template-apply" | "catalog-apply" | "dependency-apply" => {
            AppDeploy
        }
        "dependency-branch" => return allowed(access, Connections) && allowed(access, GitWrite),
        "bind-domains" => return allowed(access, AppDeploy) && allowed(access, Network),
        "log-export" | "service-log-export" | "service-log-read" | "docker-logs" => AppLogs,
        "migration-start" => Migration,
        "backup-create" | "backup-save" | "backup-refresh" | "backup-verify" => AppBackups,
        "backup-discard" => Backups,
        "service-config" => Monitoring,
        "unit-apply" | "service-restart" | "service-control" => Services,
        "package-refresh" | "package-install" | "package-upgrade" => Packages,
        "server-reboot" => Reboot,
        "ports-apply" | "ports-confirm" | "route-firewall" => Firewall,
        "proxy-apply" | "proxy-confirm" | "route-save" | "route-delete" | "retry-https"
        | "access-stage" | "access-lan" | "access-domain" | "access-mode" | "access-ip" => Network,
        "linux-account-apply" | "linux-account-delete" => LinuxUsers,
        "ssh-apply" => Ssh,
        "disk-mount" => Mount,
        "rollback-panel" => Rollback,
        "cleanup-run" => Cleanup,
        "system-update" => return allowed(access, Updates) || allowed(access, Rollback),
        _ => return true,
    };
    allowed(access, permission)
}

pub fn check(public: &Value, feature: Feature) -> Result<()> {
    let other = match feature {
        Feature::SshPassword => Some(Feature::LinuxUsers),
        Feature::SshMfa => Some(Feature::SshAdmin),
        Feature::AutoDeploy => Some(Feature::AppDeploy),
        Feature::AutoCleanup => Some(Feature::Cleanup),
        Feature::AutoRestart => Some(Feature::Services),
        _ => None,
    };
    let missing = std::iter::once(feature)
        .chain(other)
        .filter(|f| !allowed(public, *f))
        .map(Feature::key)
        .collect::<Vec<_>>();
    ensure!(
        missing.is_empty(),
        "На этом сервере требуется локальное разрешение. Выполните sudo arivo settings --enable {}",
        missing.join(",")
    );
    Ok(())
}

fn owned(path: &Path, dir: bool) -> Result<fs::Metadata> {
    let stat = fs::symlink_metadata(path)?;
    ensure!(
        stat.uid() == 0
            && stat.mode() & 0o022 == 0
            && if dir { stat.is_dir() } else { stat.is_file() },
        "Проверьте владельца и права доступа к {}",
        path.display()
    );
    Ok(stat)
}
fn read(dir: &Path) -> Result<Option<Limits>> {
    let path = dir.join(FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let metadata = owned(&path, false)?;
    ensure!(
        metadata.len() <= 8192 && metadata.mode() & 0o077 == 0,
        "Файл разрешений должен быть доступен только root"
    );
    let policy: Limits =
        serde_json::from_slice(&fs::read(path)?).context("Проверьте локальный файл разрешений")?;
    Ok(Some(upgrade_schema(policy)?))
}

// Keep the file byte-for-byte until a local administrator saves settings.
// A file from an older release must never grant newer rights implicitly.
fn upgrade_schema(mut policy: Limits) -> Result<Limits> {
    match policy.schema {
        1 => {
            policy.enabled.retain(|f| f.since() < (0, 18, 0));
            if !policy.review {
                policy.previous = Some("0.17.x".into());
            }
            policy.review = true;
        }
        2 => {
            policy.enabled.remove(&Feature::HostCleanup);
            if !policy.review {
                policy.previous = Some("0.18.0-rc.1".into());
            }
            policy.review = true;
        }
        3 => {
            if !policy.review {
                policy.previous = Some("0.18.x".into());
            }
            policy.review = true;
        }
        4 => return Ok(policy),
        _ => anyhow::bail!("Неподдерживаемый формат локальных разрешений"),
    }
    // A previous file can contain only the grants known to its own schema.
    policy.enabled.remove(&Feature::DpkgRecovery);
    policy.enabled.retain(|f| f.since() < (0, 19, 0));
    policy.schema = 4;
    Ok(policy)
}

fn installed_version(bin: &Path) -> Option<String> {
    // Query only an existing locally installed root-owned binary, never a path
    // supplied by the panel, a project, or an external update manifest.
    let parent = bin.parent()?;
    owned(parent, true).ok()?;
    let stat = owned(bin, false).ok()?;
    if stat.mode() & 0o111 == 0 {
        return None;
    }
    let out = std::process::Command::new(bin)
        .env_clear()
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let version = std::str::from_utf8(&out.stdout)
        .ok()?
        .trim()
        .strip_prefix("arivo ")?;
    semver::Version::parse(version).ok().map(|v| v.to_string())
}
fn persist(dir: &Path, limits: &Limits) -> Result<()> {
    if dir == Path::new(DIR) {
        ensure!(
            !crate::update::reinstall::interrupted(Path::new(crate::gateway::ROOT)),
            "Прерван возврат переустановки. Сначала сверьте состояние Arivo и локальные разрешения"
        );
    }
    write_atomic(&dir.join(FILE), serde_json::to_vec_pretty(limits)?, 0o600)
}

fn maintained(dir: &Path) -> Result<Limits> {
    if let Some(value) = read(dir)? {
        return Ok(value);
    }
    let root = Path::new(crate::gateway::ROOT);
    // The pre-0.17 updater publishes its saved binary only after the new
    // service starts. Never persist an older or unknown version mid-switch.
    let changing = fs::read(root.join("update-state.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|v| v["state"] == "switching");
    if changing || !dir.join("role").is_file() {
        return Ok(Limits::legacy(None));
    }
    let old = installed_version(&root.join("previous/arivo"));
    let limits = Limits::legacy(old.as_deref());
    if limits.previous.is_some() {
        persist(dir, &limits)?;
    }
    Ok(limits)
}

fn current() -> Result<Limits> {
    let dir = Path::new(DIR);
    owned(dir, true)?;
    if let Some(limits) = read(dir)? {
        return Ok(limits);
    }
    let lock = fs::File::open(dir)?;
    lock.lock()?;
    maintained(dir)
}

pub(crate) fn public() -> Value {
    current().map_or_else(
        |_| json!({"review":true,"error":true,"enabled":[]}),
        |s| json!(s),
    )
}

pub(crate) fn authorize(task: &Task) -> Result<()> {
    // Invalid settings fail closed for changes. Preserve login, health checks,
    // passive discovery and local recovery even if the file needs repair.
    if Limits::observe().gate(task).is_ok() {
        return Ok(());
    }
    current()
        .context("Не удалось прочитать разрешения сервера. Выполните sudo arivo settings --show")?
        .gate(task)
}

pub(crate) async fn authorize_broker(root: &Path, task: &Task) -> Result<()> {
    let source = match task {
        Task::Logs { target }
        | Task::CheckLog { target }
        | Task::LogHistory { target, .. }
        | Task::ExportLogs { target, .. } => target,
        _ => return authorize(task),
    };
    let policy = current()
        .context("Не удалось прочитать разрешения сервера. Выполните sudo arivo settings --show")?;
    if policy.grants(Feature::Logs) {
        return Ok(());
    }
    if matches!(source.as_str(), "server:journal" | "panel:arivo")
        || source.starts_with("systemd:") && !source.starts_with("systemd:arivo-")
    {
        return policy.require(Feature::Logs);
    }
    policy.require(Feature::AppLogs)?;
    crate::runtime::app_log(root,source).await.context("Не удалось подтвердить журнал приложения Arivo. Обновите список. Для журналов внешних служб требуется sudo arivo settings --enable logs")
}

fn list(out: &mut impl Write, policy: &Limits) -> Result<()> {
    writeln!(out, "Разрешения на этом сервере")?;
    if policy.review {
        if let Some(version) = &policy.previous {
            writeln!(
                out,
                "Сохранены разрешения версии {version}. Проверьте список и сохраните выбор."
            )?;
        } else {
            writeln!(
                out,
                "Сверьте разрешения. Новые возможности отключены до явного выбора."
            )?;
        }
    }
    for (i, f) in Feature::value_variants().iter().enumerate() {
        let mark = if policy.grants(*f) { "x" } else { " " };
        if *f == Feature::AutoDeploy {
            writeln!(out, "Автоматизация и бессрочная запись")?;
        } else if *f == Feature::ComposeLink {
            writeln!(out, "Отдельные возможности приложений и наблюдения")?;
        }
        write!(
            out,
            "{:>2}. [{mark}] {}  (--enable {})",
            i + 1,
            f.title(),
            f.key()
        )?;
        if let Some(full) = f.broader() {
            write!(out, " · входит в {}", full.key())?;
        }
        writeln!(out)?;
    }
    Ok(())
}

fn choose(reader: &mut impl BufRead, out: &mut impl Write, mut limits: Limits) -> Result<Limits> {
    writeln!(
        out,
        "\nВыберите, чем сможет управлять Arivo. Без разрешений доступны вход и наблюдение. Разрешения хранятся на сервере. Изменить их можно через sudo arivo settings."
    )?;
    let mut expanded = limits.review
        || (!limits.enabled.is_empty() && limits.enabled != Profile::Basic.selected());
    loop {
        if expanded {
            list(out, &limits)?;
        }
        writeln!(
            out,
            "Разрешено действий · {} из {}",
            Feature::value_variants()
                .iter()
                .filter(|f| limits.grants(**f))
                .count(),
            Feature::value_variants().len()
        )?;
        if limits.enabled == Profile::Basic.selected() {
            writeln!(out, "{BASIC_SUMMARY}")?;
        }
        if limits.enabled.contains(&Feature::SshTerminal) {
            writeln!(
                out,
                "Владелец сможет открыть терминал SSH через HTTPS после входа в Linux. Управление SSH может изменить способы входа."
            )?;
        }
        if limits.enabled.contains(&Feature::UnlimitedWrites) {
            writeln!(
                out,
                "Внимание! Владелец сможет выдавать бессрочные ключи с записью. По умолчанию новые ключи действуют 90 дней."
            )?;
        }
        write!(
            out,
            "\n  b — Базовые возможности панели\n  0 — Только наблюдение\n  p — Приложения с удалением, подключения, копии и все журналы\n  m — Все ручные действия\n  a — Разрешить всё, включая автоматизацию и бессрочную запись по API и MCP\n  c — Настроить по пунктам   q — Отменить\nEnter — сохранить текущий выбор > "
        )?;
        out.flush()?;
        let mut line = String::new();
        ensure!(
            reader.read_line(&mut line)? > 0,
            "Ввод прерван. Изменения не сохранены"
        );
        match line.trim().to_ascii_lowercase().as_str() {
            "" => {
                limits.review = false;
                return Ok(limits);
            }
            "0" => limits.enabled.clear(),
            "b" => limits.enabled = Profile::Basic.selected(),
            "p" => limits.enabled = Profile::Apps.selected(),
            "m" => limits.enabled = Profile::Manual.selected(),
            "a" | "all" => limits.enabled = Profile::All.selected(),
            "c" => {
                expanded = true;
                writeln!(
                    out,
                    "Для переключения введите номера через пробел. Если разрешение входит в более широкое, отключение одного снимает оба. Для перехода на узкое разрешение сначала снимите широкое, затем выберите узкое."
                )?;
            }
            "q" => bail!("Отменено. Изменения не сохранены"),
            _ if !expanded => writeln!(out, "Выберите b, 0, p, m, a, c или q.")?,
            _ => {
                let requested = line
                    .trim()
                    .split([',', ' ', '\t'])
                    .filter(|s| !s.is_empty())
                    .map(|n| {
                        let i = n.parse::<usize>().ok()?.checked_sub(1)?;
                        Feature::value_variants().get(i).copied()
                    })
                    .collect::<Option<BTreeSet<_>>>();
                if let Some(items) = requested.filter(|s| !s.is_empty()) {
                    // Evaluate a group of toggles against the displayed selection.
                    let (remove, add): (Vec<_>, Vec<_>) =
                        items.into_iter().partition(|f| limits.grants(*f));
                    limits.enabled.extend(add);
                    for f in remove {
                        limits.disable(f);
                    }
                } else {
                    writeln!(out, "Номер не найден. Проверьте список и повторите выбор.")?
                }
            }
        }
    }
}

const BASIC_SUMMARY: &str = "Базовый профиль · basic
Сразу доступны     · установка и обновление приложений, Git и реестры, журналы приложений, ручные копии и мониторинг.
Проверьте вручную  · параметры запуска, возможный простой и срок хранения копий.
Нужны отдельные разрешения · публикация, удаление приложений, управление внешними службами, системные журналы, SSH, пакеты ОС и автоматизация.";

fn initial_policy(args: &Choice, existing: bool, agent: bool) -> Limits {
    let mut initial = Limits::observe();
    if !existing && !agent && !args.explicit() {
        initial.enabled = Profile::Basic.selected();
    }
    initial
}

pub(crate) fn installation(args: Choice, existing: bool, agent: bool) -> Result<String> {
    let dir = Path::new(DIR);
    if dir.try_exists()? {
        owned(dir, true)?;
    }
    let prior = read(dir)?;
    if prior.is_some() || existing && dir.join("role").is_file() {
        if args.explicit() {
            eprintln!(
                "Повторная установка сохраняет разрешения. Для изменения выполните sudo arivo settings."
            );
        }
        if prior.is_some() {
            return Ok(String::new());
        }
        let old = installed_version(Path::new("/usr/local/bin/arivo"));
        return Ok(serde_json::to_string(&Limits::legacy(old.as_deref()))?);
    }
    let initial = initial_policy(&args, existing, agent);
    let interactive = !args.explicit() && std::io::stdin().is_terminal();
    let policy = if interactive {
        choose(
            &mut std::io::stdin().lock(),
            &mut std::io::stdout().lock(),
            initial,
        )?
    } else {
        args.apply(initial)?
    };
    if !interactive && policy.enabled == Profile::Basic.selected() {
        eprintln!("{BASIC_SUMMARY}");
    }
    if policy.enabled.is_empty() {
        eprintln!("Разрешено только наблюдение. Для управления выполните sudo arivo settings.");
    }
    if policy.enabled.contains(&Feature::UnlimitedWrites) {
        eprintln!(
            "Разрешена выдача бессрочных ключей с записью. Новые ключи по умолчанию действуют 90 дней."
        );
    }
    Ok(serde_json::to_string(&policy)?)
}

pub(crate) fn settings(args: Choice, show: bool) -> Result<()> {
    ensure!(
        crate::install::root(),
        "Запустите sudo arivo settings на нужном сервере"
    );
    let dir = Path::new(DIR);
    owned(dir, true)?;
    owned(&dir.join("role"), false).context("Arivo ещё не установлен")?;
    ensure!(
        !show || !args.explicit(),
        "Для просмотра используйте --show без параметров изменения"
    );
    let lock = fs::File::open(dir)?;
    lock.lock()?;
    let saved = maintained(dir)?;
    let mut out = std::io::stdout().lock();
    if show || !args.explicit() && !std::io::stdin().is_terminal() {
        return list(&mut out, &saved);
    }
    let interactive = !args.explicit();
    let next = if interactive {
        drop(lock);
        let choice = choose(&mut std::io::stdin().lock(), &mut out, saved.clone())?;
        let lock = fs::File::open(dir)?;
        lock.lock()?;
        ensure!(
            serde_json::to_vec(&maintained(dir)?)? == serde_json::to_vec(&saved)?,
            "Разрешения уже изменились. Откройте настройки заново"
        );
        persist(dir, &choice)?;
        choice
    } else {
        let choice = args.apply(saved)?;
        persist(dir, &choice)?;
        choice
    };
    list(&mut out, &next)?;
    writeln!(
        out,
        "Сохранено. Разрешения применяются к следующим действиям. Уже начатые операции продолжаются."
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/basic_permissions.rs"]
mod basic_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use Feature::*;

    #[test]
    fn install_choices_offer_all_and_allow_individual_exceptions() -> Result<()> {
        let baseline = Limits::observe();
        let mut output = Vec::new();
        let all = choose(&mut &b"a\n\n"[..], &mut output, baseline.clone())?;
        let offered = Feature::value_variants()
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        assert_eq!(all.enabled, offered);
        assert!(String::from_utf8(output)?.contains("Разрешить всё"));
        assert_eq!(Profile::All.selected(), offered);
        assert!(Profile::Manual.selected().is_disjoint(&BTreeSet::from([
            UnlimitedWrites,
            AutoDeploy,
            AutoRestart,
            AutoCleanup
        ])));
        assert!(Profile::Observe.selected().is_empty());
        assert_eq!(
            Profile::Apps.selected(),
            BTreeSet::from([Apps, Connections, Backups, Logs])
        );
        let except = Choice {
            profile: Some(Profile::All),
            disable: vec![Reboot, UnlimitedWrites],
            ..Choice::default()
        }
        .apply(baseline.clone())?;
        assert!(!except.enabled.contains(&Reboot) && !except.enabled.contains(&UnlimitedWrites));
        assert!(except.enabled.contains(&Clients));
        let custom = choose(&mut &b"c\n1 2\n2\n\n"[..], &mut vec![], baseline.clone())?;
        assert_eq!(custom.enabled, BTreeSet::from([Apps]));
        assert!(choose(&mut &b"q\n"[..], &mut vec![], baseline.clone()).is_err());
        assert!(choose(&mut &b"a\n"[..], &mut vec![], baseline.clone()).is_err());
        assert!(
            Choice {
                enable: vec![Ssh],
                disable: vec![Ssh],
                ..Choice::default()
            }
            .apply(baseline)
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn dpkg_recovery_requires_both_explicit_grants_after_upgrade() -> Result<()> {
        let task = |action: &str| Task::Packages {
            action: action.to_owned(),
            data: Value::Null,
        };
        for schema in 1..=3 {
            let mut old = Limits::observe();
            old.schema = schema;
            old.enabled = Profile::All.selected();
            let upgraded = upgrade_schema(old)?;
            assert!(upgraded.review);
            assert_eq!(upgraded.schema, 4);
            assert!(!upgraded.enabled.contains(&DpkgRecovery));
            upgraded.gate(&task("package-upgrade-checked"))?;
            upgraded.gate(&task("package-list"))?;
            for action in [
                "package-configure-checked-plan",
                "package-configure-checked",
            ] {
                let request = task(action);
                assert!(
                    upgraded
                        .gate(&request)
                        .unwrap_err()
                        .to_string()
                        .contains("dpkg-recovery")
                );
                let mut approved = Choice {
                    enable: vec![DpkgRecovery],
                    ..Default::default()
                }
                .apply(upgraded.clone())?;
                approved.gate(&request)?;
                approved.enabled.remove(&Packages);
                assert!(
                    approved
                        .gate(&request)
                        .unwrap_err()
                        .to_string()
                        .contains("packages")
                );
            }
        }
        Ok(())
    }

    #[test]
    fn host_cleanup_needs_an_explicit_grant_in_addition_to_removal_rights() -> Result<()> {
        let mut old = Limits::observe();
        old.schema = 2;
        old.enabled = Profile::All.selected();
        let upgraded = upgrade_schema(old)?;
        assert!(upgraded.review && upgraded.enabled.contains(&Cleanup));
        assert!(upgraded.require(HostCleanup).is_err());
        let task = |confirm| Task::Cleanup {
            rules: serde_json::from_value(json!({"server":{"journal":14}})).unwrap(),
            confirm,
        };
        assert!(upgraded.gate(&task(None)).is_err());
        let mut chosen = Limits::observe();
        chosen.enabled.insert(HostCleanup);
        chosen.gate(&task(None))?;
        assert!(chosen.gate(&task(Some("checked".into()))).is_err());
        chosen.enabled.insert(Cleanup);
        chosen.gate(&task(Some("checked".into())))?;
        Ok(())
    }
    #[test]
    fn upgrades_preserve_known_permissions_and_do_not_grant_new_actions() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let fake = scratch.path().join("not-a-trusted-program");
        fs::write(&fake, "untrusted")?;
        assert!(installed_version(&fake).is_none());
        let mut malformed = Limits::observe();
        malformed.schema = 99;
        persist(scratch.path(), &malformed)?;
        assert!(read(scratch.path()).is_err());
        let old = Limits::legacy(Some("0.3.3"));
        assert!(old.review && old.enabled.contains(&Apps));
        assert!(!old.enabled.contains(&Packages) && !old.enabled.contains(&Migration));
        let rc = Limits::legacy(Some("0.14.0-rc.1"));
        assert!(rc.review && rc.enabled.contains(&Migration) && rc.enabled.contains(&LinuxUsers));
        for feature in [Clients, AutoCleanup, AutoRestart, UnlimitedWrites] {
            assert!(rc.require(feature).is_err());
        }
        let configured = Choice {
            enable: vec![Clients],
            ..Choice::default()
        }
        .apply(rc)?;
        assert!(configured.enabled.contains(&Clients) && !configured.review);
        for unknown in [None, Some("unspecified"), Some("0.17.0-rc.1")] {
            let limited = Limits::legacy(unknown);
            assert!(limited.review && limited.enabled.is_empty());
        }
        assert!(
            serde_json::from_value::<Limits>(
                json!({"schema":1,"review":false,"enabled":["made-up"]})
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn upgrading_permissions_never_promotes_a_short_ssh_grant() -> Result<()> {
        let mut old = Limits::observe();
        old.schema = 1;
        old.enabled = Profile::All.selected();
        let upgraded = upgrade_schema(old)?;
        assert!(upgraded.review);
        assert!(upgraded.enabled.contains(&Ssh));
        let ssh = |name: &str| Task::SshAccess {
            action: name.into(),
            data: json!({}),
        };
        upgraded.gate(&ssh("ssh-apply"))?;
        for flag in [SshAdmin, SshPassword, SshProtection, SshMfa, SshTerminal] {
            assert!(upgraded.require(flag).is_err());
        }
        let all = Choice {
            profile: Some(Profile::All),
            ..Choice::default()
        }
        .apply(upgraded.clone())?;
        for op in [
            "ssh-admin-access",
            "ssh-key-plan",
            "ssh-key-apply",
            "ssh-config-apply",
            "ssh-session-apply",
            "ssh-password-apply",
            "ssh-mfa-apply",
            "ssh-diagnose",
        ] {
            assert!(upgraded.gate(&ssh(op)).is_err(), "{op}");
            all.gate(&ssh(op))?;
        }
        assert!(!all.review);
        assert!(all.gate(&ssh("ssh-unknown")).is_err());
        assert!(upgrade_schema(all)?.enabled.contains(&SshAdmin));
        Ok(())
    }

    #[test]
    fn executor_adds_a_local_limit_even_for_the_owner_and_automation() -> Result<()> {
        let observe = Limits::observe();
        let manual = Choice {
            profile: Some(Profile::Manual),
            ..Choice::default()
        }
        .apply(observe.clone())?;
        let full = Choice {
            profile: Some(Profile::All),
            ..Choice::default()
        }
        .apply(observe.clone())?;
        let passive = [
            Task::PendingRemovals,
            Task::HostSpace,
            Task::Permissions,
            Task::Inventory {
                priority: Vec::new(),
            },
            Task::Packages {
                action: "package-list".into(),
                data: Value::Null,
            },
            Task::Packages {
                action: "package-upgrade-plan".into(),
                data: Value::Null,
            },
            Task::Backup {
                action: "backup-status".into(),
                data: Value::Null,
                protect_index: false,
            },
            Task::Network {
                action: "ports-cancel".into(),
                data: Value::Null,
            },
            Task::Observe {
                settings: Some(false),
                filter: None,
                user_agent: false,
                user_agent_raw: false,
            },
            Task::Update {
                action: crate::update::Op::Check,
                track: Default::default(),
                expected: None,
                request_id: None,
            },
        ];
        for task in passive {
            observe.gate(&task)?;
        }
        let writes = [
            (
                Task::FinishRemoval {
                    id: "site:prod".into(),
                    expected: "checked".into(),
                    delete_data: false,
                },
                Apps,
            ),
            (
                Task::Packages {
                    action: "server-reboot".into(),
                    data: Value::Null,
                },
                Reboot,
            ),
            (
                Task::Packages {
                    action: "package-upgrade-checked".into(),
                    data: Value::Null,
                },
                Packages,
            ),
            (
                Task::Packages {
                    action: "package-install-checked".into(),
                    data: Value::Null,
                },
                Packages,
            ),
            (
                Task::Packages {
                    action: "package-configure".into(),
                    data: Value::Null,
                },
                Packages,
            ),
            (
                Task::Packages {
                    action: "package-configure-plan".into(),
                    data: Value::Null,
                },
                Packages,
            ),
            (
                Task::Migration {
                    operation: "prepare".into(),
                    data: Value::Null,
                },
                Migration,
            ),
            (
                Task::Backup {
                    action: "backup-save".into(),
                    data: Value::Null,
                    protect_index: true,
                },
                Backups,
            ),
            (
                Task::Logs {
                    target: "server:journal".into(),
                },
                Logs,
            ),
            (
                Task::SourceAccess {
                    action: "save".into(),
                    data: Value::Null,
                },
                Connections,
            ),
            (
                Task::Network {
                    action: "ports-apply".into(),
                    data: Value::Null,
                },
                Firewall,
            ),
            (
                Task::Network {
                    action: "route-save".into(),
                    data: Value::Null,
                },
                Network,
            ),
            (
                Task::Update {
                    action: crate::update::Op::Apply,
                    track: Default::default(),
                    expected: None,
                    request_id: None,
                },
                Updates,
            ),
            (
                Task::Update {
                    action: crate::update::Op::Rollback,
                    track: Default::default(),
                    expected: None,
                    request_id: None,
                },
                Rollback,
            ),
            (
                Task::SshAccess {
                    action: "ssh-apply".into(),
                    data: Value::Null,
                },
                Ssh,
            ),
            (
                Task::LinuxAccounts {
                    action: "linux-account-delete".into(),
                    data: Value::Null,
                },
                LinuxUsers,
            ),
            (
                Task::Disks {
                    action: "disk-mount".into(),
                    data: Value::Null,
                },
                Mount,
            ),
            (
                Task::Restart {
                    expected: None,
                    target: "test".into(),
                },
                Services,
            ),
            (
                Task::DependencyEdit {
                    publish: true,
                    data: Value::Null,
                },
                GitWrite,
            ),
            (
                Task::ClientAccess {
                    action: "client-issue".into(),
                    release: String::new(),
                    data: Value::Null,
                },
                Clients,
            ),
            (
                Task::Observe {
                    settings: Some(true),
                    filter: None,
                    user_agent: true,
                    user_agent_raw: false,
                },
                Requests,
            ),
            (
                Task::Cleanup {
                    rules: Default::default(),
                    confirm: Some("plan".into()),
                },
                Cleanup,
            ),
        ];
        for (task, feature) in writes {
            assert!(observe.gate(&task).is_err());
            manual.gate(&task)?;
            let mut denied = full.clone();
            denied.disable(feature);
            assert!(
                denied
                    .gate(&task)
                    .unwrap_err()
                    .to_string()
                    .contains(feature.key())
            );
        }
        let deploy = serde_json::from_value::<Task>(
            json!({"op":"deploy","config":{"project":"test","instance":"prod","method":"docker","source":"app","domains":["test.example.org"]},"automatic_from":"test:prod"}),
        )?;
        for (task, base, exception) in [
            (
                Task::AutoRestart {
                    target: "test".into(),
                },
                Services,
                AutoRestart,
            ),
            (
                Task::AutoCleanup {
                    rules: Default::default(),
                    deadline: 60,
                    confirm: "plan".into(),
                },
                Cleanup,
                AutoCleanup,
            ),
            (deploy, Apps, AutoDeploy),
        ] {
            assert!(manual.gate(&task).is_err());
            full.gate(&task)?;
            let mut partial = full.clone();
            partial.disable(base);
            assert!(partial.gate(&task).is_err());
            assert!(check(&json!(partial), exception).is_err());
        }
        Ok(())
    }
}
