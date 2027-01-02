//! Server capabilities are selected by the local administrator only.
//! The unprivileged panel and the agent can inspect this document, never replace it.
use crate::{broker::Task, util::write_atomic};
use anyhow::{Result, bail, ensure};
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
            fn title(self) -> crate::language::Msg { match self { $(Self::$id=>crate::language::Msg($title),)+ } }
            fn since(self)-> (u64,u64,u64) { match self { $(Self::$id=>$since,)+ } }
        }
    };
}

features! {
    Apps, "apps", "server.capability.apps", (0,1,0);
    Connections, "connections", "server.capability.connections", (0,4,0);
    GitWrite, "git-write", "server.capability.git_write", (0,11,2);
    Backups, "backups", "server.capability.backups", (0,7,0);
    Migration, "migration", "server.capability.migration", (0,14,0);
    Logs, "logs", "server.capability.logs", (0,1,0);
    Requests, "requests", "server.capability.requests", (0,6,0);
    Packages, "packages", "server.capability.packages", (0,8,0);
    Services, "services", "server.capability.services", (0,1,0);
    Network, "network", "server.capability.network", (0,1,0);
    Firewall, "firewall", "server.capability.firewall", (0,1,0);
    Ssh, "ssh", "server.capability.ssh", (0,12,0);
    SshAdmin, "ssh-admin", "server.capability.ssh_admin", (0,18,0);
    SshPassword, "ssh-password", "server.capability.ssh_password", (0,18,0);
    SshMfa, "ssh-mfa", "server.capability.ssh_mfa", (0,18,0);
    SshProtection, "ssh-protection", "server.capability.ssh_protection", (0,18,0);
    SshTerminal, "ssh-terminal", "server.capability.ssh_terminal", (0,18,0);
    LinuxUsers, "linux-users", "server.capability.linux_users", (0,12,1);
    Clients, "clients", "server.capability.clients", (0,17,0);
    Mount, "mount", "server.capability.mount", (0,10,0);
    Cleanup, "cleanup", "server.capability.cleanup", (0,1,0);
    HostCleanup, "host-cleanup", "server.capability.host_cleanup", (0,18,0);
    Reboot, "reboot", "server.capability.reboot", (0,8,0);
    Updates, "updates", "server.capability.updates", (0,1,0);
    Rollback, "rollback", "server.capability.rollback", (0,1,0);
    DpkgRecovery, "dpkg-recovery", "server.capability.dpkg_recovery", (0,18,1);
    AutoDeploy, "auto-deploy", "server.capability.auto_deploy", (0,1,0);
    AutoCleanup, "auto-cleanup", "server.capability.auto_cleanup", (0,17,0);
    AutoRestart, "auto-restart", "server.capability.auto_restart", (0,17,0);
    UnlimitedWrites, "unlimited-writes", "server.capability.unlimited_writes", (0,17,0);
    ComposeLink, "compose-link", "server.capability.compose_link", (0,19,0);
    AppDeploy, "app-deploy", "server.capability.app_deploy", (0,19,0);
    AppLogs, "app-logs", "server.capability.app_logs", (0,19,0);
    AppBackups, "app-backups", "server.capability.app_backups", (0,19,0);
    Monitoring, "monitoring", "server.capability.monitoring", (0,19,0);
    RouteTargets, "route-targets", "server.capability.route_targets", (0,20,0);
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
    #[arg(long, value_enum)]
    profile: Option<Profile>,
    #[arg(long, value_enum, value_delimiter = ',')]
    enable: Vec<Feature>,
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
                crate::language::Text {
                    key: "server.capability.conflict",
                    args: serde_json::json!({"feature":f.key()})
                }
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
            crate::language::Text {
                key: "server.capability.denied",
                args: serde_json::json!({"feature":f.key(),"title":f.title().presentation()})
            }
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
            Task::Network { action, data } => match action.as_str() {
                "ports"
                | "ports-preview"
                | "proxy"
                | "proxy-ca"
                | "proxy-preview"
                | "traefik-routes"
                | "traefik-dashboard"
                | "route-check"
                | "ports-cancel"
                | "proxy-cancel"
                | "network-rollback-log" => Ok(()),
                "ports-apply" | "ports-confirm" => self.require(Firewall),
                "traefik-apply" | "traefik-plan"
                    if data["change"]["op"] == "grant"
                        || (data["change"]["op"] == "save"
                            && data["change"]["rule"]["enabled"] == true
                            && crate::util::field(&data["change"]["rule"], "target")
                                .starts_with("grant:")) =>
                {
                    self.require(Network)?;
                    self.require(RouteTargets)
                }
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
            Task::SshAccess { action, data } if crate::ssh_admin::port_sync(action, data) => {
                if action.starts_with("ssh-config-") {
                    self.require(SshAdmin)?;
                }
                self.require(SshProtection)?;
                self.require(Firewall)
            }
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
                _ => anyhow::bail!(crate::language::Msg("server.ops.ssh_action")),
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
            | Task::InstalledRecipe { .. }
            | Task::SystemUnits
            | Task::SystemStates { .. }
            | Task::BootSources { .. }
            | Task::Routes
            | Task::HasCustomRoutes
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
        Feature::RouteTargets => Some(Feature::Network),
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
        crate::language::Text {
            key: "server.capability.missing",
            args: serde_json::json!({"features":missing.join(",")})
        }
    );
    Ok(())
}

fn owned(path: &Path, dir: bool) -> Result<fs::Metadata> {
    let stat = fs::symlink_metadata(path)?;
    ensure!(
        stat.uid() == 0
            && stat.mode() & 0o022 == 0
            && if dir { stat.is_dir() } else { stat.is_file() },
        crate::language::Text {
            key: "server.capability.ownership",
            args: serde_json::json!({"path":path.display().to_string()})
        }
    );
    Ok(stat)
}
fn saved_policy(dir: &Path) -> Result<Option<Limits>> {
    let path = dir.join(FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let metadata = owned(&path, false)?;
    ensure!(
        metadata.len() <= 8192 && metadata.mode() & 0o077 == 0,
        crate::language::Msg("server.ops.policy_owner")
    );
    let policy: Limits = serde_json::from_slice(&fs::read(path)?)
        .map_err(|error| crate::language::Msg("server.ops.policy_file").because(error))?;
    Ok(Some(policy))
}

fn read(dir: &Path) -> Result<Option<Limits>> {
    saved_policy(dir)?.map(upgrade_schema).transpose()
}

// A manual rollback replaces only the binary. An older reader rejects a
// permission name it does not recognize, even when a broader grant exists.
// Check the saved names, without normalizing or rewriting the administrator's file.
fn accepts_permissions(
    version: &semver::Version,
    names: impl IntoIterator<Item = Feature>,
) -> bool {
    names
        .into_iter()
        .all(|feature| feature.since() <= (version.major, version.minor, version.patch))
}

pub(crate) const ROLLBACK_PERMISSIONS: crate::language::Msg =
    crate::language::Msg("server.installer.rollback_permissions");

pub(crate) fn rollback_guard(target: &str) -> Result<Option<fs::File>> {
    let version = semver::Version::parse(target)?;
    if accepts_permissions(&version, Feature::value_variants().iter().copied()) {
        return Ok(None);
    }
    let dir = Path::new(DIR);
    if !dir.try_exists()? {
        return Ok(None);
    }
    // settings serializes its commits on this same directory. Fail before
    // stopping the service if a local permission change is in progress.
    owned(dir, true)?;
    let guard = fs::File::open(dir)?;
    guard.try_lock_shared()?;
    if let Some(policy) = saved_policy(dir)? {
        ensure!(
            accepts_permissions(&version, policy.enabled.iter().copied()),
            ROLLBACK_PERMISSIONS
        );
        upgrade_schema(policy)?;
    }
    Ok(Some(guard))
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
        _ => anyhow::bail!(crate::language::Msg("server.ops.policy_format")),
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
            crate::language::Msg("server.ops.reinstall")
        );
        // A rollback may finish while a menu is open. Check the build
        // under the directory lock for every write, including the first
        // migration from an installation without a permissions file.
        crate::update::guard_installed(Path::new(crate::gateway::ROOT))?;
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

pub(crate) fn route_targets_enabled() -> bool {
    current()
        .is_ok_and(|limits| limits.grants(Feature::RouteTargets) && limits.grants(Feature::Network))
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
        .map_err(|error| crate::language::Msg("server.ops.policy_read").because(error))?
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
    let policy =
        current().map_err(|error| crate::language::Msg("server.ops.policy_read").because(error))?;
    if policy.grants(Feature::Logs) {
        return Ok(());
    }
    if matches!(source.as_str(), "server:journal" | "panel:arivo")
        || source.starts_with("systemd:") && !source.starts_with("systemd:arivo-")
    {
        return policy.require(Feature::Logs);
    }
    policy.require(Feature::AppLogs)?;
    crate::runtime::app_log(root, source)
        .await
        .map_err(|error| crate::language::Msg("server.ops.app_log").because(error))
}

fn list(out: &mut impl Write, policy: &Limits) -> Result<()> {
    writeln!(out, "{}", crate::language::Msg("cli.policy.heading"))?;
    if policy.review {
        if let Some(version) = &policy.previous {
            writeln!(
                out,
                "{}",
                crate::language::Text {
                    key: "cli.policy.previous",
                    args: serde_json::json!({"version":version})
                }
            )?;
        } else {
            writeln!(out, "{}", crate::language::Msg("cli.policy.review"))?;
        }
    }
    for (i, f) in Feature::value_variants().iter().enumerate() {
        let mark = if policy.grants(*f) { "x" } else { " " };
        if *f == Feature::AutoDeploy {
            writeln!(out, "{}", crate::language::Msg("cli.policy.automation"))?;
        } else if *f == Feature::ComposeLink {
            writeln!(out, "{}", crate::language::Msg("cli.policy.narrow"))?;
        }
        write!(
            out,
            "{:>2}. [{mark}] {}  (--enable {})",
            i + 1,
            f.title(),
            f.key()
        )?;
        if let Some(full) = f.broader() {
            write!(
                out,
                " · {}",
                crate::language::Text {
                    key: "cli.policy.included",
                    args: serde_json::json!({"feature":full.key()})
                }
            )?;
        }
        writeln!(out)?;
    }
    Ok(())
}

fn choose(reader: &mut impl BufRead, out: &mut impl Write, mut limits: Limits) -> Result<Limits> {
    writeln!(out, "{}", crate::language::Msg("cli.policy.choose"))?;
    let mut expanded = limits.review
        || (!limits.enabled.is_empty() && limits.enabled != Profile::Basic.selected());
    loop {
        if expanded {
            list(out, &limits)?;
        }
        writeln!(
            out,
            "{}",
            crate::language::Text {
                key: "cli.policy.count",
                args: serde_json::json!({"count":Feature::value_variants().iter().filter(|f| limits.grants(**f)).count(),"total":Feature::value_variants().len()})
            }
        )?;
        if limits.enabled == Profile::Basic.selected() {
            writeln!(out, "{BASIC_SUMMARY}")?;
        }
        if limits.enabled.contains(&Feature::SshTerminal) {
            writeln!(out, "{}", crate::language::Msg("cli.policy.terminal"))?;
        }
        if limits.enabled.contains(&Feature::UnlimitedWrites) {
            writeln!(out, "{}", crate::language::Msg("cli.policy.writes"))?;
        }
        write!(out, "{}", crate::language::Msg("cli.policy.menu"))?;
        out.flush()?;
        let mut line = String::new();
        ensure!(
            reader.read_line(&mut line)? > 0,
            crate::language::Msg("server.ops.input")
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
                writeln!(out, "{}", crate::language::Msg("cli.policy.toggle"))?;
            }
            "q" => bail!(crate::language::Msg("server.ops.cancelled")),
            _ if !expanded => writeln!(out, "{}", crate::language::Msg("cli.policy.options"))?,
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
                    writeln!(out, "{}", crate::language::Msg("cli.policy.number"))?
                }
            }
        }
    }
}

const BASIC_SUMMARY: crate::language::Msg = crate::language::Msg("cli.policy.basic");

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
            eprintln!("{}", crate::language::Msg("cli.policy.preserved"));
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
        eprintln!("{}", crate::language::Msg("cli.policy.observe"));
    }
    if policy.enabled.contains(&Feature::UnlimitedWrites) {
        eprintln!("{}", crate::language::Msg("cli.policy.permanent"));
    }
    Ok(serde_json::to_string(&policy)?)
}

pub(crate) fn settings(args: Choice, show: bool) -> Result<()> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.ops.sudo")
    );
    let dir = Path::new(DIR);
    owned(dir, true)?;
    owned(&dir.join("role"), false)
        .map_err(|error| crate::language::Msg("server.ops.before_install").because(error))?;
    ensure!(
        !show || !args.explicit(),
        crate::language::Msg("server.ops.read_only")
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
            crate::language::Msg("server.ops.permissions_changed")
        );
        persist(dir, &choice)?;
        choice
    } else {
        let choice = args.apply(saved)?;
        persist(dir, &choice)?;
        choice
    };
    list(&mut out, &next)?;
    writeln!(out, "{}", crate::language::Msg("cli.policy.saved"))?;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/basic_permissions.rs"]
mod basic_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use Feature::*;

    #[tokio::test]
    async fn install_choices_offer_all_and_allow_individual_exceptions() -> Result<()> {
        crate::language::resolve("cli", "")
            .scope(async {
                let baseline = Limits::observe();
                let mut output = Vec::new();
                let all = choose(&mut &b"a\n\n"[..], &mut output, baseline.clone())?;
                let offered = Feature::value_variants()
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>();
                assert_eq!(all.enabled, offered);
                assert!(String::from_utf8(output)?.contains("Allow everything"));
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
                assert!(
                    !except.enabled.contains(&Reboot) && !except.enabled.contains(&UnlimitedWrites)
                );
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
            })
            .await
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
    fn fail2ban_port_changes_require_every_relevant_local_grant() -> Result<()> {
        let task = |op: &str, data: Value| Task::SshAccess {
            action: op.into(),
            data,
        };
        for mask in 0..8 {
            let mut limits = Limits::observe();
            for (index, grant) in [SshAdmin, SshProtection, Firewall].iter().enumerate() {
                if mask & (1 << index) != 0 {
                    limits.enabled.insert(*grant);
                }
            }
            for phase in ["plan", "apply"] {
                let config = format!("ssh-config-{phase}");
                let protection = format!("ssh-protection-{phase}");
                let allowed = |op, data| limits.gate(&task(op, data)).is_ok();
                assert_eq!(allowed(&config, json!({})), mask & 1 != 0);
                assert_eq!(
                    allowed(&protection, json!({"action":"rule"})),
                    mask & 2 != 0
                );
                assert_eq!(allowed(&config, json!({"sync_protection":true})), mask == 7);
                assert_eq!(
                    allowed(&protection, json!({"action":"sync-port"})),
                    mask & 6 == 6
                );
            }
            limits.gate(&task("ssh-config-revert", json!({})))?;
        }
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
            Task::SystemStates { apps: Vec::new() },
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
