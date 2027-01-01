//! Single registry for delegated HTTP, MCP and invited users. New operations
//! are denied until explicitly registered and granted to the caller.
use crate::language::Msg;
use crate::util::field;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Serialize)]
pub struct Op {
    pub scope: &'static str,
    pub name: &'static str,
    pub zone: &'static str,
    pub right: &'static str,
    pub title: Msg,
    title_key: &'static str,
}
impl Op {
    const fn new(
        scope: &'static str,
        name: &'static str,
        zone: &'static str,
        right: &'static str,
        title_key: &'static str,
    ) -> Self {
        Self {
            scope,
            name,
            zone,
            right,
            title: Msg(title_key),
            title_key,
        }
    }
    pub fn id(&self) -> String {
        format!("{}.{}", self.scope, self.name)
    }
    pub fn per_server(&self) -> bool {
        self.scope == "node"
            || self.name.starts_with("personal-")
            || self.name.starts_with("probe-")
            || self.name.starts_with("migration-")
            || matches!(
                self.name,
                "diagnose" | "infrastructure" | "infrastructure-link"
            )
            || matches!(
                self.name,
                "profile-review"
                    | "profile-exceptions"
                    | "profile-apply"
                    | "trigger-list"
                    | "trigger-test"
                    | "trigger-save"
                    | "trigger-check"
                    | "trigger-pause"
                    | "trigger-delete"
                    | "care-options"
            )
            || matches!(
                self.name,
                "software"
                    | "scan-software"
                    | "scan-updates"
                    | "version-source"
                    | "version-reminder"
                    | "update-center"
            )
    }
    pub fn needs_human(&self) -> bool {
        matches!(
            self.name,
            "profile-apply"
                | "profile-exceptions"
                | "profile-delete"
                | "trigger-save"
                | "trigger-check"
                | "trigger-pause"
                | "trigger-delete"
                | "care-start"
                | "care-resume"
                | "care-stop"
                | "ports-apply"
                | "catalog-apply"
                | "personal-save"
                | "personal-delete"
                | "template-apply"
                | "client-user"
                | "client-issue"
                | "client-revoke"
                | "dependency-apply"
                | "backup-save"
                | "package-refresh"
                | "package-install"
                | "package-upgrade"
                | "package-cancel"
                | "server-reboot"
                | "app-update-start"
                | "app-update-resume"
                | "app-update-stop"
                | "probe-save"
                | "infrastructure-link"
                | "ssh-apply"
                | "linux-account-apply"
                | "linux-account-delete"
                | "probe-delete"
                | "backup-discard"
                | "access-log-save"
                | "access-log-clear"
                | "job-delete"
                | "ports-confirm"
                | "proxy-apply"
                | "proxy-confirm"
                | "route-firewall"
                | "remove-instance"
                | "cleanup-run"
                | "rollback-panel"
                | "release-track"
                | "start-release"
                | "retry-release"
                | "system-update"
                | "channel-set"
                | "service-config"
                | "unit-apply"
                | "disk-mount"
                | "invite"
                | "revoke"
                | "disable-fleet"
                | "migration-start"
                | "placement-start"
                | "bind-domains"
                | "placement-stop"
                | "dependency-branch"
        ) || (self.name.starts_with("access") && self.right != "read")
    }
    pub fn applicable(&self, whole_node: bool) -> bool {
        whole_node
            || matches!(
                self.name,
                "nodes"
                    | "projects"
                    | "templates"
                    | "code-profiles"
                    | "installed-recipe"
                    | "dependencies"
                    | "dependency-attach"
                    | "dependency-requests"
                    | "dependency-plan"
                    | "dependency-apply"
                    | "template-plan"
                    | "client-list"
                    | "client-plan"
                    | "client-user"
                    | "client-issue"
                    | "client-revoke"
                    | "template-apply"
                    | "backup-status"
                    | "backup-create"
                    | "backup-verify"
                    | "backup-discard"
                    | "history"
                    | "lifecycle"
                    | "verify-instance"
                    | "project-version"
                    | "deploy"
                    | "preview"
                    | "events"
                    | "timeline"
                    | "diagnose"
                    | "infrastructure"
                    | "deployment-tasks"
                    | "log-export"
                    | "service-log-export"
                    | "service-log-read"
                    | "access-log"
                    | "remove-instance"
            )
    }
}
pub static OPS: &[Op] = &[
    Op::new(
        "panel",
        "profile-list",
        "profiles",
        "read",
        "server.op.panel.profile_list",
    ),
    Op::new(
        "panel",
        "profile-save",
        "profiles",
        "change",
        "server.op.panel.profile_save",
    ),
    Op::new(
        "panel",
        "profile-delete",
        "profiles",
        "delete",
        "server.op.panel.profile_delete",
    ),
    Op::new(
        "panel",
        "profile-review",
        "profiles",
        "read",
        "server.op.panel.profile_review",
    ),
    Op::new(
        "panel",
        "profile-exceptions",
        "profiles",
        "change",
        "server.op.panel.profile_exceptions",
    ),
    Op::new(
        "panel",
        "profile-apply",
        "profiles",
        "change",
        "server.op.panel.profile_apply",
    ),
    Op::new(
        "panel",
        "trigger-list",
        "triggers",
        "read",
        "server.op.panel.trigger_list",
    ),
    Op::new(
        "panel",
        "trigger-test",
        "triggers",
        "read",
        "server.op.panel.trigger_test",
    ),
    Op::new(
        "panel",
        "trigger-save",
        "triggers",
        "change",
        "server.op.panel.trigger_save",
    ),
    Op::new(
        "panel",
        "trigger-check",
        "triggers",
        "change",
        "server.op.panel.trigger_check",
    ),
    Op::new(
        "panel",
        "trigger-pause",
        "triggers",
        "change",
        "server.op.panel.trigger_pause",
    ),
    Op::new(
        "panel",
        "trigger-delete",
        "triggers",
        "delete",
        "server.op.panel.trigger_delete",
    ),
    Op::new(
        "panel",
        "care-options",
        "maintenance",
        "read",
        "server.op.panel.care_options",
    ),
    Op::new(
        "panel",
        "care-plan",
        "maintenance",
        "read",
        "server.op.panel.care_plan",
    ),
    Op::new(
        "panel",
        "care-start",
        "maintenance",
        "change",
        "server.op.panel.care_start",
    ),
    Op::new(
        "panel",
        "care-status",
        "maintenance",
        "read",
        "server.op.panel.care_status",
    ),
    Op::new(
        "panel",
        "care-resume",
        "maintenance",
        "change",
        "server.op.panel.care_resume",
    ),
    Op::new(
        "panel",
        "care-stop",
        "maintenance",
        "change",
        "server.op.panel.care_stop",
    ),
    Op::new(
        "node",
        "linux-accounts",
        "linux-accounts",
        "read",
        "server.op.node.linux_accounts",
    ),
    Op::new(
        "node",
        "linux-account-plan",
        "linux-accounts",
        "read",
        "server.op.node.linux_account_plan",
    ),
    Op::new(
        "node",
        "linux-account-apply",
        "linux-accounts",
        "change",
        "server.op.node.linux_account_apply",
    ),
    Op::new(
        "node",
        "linux-account-delete",
        "linux-accounts",
        "delete",
        "server.op.node.linux_account_delete",
    ),
    Op::new(
        "node",
        "ssh-users",
        "ssh",
        "read",
        "server.op.node.ssh_users",
    ),
    Op::new(
        "node",
        "ssh-access",
        "ssh",
        "read",
        "server.op.node.ssh_access",
    ),
    Op::new("node", "ssh-plan", "ssh", "read", "server.op.node.ssh_plan"),
    Op::new(
        "node",
        "ssh-apply",
        "ssh",
        "change",
        "server.op.node.ssh_apply",
    ),
    Op::new(
        "panel",
        "infrastructure",
        "infrastructure",
        "read",
        "server.op.panel.infrastructure",
    ),
    Op::new(
        "panel",
        "infrastructure-link",
        "infrastructure",
        "change",
        "server.op.panel.infrastructure_link",
    ),
    Op::new(
        "node",
        "client-list",
        "clients",
        "read",
        "server.op.node.client_list",
    ),
    Op::new(
        "node",
        "client-plan",
        "clients",
        "read",
        "server.op.node.client_plan",
    ),
    Op::new(
        "node",
        "client-user",
        "clients",
        "change",
        "server.op.node.client_user",
    ),
    Op::new(
        "node",
        "client-issue",
        "clients",
        "change",
        "server.op.node.client_issue",
    ),
    Op::new(
        "node",
        "client-revoke",
        "clients",
        "delete",
        "server.op.node.client_revoke",
    ),
    Op::new(
        "node",
        "disk-overview",
        "disks",
        "read",
        "server.op.node.disk_overview",
    ),
    Op::new(
        "node",
        "disk-history",
        "disks",
        "read",
        "server.op.node.disk_history",
    ),
    Op::new(
        "node",
        "disk-scan",
        "disks",
        "change",
        "server.op.node.disk_scan",
    ),
    Op::new(
        "node",
        "disk-devices",
        "disks",
        "read",
        "server.op.node.disk_devices",
    ),
    Op::new(
        "node",
        "disk-mount-plan",
        "mounts",
        "read",
        "server.op.node.disk_mount_plan",
    ),
    Op::new(
        "node",
        "disk-mount",
        "mounts",
        "change",
        "server.op.node.disk_mount",
    ),
    Op::new(
        "node",
        "unit-info",
        "services",
        "read",
        "server.op.node.unit_info",
    ),
    Op::new(
        "node",
        "unit-plan",
        "systemd",
        "read",
        "server.op.node.unit_plan",
    ),
    Op::new(
        "node",
        "unit-apply",
        "systemd",
        "change",
        "server.op.node.unit_apply",
    ),
    Op::new(
        "panel",
        "probe-options",
        "availability",
        "read",
        "server.op.panel.probe_options",
    ),
    Op::new(
        "panel",
        "probe-list",
        "availability",
        "read",
        "server.op.panel.probe_list",
    ),
    Op::new(
        "panel",
        "probe-save",
        "availability",
        "change",
        "server.op.panel.probe_save",
    ),
    Op::new(
        "panel",
        "probe-run",
        "availability",
        "change",
        "server.op.panel.probe_run",
    ),
    Op::new(
        "panel",
        "probe-pause",
        "availability",
        "change",
        "server.op.panel.probe_pause",
    ),
    Op::new(
        "panel",
        "probe-delete",
        "availability",
        "delete",
        "server.op.panel.probe_delete",
    ),
    Op::new(
        "panel",
        "diagnose",
        "diagnostics",
        "read",
        "server.op.panel.diagnose",
    ),
    Op::new(
        "node",
        "timeline",
        "logs",
        "read",
        "server.op.node.timeline",
    ),
    Op::new(
        "node",
        "advisories",
        "advisories",
        "read",
        "server.op.node.advisories",
    ),
    Op::new(
        "node",
        "advisory-check",
        "advisories",
        "change",
        "server.op.node.advisory_check",
    ),
    Op::new(
        "node",
        "advisory-defer",
        "advisories",
        "change",
        "server.op.node.advisory_defer",
    ),
    Op::new(
        "node",
        "dependencies",
        "dependencies",
        "read",
        "server.op.node.dependencies",
    ),
    Op::new(
        "node",
        "dependency-attach",
        "dependencies",
        "change",
        "server.op.node.dependency_attach",
    ),
    Op::new(
        "node",
        "dependency-plan",
        "dependencies",
        "read",
        "server.op.node.dependency_plan",
    ),
    Op::new(
        "node",
        "dependency-apply",
        "dependencies",
        "install",
        "server.op.node.dependency_apply",
    ),
    Op::new(
        "node",
        "dependency-branch-plan",
        "dependencies",
        "read",
        "server.op.node.dependency_branch_plan",
    ),
    Op::new(
        "node",
        "dependency-branch",
        "git-write",
        "change",
        "server.op.node.dependency_branch",
    ),
    Op::new(
        "node",
        "dependency-requests",
        "dependencies",
        "change",
        "server.op.node.dependency_requests",
    ),
    Op::new(
        "panel",
        "app-update-options",
        "app-updates",
        "read",
        "server.op.panel.app_update_options",
    ),
    Op::new(
        "panel",
        "app-update-status",
        "app-updates",
        "read",
        "server.op.panel.app_update_status",
    ),
    Op::new(
        "panel",
        "app-update-plan",
        "app-updates",
        "read",
        "server.op.panel.app_update_plan",
    ),
    Op::new(
        "panel",
        "app-update-start",
        "app-updates",
        "install",
        "server.op.panel.app_update_start",
    ),
    Op::new(
        "panel",
        "app-update-resume",
        "app-updates",
        "install",
        "server.op.panel.app_update_resume",
    ),
    Op::new(
        "panel",
        "app-update-stop",
        "app-updates",
        "change",
        "server.op.panel.app_update_stop",
    ),
    Op::new(
        "node",
        "package-requirements",
        "components",
        "read",
        "server.op.node.package_requirements",
    ),
    Op::new(
        "node",
        "package-list",
        "components",
        "read",
        "server.op.node.package_list",
    ),
    Op::new(
        "node",
        "package-refresh",
        "os-updates",
        "change",
        "server.op.node.package_refresh",
    ),
    Op::new(
        "node",
        "package-install-plan",
        "package-install",
        "read",
        "server.op.node.package_install_plan",
    ),
    Op::new(
        "node",
        "package-install",
        "package-install",
        "install",
        "server.op.node.package_install",
    ),
    Op::new(
        "node",
        "package-upgrade-plan",
        "os-updates",
        "read",
        "server.op.node.package_upgrade_plan",
    ),
    Op::new(
        "node",
        "package-upgrade",
        "os-updates",
        "change",
        "server.op.node.package_upgrade",
    ),
    Op::new(
        "node",
        "package-cancel",
        "os-updates",
        "change",
        "server.op.node.package_cancel",
    ),
    Op::new(
        "node",
        "system-boot",
        "servers",
        "read",
        "server.op.node.system_boot",
    ),
    Op::new(
        "node",
        "server-reboot",
        "reboot",
        "change",
        "server.op.node.server_reboot",
    ),
    Op::new(
        "node",
        "template-plan",
        "updates",
        "read",
        "server.op.node.template_plan",
    ),
    Op::new(
        "node",
        "template-apply",
        "updates",
        "install",
        "server.op.node.template_apply",
    ),
    Op::new(
        "node",
        "backup-status",
        "backups",
        "read",
        "server.op.node.backup_status",
    ),
    Op::new(
        "node",
        "backup-save",
        "backup-storage",
        "change",
        "server.op.node.backup_save",
    ),
    Op::new(
        "node",
        "backup-refresh",
        "backup-storage",
        "change",
        "server.op.node.backup_refresh",
    ),
    Op::new(
        "node",
        "backup-create",
        "backups",
        "change",
        "server.op.node.backup_create",
    ),
    Op::new(
        "node",
        "backup-verify",
        "backups",
        "change",
        "server.op.node.backup_verify",
    ),
    Op::new(
        "node",
        "backup-discard",
        "backups",
        "delete",
        "server.op.node.backup_discard",
    ),
    Op::new(
        "node",
        "catalog-status",
        "applications",
        "read",
        "server.op.node.catalog_status",
    ),
    Op::new(
        "node",
        "installed-recipe",
        "applications",
        "read",
        "server.op.node.installed_recipe",
    ),
    Op::new(
        "node",
        "catalog-check",
        "updates",
        "change",
        "server.op.node.catalog_check",
    ),
    Op::new(
        "node",
        "catalog-apply",
        "updates",
        "install",
        "server.op.node.catalog_apply",
    ),
    Op::new(
        "node",
        "access-log",
        "requests",
        "read",
        "server.op.node.access_log",
    ),
    Op::new(
        "node",
        "access-log-full",
        "addresses",
        "read",
        "server.op.node.access_log_full",
    ),
    Op::new(
        "node",
        "access-log-settings",
        "requests",
        "read",
        "server.op.node.access_log_settings",
    ),
    Op::new(
        "node",
        "access-log-save",
        "requests",
        "change",
        "server.op.node.access_log_save",
    ),
    Op::new(
        "node",
        "access-log-clear",
        "requests",
        "delete",
        "server.op.node.access_log_clear",
    ),
    Op::new(
        "panel",
        "software",
        "servers",
        "read",
        "server.op.panel.software",
    ),
    Op::new(
        "panel",
        "scan-software",
        "servers",
        "change",
        "server.op.panel.scan_software",
    ),
    Op::new(
        "panel",
        "scan-updates",
        "updates",
        "change",
        "server.op.panel.scan_updates",
    ),
    Op::new(
        "panel",
        "update-center",
        "updates",
        "read",
        "server.op.panel.update_center",
    ),
    Op::new(
        "panel",
        "version-source",
        "updates",
        "change",
        "server.op.panel.version_source",
    ),
    Op::new(
        "panel",
        "version-reminder",
        "updates",
        "change",
        "server.op.panel.version_reminder",
    ),
    Op::new(
        "panel",
        "jobs",
        "automation",
        "read",
        "server.op.panel.jobs",
    ),
    Op::new(
        "panel",
        "job-preview",
        "automation",
        "read",
        "server.op.panel.job_preview",
    ),
    Op::new(
        "panel",
        "job-save",
        "automation",
        "change",
        "server.op.panel.job_save",
    ),
    Op::new(
        "panel",
        "job-pause",
        "automation",
        "change",
        "server.op.panel.job_pause",
    ),
    Op::new(
        "panel",
        "job-delete",
        "automation",
        "delete",
        "server.op.panel.job_delete",
    ),
    Op::new(
        "panel",
        "job-run",
        "automation",
        "change",
        "server.op.panel.job_run",
    ),
    Op::new("panel", "nodes", "servers", "read", "server.op.panel.nodes"),
    Op::new(
        "panel",
        "settings",
        "panel",
        "read",
        "server.op.panel.settings",
    ),
    Op::new(
        "panel",
        "save-settings",
        "panel",
        "change",
        "server.op.panel.save_settings",
    ),
    Op::new(
        "panel",
        "access-check",
        "network",
        "read",
        "server.op.panel.access_check",
    ),
    Op::new(
        "panel",
        "access",
        "network",
        "read",
        "server.op.panel.access",
    ),
    Op::new(
        "panel",
        "access-stage",
        "network",
        "change",
        "server.op.panel.access_stage",
    ),
    Op::new(
        "panel",
        "access-lan",
        "network",
        "change",
        "server.op.panel.access_lan",
    ),
    Op::new(
        "panel",
        "access-confirm",
        "network",
        "change",
        "server.op.panel.access_confirm",
    ),
    Op::new(
        "panel",
        "access-mode",
        "network",
        "change",
        "server.op.panel.access_mode",
    ),
    Op::new(
        "panel",
        "access-domain",
        "network",
        "change",
        "server.op.panel.access_domain",
    ),
    Op::new(
        "panel",
        "access-ip",
        "network",
        "change",
        "server.op.panel.access_ip",
    ),
    Op::new(
        "panel",
        "channels",
        "integrations",
        "read",
        "server.op.panel.channels",
    ),
    Op::new(
        "panel",
        "channel-set",
        "integrations",
        "change",
        "server.op.panel.channel_set",
    ),
    Op::new(
        "panel",
        "rules-set",
        "integrations",
        "change",
        "server.op.panel.rules_set",
    ),
    Op::new(
        "panel",
        "test-channel",
        "integrations",
        "change",
        "server.op.panel.test_channel",
    ),
    Op::new(
        "panel",
        "deliveries",
        "logs",
        "read",
        "server.op.panel.deliveries",
    ),
    Op::new(
        "panel",
        "retry-delivery",
        "integrations",
        "change",
        "server.op.panel.retry_delivery",
    ),
    Op::new(
        "panel",
        "migration-review",
        "migration",
        "read",
        "server.op.panel.migration_review",
    ),
    Op::new(
        "panel",
        "migration-start",
        "migration",
        "install",
        "server.op.panel.migration_start",
    ),
    Op::new(
        "panel",
        "migration-status",
        "migration",
        "read",
        "server.op.panel.migration_status",
    ),
    Op::new(
        "panel",
        "placement-review",
        "applications",
        "install",
        "server.op.panel.placement_review",
    ),
    Op::new(
        "panel",
        "placement-start",
        "applications",
        "install",
        "server.op.panel.placement_start",
    ),
    Op::new(
        "panel",
        "placement-stop",
        "applications",
        "change",
        "server.op.panel.placement_stop",
    ),
    Op::new(
        "panel",
        "placements",
        "applications",
        "read",
        "server.op.panel.placements",
    ),
    Op::new(
        "panel",
        "rollback-panel",
        "updates",
        "change",
        "server.op.panel.rollback_panel",
    ),
    Op::new(
        "panel",
        "release",
        "updates",
        "read",
        "server.op.panel.release",
    ),
    Op::new(
        "panel",
        "check-release",
        "updates",
        "read",
        "server.op.panel.check_release",
    ),
    Op::new(
        "panel",
        "release-track",
        "updates",
        "change",
        "server.op.panel.release_track",
    ),
    Op::new(
        "panel",
        "start-release",
        "updates",
        "install",
        "server.op.panel.start_release",
    ),
    Op::new(
        "panel",
        "retry-release",
        "updates",
        "install",
        "server.op.panel.retry_release",
    ),
    Op::new(
        "panel",
        "update-checks",
        "updates",
        "change",
        "server.op.panel.update_checks",
    ),
    Op::new(
        "panel",
        "domain-catalog",
        "network",
        "change",
        "server.op.panel.domain_catalog",
    ),
    Op::new(
        "panel",
        "invite",
        "access",
        "install",
        "server.op.panel.invite",
    ),
    Op::new(
        "panel",
        "revoke",
        "access",
        "delete",
        "server.op.panel.revoke",
    ),
    Op::new(
        "panel",
        "disable-fleet",
        "access",
        "delete",
        "server.op.panel.disable_fleet",
    ),
    Op::new(
        "node",
        "overview",
        "servers",
        "read",
        "server.op.node.overview",
    ),
    Op::new(
        "node",
        "history",
        "servers",
        "read",
        "server.op.node.history",
    ),
    Op::new(
        "node",
        "traffic",
        "network",
        "read",
        "server.op.node.traffic",
    ),
    Op::new("node", "usage", "servers", "read", "server.op.node.usage"),
    Op::new(
        "node",
        "storage",
        "servers",
        "read",
        "server.op.node.storage",
    ),
    Op::new(
        "node",
        "save-storage",
        "servers",
        "change",
        "server.op.node.save_storage",
    ),
    Op::new(
        "node",
        "services",
        "services",
        "read",
        "server.op.node.services",
    ),
    Op::new(
        "node",
        "docker-logs",
        "services",
        "read",
        "server.op.node.docker_logs",
    ),
    Op::new(
        "node",
        "service-config",
        "services",
        "change",
        "server.op.node.service_config",
    ),
    Op::new(
        "node",
        "service-restart",
        "services",
        "change",
        "server.op.node.service_restart",
    ),
    Op::new(
        "node",
        "service-control",
        "services",
        "change",
        "server.op.node.service_control",
    ),
    Op::new(
        "node",
        "security",
        "access",
        "read",
        "server.op.node.security",
    ),
    Op::new(
        "node",
        "security-summary",
        "access",
        "read",
        "server.op.node.security_summary",
    ),
    Op::new(
        "node",
        "cleanup-policy",
        "servers",
        "read",
        "server.op.node.cleanup_policy",
    ),
    Op::new(
        "node",
        "cleanup-preview",
        "servers",
        "read",
        "server.op.node.cleanup_preview",
    ),
    Op::new(
        "node",
        "save-cleanup",
        "servers",
        "change",
        "server.op.node.save_cleanup",
    ),
    Op::new(
        "node",
        "cleanup-run",
        "servers",
        "delete",
        "server.op.node.cleanup_run",
    ),
    Op::new(
        "node",
        "update-status",
        "updates",
        "read",
        "server.op.node.update_status",
    ),
    Op::new(
        "node",
        "system-update",
        "updates",
        "install",
        "server.op.node.system_update",
    ),
    Op::new(
        "node",
        "domains",
        "network",
        "read",
        "server.op.node.domains",
    ),
    Op::new(
        "node",
        "route-firewall",
        "network",
        "change",
        "server.op.node.route_firewall",
    ),
    Op::new(
        "node",
        "retry-https",
        "network",
        "change",
        "server.op.node.retry_https",
    ),
    Op::new(
        "node",
        "domain-check",
        "network",
        "read",
        "server.op.node.domain_check",
    ),
    Op::new(
        "node",
        "dns-options",
        "network",
        "read",
        "server.op.node.dns_options",
    ),
    Op::new("node", "ports", "network", "read", "server.op.node.ports"),
    Op::new(
        "node",
        "ports-preview",
        "network",
        "read",
        "server.op.node.ports_preview",
    ),
    Op::new(
        "node",
        "ports-apply",
        "network",
        "change",
        "server.op.node.ports_apply",
    ),
    Op::new(
        "node",
        "ports-confirm",
        "network",
        "change",
        "server.op.node.ports_confirm",
    ),
    Op::new(
        "node",
        "ports-cancel",
        "network",
        "change",
        "server.op.node.ports_cancel",
    ),
    Op::new("node", "proxy", "network", "read", "server.op.node.proxy"),
    Op::new(
        "node",
        "proxy-ca",
        "network",
        "read",
        "server.op.node.proxy_ca",
    ),
    Op::new(
        "node",
        "proxy-preview",
        "network",
        "read",
        "server.op.node.proxy_preview",
    ),
    Op::new(
        "node",
        "proxy-apply",
        "network",
        "change",
        "server.op.node.proxy_apply",
    ),
    Op::new(
        "node",
        "proxy-confirm",
        "network",
        "change",
        "server.op.node.proxy_confirm",
    ),
    Op::new(
        "node",
        "proxy-cancel",
        "network",
        "change",
        "server.op.node.proxy_cancel",
    ),
    Op::new(
        "node",
        "route-save",
        "network",
        "change",
        "server.op.node.route_save",
    ),
    Op::new(
        "node",
        "route-delete",
        "network",
        "delete",
        "server.op.node.route_delete",
    ),
    Op::new(
        "node",
        "route-check",
        "network",
        "read",
        "server.op.node.route_check",
    ),
    Op::new("node", "events", "logs", "read", "server.op.node.events"),
    Op::new(
        "node",
        "log-export",
        "logs",
        "read",
        "server.op.node.log_export",
    ),
    Op::new(
        "node",
        "service-log-read",
        "logs",
        "read",
        "server.op.node.service_log_read",
    ),
    Op::new(
        "node",
        "service-log-export",
        "logs",
        "read",
        "server.op.node.service_log_export",
    ),
    Op::new(
        "node",
        "projects",
        "applications",
        "read",
        "server.op.node.projects",
    ),
    Op::new(
        "node",
        "templates",
        "applications",
        "read",
        "server.op.node.templates",
    ),
    Op::new(
        "node",
        "personal-preview",
        "personal",
        "read",
        "server.op.node.personal_preview",
    ),
    Op::new(
        "panel",
        "personal-save",
        "personal",
        "change",
        "server.op.panel.personal_save",
    ),
    Op::new(
        "panel",
        "personal-templates",
        "personal",
        "read",
        "server.op.panel.personal_templates",
    ),
    Op::new(
        "panel",
        "personal-template",
        "personal",
        "read",
        "server.op.panel.personal_template",
    ),
    Op::new(
        "panel",
        "personal-delete",
        "personal",
        "delete",
        "server.op.panel.personal_delete",
    ),
    Op::new(
        "node",
        "code-profiles",
        "applications",
        "read",
        "server.op.node.code_profiles",
    ),
    Op::new(
        "node",
        "deployment-tasks",
        "applications",
        "read",
        "server.op.node.deployment_tasks",
    ),
    Op::new(
        "node",
        "deploy",
        "applications",
        "install",
        "server.op.node.deploy",
    ),
    Op::new(
        "node",
        "preview",
        "applications",
        "install",
        "server.op.node.preview",
    ),
    Op::new(
        "node",
        "detect",
        "applications",
        "install",
        "server.op.node.detect",
    ),
    Op::new(
        "node",
        "source-files",
        "applications",
        "install",
        "server.op.node.source_files",
    ),
    Op::new(
        "node",
        "source-access",
        "integrations",
        "read",
        "server.op.node.source_access",
    ),
    Op::new(
        "node",
        "port-status",
        "network",
        "read",
        "server.op.node.port_status",
    ),
    Op::new(
        "node",
        "lifecycle",
        "applications",
        "change",
        "server.op.node.lifecycle",
    ),
    Op::new(
        "node",
        "remove-instance",
        "applications",
        "delete",
        "server.op.node.remove_instance",
    ),
    Op::new(
        "node",
        "bind-domains",
        "network",
        "change",
        "server.op.node.bind_domains",
    ),
    Op::new(
        "node",
        "verify-instance",
        "applications",
        "read",
        "server.op.node.verify_instance",
    ),
    Op::new(
        "node",
        "project-version",
        "applications",
        "read",
        "server.op.node.project_version",
    ),
    Op::new(
        "node",
        "git-rule",
        "applications",
        "read",
        "server.op.node.git_rule",
    ),
    Op::new(
        "node",
        "save-rule",
        "applications",
        "change",
        "server.op.node.save_rule",
    ),
];
pub fn lookup(scope: &str, name: &str) -> Option<&'static Op> {
    OPS.iter().find(|op| op.scope == scope && op.name == name)
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Deny,
    Ask,
    Allow,
}

#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Target {
    pub node: String,
    pub project: String,
    pub instance: String,
}
impl Target {
    pub fn allows(&self, node: &str, resource: &str) -> bool {
        if self.node != node {
            return false;
        }
        if self.project.is_empty() {
            return true;
        }
        let Some((project, instance)) = resource.split_once(':') else {
            return false;
        };
        self.project == project
            && !instance.is_empty()
            && (self.instance.is_empty() || self.instance == instance)
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub operation: String,
    pub node: String,
    pub resource: String,
    pub mode: Mode,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub targets: Vec<Target>,
    pub zones: Vec<String>,
    pub rights: Vec<String>,
    pub mode: Mode,
    pub rules: Vec<Rule>,
    pub templates: Vec<String>,
    pub packages: Vec<String>,
    pub full_spec: bool,
    // Snapshot when issuing a key. The server always rebuilds it on input.
    pub operations: Vec<String>,
}

impl Policy {
    pub fn prepare(&mut self, nodes: &Value) -> Result<()> {
        ensure!(
            !self.targets.is_empty() && self.targets.len() <= 128,
            Msg("server.permission.server")
        );
        let known = nodes.as_array().ok_or(Msg("server.permission.servers"))?;
        for t in &self.targets {
            ensure!(
                known.iter().any(|r| r["id"] == t.node),
                Msg("server.permission.unknown_server")
            );
            ensure!(
                (t.project.is_empty() && t.instance.is_empty())
                    || (crate::deploy::slug(&t.project)
                        && (t.instance.is_empty() || crate::deploy::slug(&t.instance))),
                Msg("server.permission.project")
            );
        }
        ensure!(
            !self.zones.is_empty()
                && self.zones.len() <= OPS.len()
                && self
                    .zones
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.zones.len()
                && self.zones.iter().all(|z| OPS.iter().any(|op| op.zone == z)),
            Msg("server.permission.zones")
        );
        ensure!(
            !self.rights.is_empty()
                && self.rights.len() <= 4
                && self
                    .rights
                    .iter()
                    .all(|s| matches!(s.as_str(), "read" | "change" | "install" | "delete")),
            Msg("server.permission.operations")
        );
        ensure!(
            self.templates.len() <= 64
                && self
                    .templates
                    .iter()
                    .all(|id| id == "3x-ui" || crate::deploy::slug(id)),
            Msg("server.permission.template")
        );
        ensure!(
            self.packages.len() <= crate::packages::COMPONENTS.len()
                && self
                    .packages
                    .iter()
                    .all(|p| crate::packages::COMPONENTS.contains(&p.as_str())),
            Msg("server.permission.system")
        );
        self.operations = OPS
            .iter()
            .filter(|op| {
                self.zones.iter().any(|v| v == op.zone) && self.rights.iter().any(|v| v == op.right)
            })
            .map(Op::id)
            .collect();
        ensure!(!self.operations.is_empty(), Msg("server.permission.empty"));
        ensure!(self.rules.len() <= 128, Msg("server.permission.exceptions"));
        for (i, r) in self.rules.iter().enumerate() {
            ensure!(
                r.mode != Mode::Ask
                    || !matches!(
                        r.operation.as_str(),
                        "node.client-list" | "node.client-plan"
                    ),
                Msg("server.permission.client")
            );
            ensure!(
                self.operations.contains(&r.operation)
                    && self.targets.iter().any(|t| t.node == r.node),
                Msg("server.permission.outside")
            );
            ensure!(
                r.resource.is_empty() || self.permits(&r.node, &r.resource),
                Msg("server.permission.instance")
            );
            ensure!(
                !self.rules[..i].iter().any(|other| other.node == r.node
                    && other.operation == r.operation
                    && other.resource == r.resource),
                Msg("server.permission.duplicate")
            );
        }
        Ok(())
    }
    pub fn permits(&self, node: &str, resource: &str) -> bool {
        self.targets.iter().any(|t| t.allows(node, resource))
    }
    pub fn includes(&self, node: &str) -> bool {
        self.targets.iter().any(|t| t.node == node)
    }
    pub fn mode_for(&self, op: &Op, node: &str, resource: &str) -> Mode {
        // A plan can be copied from a second grant. The assignment authorizing
        // the change must independently allow reviewing the same server.
        let review = match op.name {
            "access-log-full" => Some("access-log"),
            "template-apply" => Some("template-plan"),
            "app-update-start" => Some("app-update-plan"),
            _ => None,
        };
        if let Some(name) = review
            && !lookup(op.scope, name)
                .is_some_and(|read| self.mode_for(read, node, resource) == Mode::Allow)
        {
            return Mode::Deny;
        }
        if op.name == "ssh-apply"
            && !lookup("node", "ssh-plan")
                .is_some_and(|read| self.mode_for(read, node, "") == Mode::Allow)
        {
            return Mode::Deny;
        }
        if !self.includes(node)
            || !self.operations.contains(&op.id())
            || !op.applicable(self.permits(node, ""))
        {
            return Mode::Deny;
        }
        if op.zone == "clients"
            && op.right != "read"
            && !["client-list", "client-plan"].into_iter().all(|name| {
                lookup("node", name)
                    .is_some_and(|read| self.mode_for(read, node, resource) == Mode::Allow)
            })
        {
            return Mode::Deny;
        }
        if matches!(op.name, "linux-account-apply" | "linux-account-delete")
            && !lookup("node", "linux-account-plan")
                .is_some_and(|read| self.mode_for(read, node, "") == Mode::Allow)
        {
            return Mode::Deny;
        }
        let applicable = |r: &&Rule| {
            r.operation == op.id()
                && r.node == node
                && (r.resource.is_empty() || r.resource == resource)
        };
        let mode = self
            .rules
            .iter()
            .filter(applicable)
            .max_by_key(|r| !r.resource.is_empty())
            .map(|r| r.mode)
            .unwrap_or(if op.right == "read" {
                Mode::Allow
            } else {
                self.mode
            });
        if mode == Mode::Ask && matches!(op.name, "client-list" | "client-plan") {
            // Legacy approval-only reads never conferred direct access.
            Mode::Deny
        } else if mode == Mode::Allow && op.needs_human() {
            Mode::Ask
        } else {
            mode
        }
    }
    // Only the member UI needs the local client switch. A project and its
    // client list must both be readable for at least one common target.
    // Keep each permission's own rules and targets when checking groups.
    pub(crate) fn shows_clients(&self, node: &str, readers: &[&Policy]) -> bool {
        let (Some(list), Some(projects)) =
            (lookup("node", "client-list"), lookup("node", "projects"))
        else {
            return false;
        };
        if !self.operations.contains(&list.id())
            || (!self.templates.is_empty()
                && !self
                    .templates
                    .iter()
                    .any(|id| matches!(id.as_str(), "outline" | "headscale")))
        {
            return false;
        }
        let broad = self.mode_for(list, node, "") == Mode::Allow;
        readers.iter().any(|reader| {
            if reader.mode_for(projects, node, "") != Mode::Allow {
                return false;
            }
            let both = |id: &str| {
                self.permits(node, id)
                    && reader.permits(node, id)
                    && self.mode_for(list, node, id) == Mode::Allow
                    && reader.mode_for(projects, node, id) == Mode::Allow
            };
            if !broad {
                return self.rules.iter().any(|rule| {
                    rule.operation == "node.client-list"
                        && rule.node == node
                        && !rule.resource.is_empty()
                        && both(&rule.resource)
                });
            }
            self.targets.iter().filter(|t| t.node == node).any(|t| {
                if !t.instance.is_empty() {
                    return both(&format!("{}:{}", t.project, t.instance));
                }
                reader.targets.iter().filter(|r| r.node == node).any(|r| {
                    if !r.instance.is_empty() {
                        both(&format!("{}:{}", r.project, r.instance))
                    } else {
                        t.project.is_empty() || r.project.is_empty() || t.project == r.project
                    }
                })
            })
        })
    }

    // A compact snapshot has IDs, but no project-to-replica mapping. Do
    // not infer membership from a container name when a project is excluded.
    pub(crate) fn metric_visible(&self, node: &str, id: &str) -> bool {
        self.permits(node, "")
            && lookup("node", "services").is_some_and(|op| {
                self.mode_for(op, node, id) == Mode::Allow
                    && !self.rules.iter().any(|r| {
                        r.node == node
                            && r.operation == "node.services"
                            && r.mode != Mode::Allow
                            && !r.resource.is_empty()
                            && crate::broker::unit(&r.resource).is_err()
                    })
            })
    }
    pub(crate) fn filter_metrics(&self, node: &str, snapshot: &mut Value) {
        if let Some(obj) = snapshot.as_object_mut() {
            obj.remove("discovery");
        }
        if let Some(services) = snapshot.get_mut("services").and_then(Value::as_object_mut) {
            services.retain(|id, _| self.metric_visible(node, id));
        }
    }

    pub fn visible(&self, nodes: &Value) -> Value {
        Value::Array(nodes.as_array().into_iter().flatten().filter(|entry|self.includes(field(entry,"id"))).map(|entry|{
            let mut item=json!({"id":entry["id"],"name":entry["name"],"online":entry["online"],"local":entry["local"],"version":entry["version"],"control":entry["control"],"updates":entry["updates"],
                "template_image_tags":entry["template_image_tags"]==true});
            if lookup("node","overview").is_some_and(|op|self.mode_for(op,field(entry,"id"),"")==Mode::Allow){
                item["snapshot"]=entry["snapshot"].clone();
                self.filter_metrics(field(entry,"id"),&mut item["snapshot"]);
            }
            item
        }).collect())
    }
    pub fn check(&self, op: &Op, node: &str, resource: &str, data: &Value) -> Result<Mode> {
        let mode = self.mode_for(op, node, resource);
        ensure!(
            mode != Mode::Deny && (resource.is_empty() || self.permits(node, resource)),
            Msg("server.permission.denied")
        );
        if matches!(op.name, "package-install" | "package-install-plan") {
            ensure!(
                self.packages.iter().any(|pkg| data["component"] == *pkg),
                Msg("server.permission.component")
            );
        }
        if !self.templates.is_empty() && matches!(op.name, "deploy" | "preview") {
            let template = field(&data["config"], "template");
            ensure!(
                data.get("update_id").is_none() && self.templates.iter().any(|s| s == template),
                Msg("server.permission.templates")
            );
        }
        match op.name {
            "lifecycle" => ensure!(
                matches!(
                    field(data, "action"),
                    "start" | "stop" | "restart" | "rollback" | "reconcile"
                ),
                Msg("server.permission.delete")
            ),
            "source-access" => ensure!(
                matches!(
                    field(data, "action"),
                    "list" | "image" | "repositories" | "refs"
                ),
                Msg("server.permission.secrets")
            ),
            "service-control" if field(data, "action") == "update" => ensure!(
                self.rights.iter().any(|s| s == "install"),
                Msg("server.permission.install")
            ),
            "deploy" | "preview" if !self.permits(node, "") => {
                ensure!(
                    data["config"].get("connections").is_none(),
                    Msg("server.permission.connection")
                );
                if let Some(cfg) = data.get("config") {
                    ensure!(
                        cfg.get("source")
                            .and_then(Value::as_str)
                            .is_none_or(|src| src.is_empty())
                            || !field(cfg, "template").is_empty()
                            || !field(cfg, "repo").is_empty()
                            || cfg["method"] == "docker"
                            || !field(cfg, "compose_yaml").is_empty(),
                        Msg("server.permission.files")
                    );
                }
            }
            _ => {}
        }
        if op.name == "save-cleanup" && data["policy"]["mode"] == "auto" {
            return Ok(Mode::Ask);
        }
        Ok(mode)
    }
}
pub fn resource(op: &Op, data: &Value) -> Result<String> {
    Ok(match op.name {
        "personal-preview" | "personal-save" | "diagnose" => crate::util::text(data, "id")?.into(),
        "timeline" => field(data, "target").into(),
        "service-control" | "service-restart" | "service-config" | "docker-logs" => {
            field(data, "id").into()
        }
        "backup-status" => field(data, "id").into(),
        "deploy" if data.get("update_id").is_some() => crate::util::text(data, "update_id")?.into(),
        "deploy" | "preview" => {
            let cfg = &data["config"];
            let project = crate::util::text(cfg, "project")?;
            let instance = crate::util::text(cfg, "instance")?;
            if !crate::deploy::slug(project) || !crate::deploy::slug(instance) {
                bail!(Msg("server.permission.target"))
            }
            format!("{project}:{instance}")
        }
        "dependencies"
        | "dependency-attach"
        | "dependency-requests"
        | "client-list"
        | "client-plan"
        | "client-user"
        | "client-issue"
        | "client-revoke"
        | "dependency-plan"
        | "dependency-apply"
        | "dependency-branch-plan"
        | "dependency-branch"
        | "template-plan"
        | "template-apply"
        | "backup-create"
        | "backup-verify"
        | "backup-discard"
        | "installed-recipe"
        | "lifecycle"
        | "verify-instance"
        | "remove-instance"
        | "project-version"
        | "bind-domains" => crate::util::text(data, "id")?.into(),
        _ => String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_containers_are_not_exposed_in_the_node_summary() -> Result<()> {
        let nodes = json!([{"id":"local","snapshot":{"services":{"docker:db":{"cpu":0},"docker:front":{"cpu":1}}}}]);
        let policy: Policy = serde_json::from_value(json!({"targets":[{"node":"local"}],
            "operations":["node.overview","node.services"],"rights":["read"],
            "rules":[{"operation":"node.services","node":"local","resource":"docker:db","mode":"deny"}]}))?;
        let visible = policy.visible(&nodes);
        assert!(
            visible[0]["snapshot"]["services"]
                .get("docker:db")
                .is_none()
        );
        assert_eq!(visible[0]["snapshot"]["services"]["docker:front"]["cpu"], 1);
        Ok(())
    }

    #[test]
    fn client_hint_needs_overlapping_project_and_client_read_targets() -> Result<()> {
        let nodes = json!([{"id":"local","snapshot":{"privileges":{"enabled":["clients"]}}}]);
        let make = |name: &str, project: &str, instance: &str| -> Result<Policy> {
            Ok(serde_json::from_value(json!({
                "targets":[{"node":"local","project":project,"instance":instance}],
                "operations":[name], "rights":["read"]
            }))?)
        };
        let projects = make("node.projects", "office", "prod")?;
        let mut clients = make("node.client-list", "office", "prod")?;
        assert!(clients.shows_clients("local", &[&projects, &clients]));
        assert!(clients.shows_clients("local", &[&clients, &projects]));
        assert!(!clients.shows_clients("local", &[&clients]));
        assert!(!clients.shows_clients("edge", &[&projects, &clients]));
        assert!(!clients.shows_clients("local", &[&make("node.projects", "office", "dev")?]));
        clients.templates.push("wg-easy".into());
        assert!(!clients.shows_clients("local", &[&projects]));
        clients.templates.push("outline".into());
        assert!(clients.shows_clients("local", &[&projects]));
        clients.targets[0].instance.clear();
        let broad = make("node.projects", "office", "")?;
        assert!(clients.shows_clients("local", &[&projects]));
        assert!(clients.shows_clients("local", &[&broad]));
        assert!(!clients.shows_clients("local", &[&make("node.projects", "other", "")?]));
        clients.rules.push(Rule {
            node: "local".into(),
            operation: "node.client-list".into(),
            mode: Mode::Deny,
            ..Default::default()
        });
        assert!(!clients.shows_clients("local", &[&projects]));
        clients.rules.push(Rule {
            node: "local".into(),
            operation: "node.client-list".into(),
            mode: Mode::Allow,
            resource: "office:prod".into(),
        });
        assert!(clients.shows_clients("local", &[&projects]));
        assert!(!clients.shows_clients("local", &[&make("node.projects", "office", "dev")?]));
        assert!(clients.visible(&nodes)[0].get("clients_enabled").is_none());
        assert!(clients.visible(&nodes)[0].get("snapshot").is_none());
        Ok(())
    }

    #[test]
    fn docker_log_limits_are_not_granted_by_an_old_services_snapshot() -> Result<()> {
        let nodes = serde_json::json!([{"id":"local"}]);
        let mut grant: Policy = serde_json::from_value(serde_json::json!({
            "targets":[{"node":"local"}],"rights":["read"],"zones":["services"],
            "operations":["node.services"],"mode":"allow"
        }))?;
        let op = lookup("node", "docker-logs").unwrap();
        assert!(grant.mode_for(op, "local", "") == Mode::Deny);
        grant.prepare(&nodes)?;
        assert!(grant.mode_for(op, "local", "") == Mode::Allow);
        assert!(!op.applicable(false));
        Ok(())
    }

    #[test]
    fn client_read_rules_deny_legacy_ask_and_reject_new_ask() -> Result<()> {
        let nodes = serde_json::json!([{"id":"local"}]);
        let mut grant: Policy = serde_json::from_value(serde_json::json!({
            "targets":[{"node":"local"}],"rights":["read"],"zones":["clients"],"mode":"allow"
        }))?;
        grant.prepare(&nodes)?;
        for name in ["client-list", "client-plan"] {
            let op = lookup("node", name).unwrap();
            grant.rules = vec![Rule {
                node: "local".into(),
                operation: op.id(),
                mode: Mode::Ask,
                ..Default::default()
            }];
            assert_eq!(grant.mode_for(op, "local", ""), Mode::Deny);
            assert!(grant.prepare(&nodes).is_err());
            for mode in [Mode::Allow, Mode::Deny] {
                grant.rules[0].mode = mode;
                grant.prepare(&nodes)?;
                assert_eq!(grant.mode_for(op, "local", ""), mode);
            }
        }
        Ok(())
    }
    #[test]
    fn registry_is_unique_and_all_operations_opt_in() {
        let mut ids = std::collections::BTreeSet::new();
        for op in OPS {
            assert!(ids.insert(op.id()), "{}", op.id());
            assert!(matches!(op.scope, "panel" | "node"));
            assert!(matches!(op.right, "read" | "change" | "install" | "delete"));
            assert_eq!(
                op.title_key,
                format!("server.op.{}", op.id().replace('-', "_"))
            );
            for tag in crate::language::available("panel") {
                let language = crate::language::resolve("panel", tag);
                let label = op.title.presentation().render(language);
                assert!(
                    !label.trim().is_empty() && !label.contains("L-"),
                    "{} {tag}",
                    op.id()
                );
            }
            assert_eq!(Policy::default().mode_for(op, "local", ""), Mode::Deny);
        }
        assert!(lookup("panel", "api-keys").is_none());
        assert!(lookup("node", "transfer-source").is_none());
        assert!(lookup("node", "transfer-data").is_none());
    }
    #[test]
    fn template_and_service_scope_cannot_be_bypassed_by_an_alternative_payload() -> Result<()> {
        let mut policy: Policy = serde_json::from_value(json!({
            "targets":[{"node":"local","project":"shop"}],
            "zones":["applications","network"],"rights":["read","install","change"],
            "mode":"allow","templates":["uptime-kuma"],
            "rules":[{"operation":"node.lifecycle","node":"local","resource":"shop:prod","mode":"ask"}]
        }))?;
        policy.prepare(&json!([{"id":"local"}]))?;
        let life = lookup("node", "lifecycle").unwrap();
        assert_eq!(policy.mode_for(life, "local", "shop:prod"), Mode::Ask);
        assert_eq!(policy.mode_for(life, "local", "shop:dev"), Mode::Allow);
        assert!(
            policy
                .check(life, "local", "shop:prod", &json!({"action":"remove"}))
                .is_err()
        );
        assert!(
            policy
                .check(life, "other", "shop:prod", &json!({"action":"restart"}))
                .is_err()
        );
        assert!(
            policy
                .check(life, "local", "other:prod", &json!({"action":"restart"}))
                .is_err()
        );
        let deploy = lookup("node", "deploy").unwrap();
        let data = json!({"config":{"template":"uptime-kuma","project":"shop","instance":"test"}});
        assert!(policy.check(deploy, "local", "shop:test", &data).is_ok());
        let mut conflict = data;
        conflict["update_id"] = json!("shop:other");
        assert!(
            policy
                .check(deploy, "local", "shop:other", &conflict)
                .is_err()
        );
        assert_eq!(
            policy.mode_for(lookup("node", "ports-apply").unwrap(), "local", ""),
            Mode::Deny
        );
        policy.targets[0].project.clear();
        assert_eq!(
            policy.mode_for(lookup("node", "ports-apply").unwrap(), "local", ""),
            Mode::Ask
        );
        Ok(())
    }
}
