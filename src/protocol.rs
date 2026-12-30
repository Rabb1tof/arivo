//! Stateless Streamable HTTP MCP. Discovery is deliberately separate from
//! authorization: the same actor is checked again on every call.
use super::{Actor, OPS, OperationInput, Web, available, invoke, queue, unauthorized};
use crate::{
    permission::{Mode, Op},
    util::{field, text},
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use uuid::Uuid;

const PROTOCOL: &str = "2025-11-25";
const SCHEMA: &str = "arivo://openapi";

fn visible(actor: &Actor, op: &Op) -> bool {
    actor.policy.targets.iter().any(|t| {
        let id = format!("{}:{}", t.project, t.instance);
        actor.policy.mode_for(op, &t.node, &id) != Mode::Deny
            && (op.per_server() || op.name == "nodes" || t.node == "local")
    })
}

fn parameters(op: &Op, tool: bool) -> Value {
    let mut fields = json!({});
    let mut required = vec![];
    if op.scope == "node" && tool {
        fields["node"] = json!({"type":"string","description":"Идентификатор из списка серверов, например local"});
        required.push("node");
    }
    if op.right != "read" {
        fields["request_id"] = json!({"type":"string","format":"uuid","description":"Один UUID на изменение. При повторе отправьте тот же UUID и параметры."});
        if !matches!(
            op.name,
            "preview" | "detect" | "source-files" | "placement-review"
        ) {
            required.push("request_id")
        }
    }
    for key in [
        "id",
        "version",
        "check",
        "target",
        "domain",
        "project",
        "instance",
        "action",
        "name",
        "channel",
        "repo",
        "branch",
        "directory",
        "series",
        "template",
        "preview",
        "release",
        "confirmation",
    ] {
        fields[key] = json!({"type":"string"});
    }
    match op.name {
        "deploy" | "preview" => {
            fields["config"] = json!({"type":"object","required":["project","instance","method"],"properties":{
                "project":{"type":"string"},"instance":{"type":"string"},"method":{"enum":["compose","docker","systemd"]},
                "source":{"type":"string","description":"Образ, относительный путь на VPS или имя файла из Git"},
                "build":{"type":"string","description":"Команда сборки профиля systemd"},
                "start":{"type":"string","description":"Команда запуска из профиля или собственная команда"},
                "template":{"type":"string"},"port":{"type":"integer"},"publish":{"type":"integer"},
                "repo":{"type":"string"},"branch":{"type":"string"},"service":{"type":"string"},
                "domains":{"type":"array","items":{"type":"string"}},"env":{"type":"object","writeOnly":true},
                "connections":{"type":"object","description":"Только идентификаторы разрешённых подключений"}},
                "example":{"project":"demo","instance":"test","method":"docker","source":"nginx:alpine","port":80}});
            if op.name == "deploy" {
                fields["launch_guard"] = json!({"type":"object","description":"Получите при предпросмотре существующего инстанса. Передавайте без изменений при подтверждении."});
            }
            fields["config"]["properties"]["bind"] = json!({"type":"integer","oneOf":[{"const":0},{"minimum":1024,"maximum":65535}],"description":"0 или локальный порт. Для панели AdGuard Home нужен локальный порт от 1024 без внешней публикации и доменов"});
            fields["config"]["properties"]["dns"] = json!({"type":"object","description":"Только adguard-home. Привязка TCP и UDP 53 к частному IPv4 из dns-options. При установке владелец подтверждает доступ.",
                "required":["interface","address","clients","confirm"],"additionalProperties":false,
                "properties":{"interface":{"type":"string"},"address":{"type":"string","format":"ipv4"},
                    "clients":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string"},"description":"Частные IPv4 и подсети CIDR клиентов без пересечений"},
                    "confirm":{"const":true}}});
            fields["config"]["properties"]["template"] = json!({"type":"string","description":"headscale требует один домен HTTPS и порт 8080. adguard-home требует bind, dns, порт 3000 и ADMIN_PASSWORD для первой установки"});
            fields["config"]["properties"]["log_rotation"] = json!({
                "type":"object","additionalProperties":false,"required":["size_mib","files"],
                "description":"Docker и Compose. Размер и число файлов на контейнер при подтверждённом развёртывании. По умолчанию 10 МиБ × 3. Явные параметры logging в Compose имеют приоритет.",
                "properties":{"size_mib":{"type":"integer","minimum":1,"maximum":1024},
                "files":{"type":"integer","minimum":1,"maximum":100}}
            });
            fields["edit"] = json!({"type":"boolean"});
            fields["update_id"] = json!({"type":"string","description":"Вместо config для обновления ранее проверенной версии. Передайте check из project-version. Для новых настроек нужен config и подтверждение владельца."});
            fields["check"] = json!({"type":"string","description":"Обязателен с update_id. Используйте точный результат project-version, если условия запуска не изменились."});
            fields["preview"] = json!({"type":"string","description":"Хеш из ответа preview обязателен для Compose"});
            if op.name == "preview" {
                required.push("config")
            }
        }
        "lifecycle" => {
            required.extend(["id", "action"]);
            fields["action"] = json!({"enum":["start","stop","restart","rollback","reconcile"]});
        }
        "service-control" => {
            required.extend(["id", "action"]);
            fields["action"] = json!({"enum":["start","stop","restart","check","update"]});
        }
        "service-restart" | "service-config" | "project-version" | "verify-instance"
        | "remove-instance" | "bind-domains" => {
            required.push("id");
            fields["id"] =
                json!({"type":"string","description":"Идентификатор из projects или services"});
            if op.name == "remove-instance" {
                required.extend([
                    "confirmation",
                    "expected_release",
                    "expected_changed",
                    "expected_publish",
                    "expected_others",
                    "previous_domains",
                    "delete_data",
                ]);
                fields["delete_data"] =
                    json!({"type":"boolean","description":"Явно выберите, удалять ли данные"});
            }
        }
        "detect" => {
            required.extend(["repo", "branch"]);
        }
        "log-export" | "service-log-export" => {
            required.push("target");
            fields["lines"] = json!({"enum":[500,2000,10000]});
            if op.name == "service-log-export" {
                fields["container"] = json!({"type":"string"});
            }
        }
        "history" => {
            fields["range"] = json!({"type":"integer","description":"Период в секундах"});
        }
        "start-release" => {
            required.extend(["ids", "version"]);
            fields["ids"] = json!({"type":"array","items":{"type":"string"}});
        }
        "source-access" => {
            fields["action"] = json!({"enum":["list","image","repositories","refs"]});
            required.push("action");
        }
        "test-channel" | "channel-set" => {
            required.push("channel");
            fields["channel"] = json!({"enum":["telegram","discord","mail","webhook"]});
        }
        _ => {}
    }
    // Do not suggest parameters unrelated to this operation.
    let fields = fields.as_object_mut().unwrap();
    fields.retain(|name, _| {
        required.contains(&name.as_str())
            || name == "request_id"
            || match op.name {
                "deploy" | "preview" => matches!(
                    name.as_str(),
                    "config" | "update_id" | "edit" | "check" | "preview" | "launch_guard"
                ),
                "events" | "log-export" | "service-log-export" | "history" => {
                    matches!(
                        name.as_str(),
                        "target" | "lines" | "series" | "range" | "container"
                    )
                }
                "detect" => name == "directory",
                "source-access" => matches!(name.as_str(), "id" | "repo" | "project"),
                _ => false,
            }
    });
    // Keep tool and HTTP request models in sync, including the optimistic
    // concurrency fields used by the existing UI.
    let extra: &[(&str, &str, bool)] = match op.name {
        "profile-save" => &[
            ("id", "string", false),
            ("revision", "string", false),
            ("settings", "object", true),
        ],
        "profile-delete" => &[
            ("id", "string", true),
            ("revision", "string", true),
            ("confirm", "boolean", true),
        ],
        "profile-review" | "profile-exceptions" | "profile-apply" => &[
            ("node", "string", true),
            ("id", "string", true),
            ("instance", "string", false),
            ("created", "integer", op.name != "profile-review"),
            ("plan", "string", op.name != "profile-review"),
            ("only", "strings", op.name == "profile-apply"),
            ("exceptions", "strings", op.name == "profile-exceptions"),
            ("confirm", "boolean", op.name == "profile-apply"),
            ("impact", "boolean", false),
        ],
        "trigger-list" | "care-options" => &[("node", "string", true)],
        "trigger-test" | "trigger-save" => &[
            ("node", "string", true),
            ("id", "string", false),
            ("generation", "integer", false),
            ("rule", "object", true),
            ("confirm", "boolean", false),
        ],
        "trigger-check" | "trigger-pause" | "trigger-delete" => &[
            ("node", "string", true),
            ("id", "string", true),
            ("generation", "integer", true),
            ("paused", "boolean", op.name == "trigger-pause"),
            ("confirm", "boolean", op.name == "trigger-delete"),
        ],
        "care-plan" | "care-start" => &[
            ("servers", "array", true),
            ("min_free_mib", "integer", false),
            ("created", "integer", op.name == "care-start"),
            ("start", "integer", false),
            ("end", "integer", false),
            ("id", "string", op.name == "care-start"),
            ("confirm", "boolean", op.name == "care-start"),
            ("impact", "boolean", false),
        ],
        "care-resume" | "care-stop" => &[
            ("id", "string", true),
            ("cycle", "integer", true),
            ("confirm", "boolean", true),
            ("impact", "boolean", false),
        ],
        "detect" => &[
            ("project", "string", false),
            ("git_access", "string", false),
        ],
        "source-files" => &[("directory", "string", false), ("method", "string", true)],
        "source-access" => &[
            ("page", "integer", false),
            ("private", "boolean", false),
            ("image", "string", false),
            ("query", "string", false),
            ("git_access", "string", false),
        ],
        "deploy" | "preview" => &[
            ("expected_config", "string", false),
            ("delivery", "string", false),
            ("external_https", "boolean", false),
            ("merge_env", "boolean", false),
            ("remove_env", "strings", false),
            ("keep_compose", "boolean", false),
        ],
        "bind-domains" => &[
            ("expected_config", "string", true),
            ("direct_running", "boolean", false),
            ("domains", "strings", false),
            ("previous_domains", "strings", false),
            ("publish", "integer", false),
            ("redirect_aliases", "boolean", false),
            ("direct_public", "boolean", false),
        ],
        "project-version" => &[("review_targets", "boolean", false)],
        "verify-instance" => &[("release", "string", true)],
        "remove-instance" => &[
            ("expected_release", "string", true),
            ("expected_changed", "integer", true),
            ("expected_publish", "integer", true),
            ("expected_others", "strings", true),
            ("previous_domains", "strings", true),
        ],
        "git-rule" => &[("project", "string", true)],
        "save-rule" => &[("project", "string", true), ("rule", "object", true)],
        "services" => &[("refresh", "boolean", false)],
        "docker-logs" => &[("id", "string", true)],
        "service-log-read" => &[
            ("id", "string", true),
            ("container", "string", false),
            ("period", "integer", false),
            ("at", "integer", false),
        ],
        "service-restart" => &[("container", "string", false), ("phase", "string", false)],
        "service-config" => &[
            ("expected_access", "string", false),
            ("container", "string", false),
            ("phase", "string", false),
            ("monitor", "boolean", false),
            ("restart", "boolean", false),
            ("manage", "boolean", false),
        ],
        "disk-history" => &[("key", "string", true)],
        "disk-mount-plan" | "disk-mount" => &[
            ("target", "string", true),
            ("plan", "string", op.name == "disk-mount"),
            ("confirm", "boolean", op.name == "disk-mount"),
        ],
        "linux-account-plan" | "linux-account-apply" | "linux-account-delete" => &[
            ("action", "string", true),
            ("name", "string", true),
            ("group", "string", false),
            ("next_name", "string", false),
            ("login", "boolean", false),
            ("label", "string", false),
            ("prepared", "integer", op.right != "read"),
            ("plan", "string", op.right != "read"),
            ("confirm", "boolean", op.right != "read"),
            ("confirm_name", "string", op.right == "delete"),
        ],
        "ssh-access" => &[("user", "string", true)],
        "ssh-plan" | "ssh-apply" => &[
            ("user", "string", true),
            ("recovery", "string", true),
            ("action", "string", true),
            ("key", "string", false),
            ("minutes", "integer", false),
            ("id", "string", false),
            ("prepared", "integer", op.name == "ssh-apply"),
            ("plan", "string", op.name == "ssh-apply"),
            ("verified_access", "boolean", op.name == "ssh-apply"),
            ("confirm", "boolean", op.name == "ssh-apply"),
        ],
        "infrastructure" => &[
            ("node", "string", true),
            ("all", "boolean", false),
            ("target", "string", false),
            ("target_type", "string", false),
            ("impact", "boolean", false),
        ],
        "infrastructure-link" => &[
            ("node", "string", true),
            ("other_node", "string", true),
            ("from", "string", true),
            ("to", "string", true),
            ("action", "string", true),
        ],
        "unit-info" => &[("id", "string", true)],
        "unit-plan" | "unit-apply" => &[
            ("id", "string", true),
            ("action", "string", true),
            ("limits", "object", false),
            ("plan", "string", op.name == "unit-apply"),
            ("confirm", "boolean", op.name == "unit-apply"),
        ],
        "service-control" => &[
            ("project", "boolean", false),
            ("check", "string", false),
            ("container", "string", false),
            ("phase", "string", false),
        ],
        "timeline" => &[
            ("kind", "string", false),
            ("project", "string", false),
            ("target", "string", false),
            ("actor", "string", false),
            ("outcome", "string", false),
            ("from", "integer", false),
            ("to", "integer", false),
            ("before", "integer", false),
            ("limit", "integer", false),
        ],
        "events" => &[("kind", "string", false), ("after", "integer", false)],
        "traffic" => &[
            ("iface", "string", false),
            ("days", "integer", false),
            ("period", "string", false),
        ],
        "software" | "scan-software" | "scan-updates" => {
            &[("node", "string", true), ("source", "string", false)]
        }
        "update-center" => &[("node", "string", true)],
        "version-source" => &[
            ("node", "string", true),
            ("key", "string", true),
            ("source", "string", true),
        ],
        "version-reminder" => &[
            ("offer", "string", false),
            ("node", "string", true),
            ("key", "string", true),
            ("action", "string", true),
            ("version", "string", true),
        ],
        "probe-options" => &[("node", "string", true)],
        "probe-list" => &[
            ("node", "string", true),
            ("id", "string", false),
            ("instance", "string", false),
        ],
        "probe-save" => &[
            ("node", "string", true),
            ("observer", "string", true),
            ("site", "object", true),
            ("interval", "integer", true),
            ("threshold", "integer", true),
        ],
        "probe-run" | "probe-delete" | "probe-pause" => &[
            ("node", "string", true),
            ("observer", "string", true),
            ("id", "string", true),
            ("confirm", "boolean", op.name == "probe-delete"),
            ("paused", "boolean", op.name == "probe-pause"),
        ],
        "diagnose" => &[("node", "string", true), ("id", "string", true)],
        "app-update-plan" => &[
            ("targets", "array", true),
            ("start", "integer", false),
            ("end", "integer", false),
        ],
        "app-update-start" => &[
            ("targets", "array", true),
            ("id", "string", true),
            ("created", "integer", true),
            ("start", "integer", true),
            ("end", "integer", true),
            ("confirm", "boolean", true),
            ("reviewed", "boolean", false),
        ],
        "app-update-stop" => &[
            ("id", "string", true),
            ("generation", "integer", true),
            ("intent", "string", true),
            ("confirm", "boolean", true),
        ],
        "app-update-resume" => &[
            ("id", "string", true),
            ("generation", "integer", true),
            ("confirm", "boolean", true),
            ("start", "integer", false),
            ("end", "integer", false),
        ],
        "job-preview" => &[("cron", "string", true), ("zone", "string", true)],
        "job-save" => &[("job", "object", true)],
        "job-pause" | "job-delete" | "job-run" => &[
            ("id", "string", true),
            ("paused", "boolean", false),
            ("revision", "integer", false),
        ],
        "access-log" | "access-log-full" => &[
            ("from", "integer", false),
            ("to", "integer", false),
            ("before", "integer", false),
            ("host", "string", false),
            ("address", "string", false),
            ("port", "integer", false),
            ("status", "integer", false),
            ("instance", "string", false),
            ("origin", "string", false),
            ("agent", "string", false),
            ("denied", "boolean", false),
            ("limit", "integer", false),
        ],
        "access-log-save" => &[
            ("settings", "object", true),
            ("confirm", "boolean", true),
            ("revision", "string", true),
            ("clear_history", "boolean", false),
        ],
        "access-log-clear" => &[("confirm", "boolean", true)],
        "backup-status" => &[
            ("id", "string", false),
            ("snapshot", "string", false),
            ("offset", "integer", false),
            ("instances_offset", "integer", false),
            ("limit", "integer", false),
        ],
        "backup-save" => &[
            ("settings", "object", true),
            ("stored", "boolean", true),
            ("initialize", "boolean", true),
        ],
        "backup-create" => &[
            ("id", "string", true),
            ("release", "string", true),
            ("lineage", "string", false),
            ("destination", "string", true),
            ("running", "boolean", true),
            ("confirm", "boolean", true),
        ],
        "backup-verify" => &[
            ("id", "string", true),
            ("snapshot", "string", true),
            ("destination", "string", false),
            ("confirm", "boolean", true),
            ("keep", "boolean", false),
        ],
        "backup-discard" => &[
            ("id", "string", true),
            ("key", "string", true),
            ("confirm", "boolean", true),
        ],
        "advisories" => &[
            ("query", "string", false),
            ("status", "string", false),
            ("offset", "integer", false),
        ],
        "advisory-check" => &[("vendor", "boolean", false)],
        "advisory-defer" => &[
            ("key", "string", true),
            ("reason", "string", false),
            ("until", "integer", false),
            ("resume", "boolean", false),
        ],
        "dependencies" => &[
            ("id", "string", true),
            ("artifact", "string", false),
            ("offset", "integer", false),
            ("query", "string", false),
        ],
        "dependency-attach" => &[
            ("id", "string", true),
            ("release", "string", true),
            ("artifact", "string", true),
            ("document", "object", true),
            ("confirm", "boolean", true),
        ],
        "dns-options" => &[("id", "string", false)],
        "dependency-requests" => &[("id", "string", true)],
        "client-list" => &[("id", "string", true), ("offset", "integer", false)],
        "client-plan" | "client-user" | "client-issue" | "client-revoke" => &[
            ("id", "string", true),
            ("action", "string", true),
            ("target", "string", op.name == "client-revoke"),
            ("name", "string", op.name == "client-user"),
            ("prepared", "integer", op.right != "read"),
            ("plan", "string", op.right != "read"),
            ("confirm", "boolean", op.right != "read"),
        ],
        "dependency-plan" => &[
            ("id", "string", true),
            ("release", "string", true),
            ("reference", "string", false),
            ("expires", "integer", false),
        ],
        "dependency-apply" => &[
            ("id", "string", true),
            ("release", "string", true),
            ("reference", "string", true),
            ("expires", "integer", true),
            ("plan", "string", true),
            ("confirm", "boolean", true),
        ],
        "dependency-branch-plan" | "dependency-branch" => &[
            ("id", "string", true),
            ("release", "string", true),
            ("artifact", "string", true),
            ("base", "string", true),
            ("changes", "array", true),
            ("public_npm", "boolean", false),
        ],
        "template-plan" => &[("id", "string", true), ("values", "object", false)],
        "template-apply" => &[
            ("id", "string", true),
            ("values", "object", false),
            ("approval", "object", true),
        ],
        "package-requirements" => &[
            ("method", "string", true),
            ("git", "boolean", false),
            ("ssh", "boolean", false),
            ("runtime", "string", false),
        ],
        "package-install-plan" => &[("component", "string", true)],
        "package-upgrade-plan" => &[
            ("packages", "strings", true),
            ("start", "integer", false),
            ("end", "integer", false),
        ],
        "package-install" | "package-upgrade" => &[
            ("component", "string", op.name == "package-install"),
            ("packages", "strings", op.name == "package-upgrade"),
            ("plan", "string", true),
            ("transaction", "string", true),
            ("start", "integer", true),
            ("end", "integer", true),
            ("confirm", "boolean", true),
            ("impact", "boolean", false),
        ],
        "package-cancel" => &[("id", "string", true), ("confirm", "boolean", true)],
        "server-reboot" => &[
            ("boot", "string", true),
            ("confirmation", "string", true),
            ("confirm", "boolean", true),
        ],
        "catalog-check" => &[("package", "object", false)],
        "catalog-apply" => &[("hash", "string", true)],
        "installed-recipe" => &[("id", "string", true)],
        "personal-preview" => &[("id", "string", true), ("release", "string", true)],
        "personal-save" => &[
            ("node", "string", true),
            ("id", "string", true),
            ("release", "string", true),
            ("plan", "string", true),
            ("name", "string", true),
            ("confirm", "boolean", true),
        ],
        "personal-templates" => &[("node", "string", true)],
        "personal-template" => &[("node", "string", true), ("id", "string", true)],
        "personal-delete" => &[
            ("node", "string", true),
            ("id", "string", true),
            ("plan", "string", true),
            ("confirm", "boolean", true),
        ],
        "save-cleanup" => &[
            ("policy", "object", true),
            ("expected", "object", false),
            ("expected_revision", "string", false),
        ],
        "cleanup-preview" => &[
            ("only", "strings", false),
            ("policy", "object", false),
            ("cursor", "object", false),
        ],
        "cleanup-run" => &[
            ("confirmed", "string", true),
            ("only", "strings", false),
            ("cursor", "object", false),
        ],
        "release-track" => &[("track", "string", true)],
        "start-release" => &[
            ("track", "string", false),
            ("accept_prerelease", "boolean", false),
        ],
        "retry-release" => &[
            ("plan_id", "string", true),
            ("generation", "integer", true),
            ("step", "integer", true),
            ("server", "string", true),
            ("version", "string", true),
            ("track", "string", true),
            ("accept_prerelease", "boolean", false),
        ],
        "system-update" => &[
            ("action", "string", true),
            ("version", "string", false),
            ("track", "string", false),
            ("accept_prerelease", "boolean", false),
        ],
        "access-stage" | "access-check" | "domain-check" => &[("domain", "string", true)],
        "access-ip" => &[("enabled", "boolean", true)],
        "access-lan" => &[("enabled", "boolean", true), ("host", "string", false)],
        "access-mode" => &[("mode", "string", true)],
        "access-domain" => &[
            ("domain", "string", true),
            ("action", "string", true),
            ("enabled", "boolean", false),
        ],
        "port-status" => &[
            ("port", "integer", true),
            ("id", "string", false),
            ("local", "integer", false),
            ("preferred", "integer", false),
        ],
        "ports-preview" => &[("change", "object", true)],
        "ports-apply" => &[
            ("change", "object", true),
            ("acknowledged", "boolean", true),
            ("key", "string", true),
        ],
        "proxy-preview" => &[("engine", "string", true)],
        "proxy-apply" => &[
            ("engine", "string", true),
            ("acknowledged", "boolean", true),
            ("key", "string", true),
        ],
        "proxy-confirm" | "proxy-cancel" | "ports-confirm" | "ports-cancel" => {
            &[("ticket", "string", true)]
        }
        "route-save" => &[
            ("host", "string", true),
            ("target", "string", true),
            ("port", "integer", true),
            ("kind", "string", true),
            ("enabled", "boolean", true),
            ("previous", "string", false),
        ],
        "route-check" => &[("host", "string", true)],
        "route-delete" => &[("host", "string", true), ("expected", "object", true)],
        "route-firewall" => &[
            ("target", "string", true),
            ("confirmation", "string", false),
        ],
        "retry-https" => &[("domain", "string", true), ("confirm", "boolean", true)],
        "channels" => &[("node", "string", false)],
        "test-channel" => &[
            ("node", "string", false),
            ("language_revision", "string", false),
        ],
        "channel-set" => &[("config", "object", true)],
        "retry-delivery" => &[("id", "integer", true), ("channel", "string", true)],
        "rules-set" => &[("node", "string", false), ("rules", "object", true)],
        "invite" => &[
            ("name", "string", true),
            ("address", "string", true),
            ("local", "boolean", false),
            ("control", "boolean", false),
            ("updates", "boolean", false),
        ],
        "revoke" => &[("id", "string", true)],
        "rollback-panel" => &[("expected", "string", false)],
        "migration-review" => &[
            ("source", "string", true),
            ("node", "string", true),
            ("mode", "string", true),
            ("instance", "string", true),
            ("as_instance", "string", false),
            ("bind", "integer", false),
        ],
        "migration-start" => &[
            ("id", "string", true),
            ("source", "string", true),
            ("node", "string", true),
            ("confirm_data", "boolean", true),
            ("confirm_pause", "boolean", false),
            ("confirm_stop", "boolean", false),
            ("confirm_parallel", "boolean", false),
        ],
        "migration-status" => &[
            ("id", "string", true),
            ("source", "string", true),
            ("node", "string", true),
        ],
        "placement-review" => &[
            ("mode", "string", true),
            ("targets", "strings", true),
            ("config", "object", false),
            ("source", "string", false),
            ("instance", "string", false),
            ("data_ready", "boolean", false),
        ],
        "placement-start" => &[
            ("id", "string", true),
            ("config", "object", false),
            ("confirm_parallel", "boolean", false),
        ],
        "placement-stop" => &[("id", "string", true), ("confirm_stop", "boolean", true)],
        "placements" => &[("id", "string", false)],
        "update-checks" => &[("enabled", "boolean", false)],
        "domain-catalog" => &[
            ("node", "string", false),
            ("action", "string", false),
            ("zones", "boolean", false),
            ("names", "strings", false),
        ],
        _ => &[],
    };
    for &(key, kind, mandatory) in extra {
        fields.insert(
            key.into(),
            if kind == "strings" {
                json!({"type":"array","items":{"type":"string"}})
            } else {
                json!({"type":kind})
            },
        );
        if mandatory && !required.contains(&key) {
            required.push(key)
        }
    }
    match op.name {
        "linux-account-plan" | "linux-account-apply" | "linux-account-delete" => {
            let mut actions = vec![];
            if op.right != "delete" {
                actions.extend([
                    "user-create",
                    "user-edit",
                    "group-create",
                    "group-rename",
                    "join",
                    "leave",
                ]);
            }
            if op.right != "change" {
                actions.extend(["user-delete", "group-delete"]);
            }
            fields["action"] = json!({"enum":actions});
            fields["name"] = json!({"type":"string","pattern":"^[a-z][a-z0-9_-]{0,30}$","description":"Логин Linux или имя группы для операций group-*"});
            fields["group"] = json!({"type":"string","description":"Основная группа для user-create, дополнительная для join и leave"});
            fields["next_name"] =
                json!({"type":"string","description":"Новое имя пустой группы для group-rename"});
            fields["login"] = json!({"type":"boolean","description":"Для user-create и user-edit. Открыть интерактивную оболочку bash. Пароль не задаётся"});
            fields["label"] = json!({"type":"string","maxLength":64,"description":"Краткое описание пользователя Linux. Не передавайте секреты"});
            if op.right != "read" {
                fields["confirm"] = json!({"const":true});
                fields["prepared"] = json!({"type":"integer","description":"Время из linux-account-plan. План действует 15 минут"});
            }
            if op.right == "delete" {
                fields["confirm_name"] =
                    json!({"type":"string","description":"Повторите имя удаляемой записи"});
            } else if op.right == "change" {
                fields["confirm_name"] = json!({"type":"string","description":"Для повторного group-create при наличии previous_gid в плане проверьте правила доступа по имени и повторите имя группы"});
            }
        }
        "ssh-plan" | "ssh-apply" => {
            fields["action"] = json!({"enum":["grant","revoke"]});
            fields["recovery"] = json!({"type":"string","description":"Локальный пользователь с другим постоянным ключом для резервного входа"});
            fields["minutes"] = json!({"type":"integer","minimum":15,"maximum":1440,"description":"Срок доступа в минутах от времени предпросмотра, для grant"});
            fields["key"] = json!({"type":"string","maxLength":16384,"description":"Одна строка публичного ключа для grant. Приватные ключи запрещены"});
            fields["id"] = json!({"type":"string","format":"uuid","description":"Разрешение из ssh-access, для revoke"});
            if op.name == "ssh-apply" {
                fields["verified_access"] = json!({"const":true,"description":"Проверен независимый вход по резервному ключу"});
                fields["confirm"] = json!({"const":true});
            }
        }
        "infrastructure" => {
            fields["target_type"] = json!({"enum":["instance","service","key"]});
            fields["target"] = json!({"type":"string","description":"Ключ объекта или полное имя инстанса/службы согласно target_type"});
        }
        "infrastructure-link" => {
            fields["action"] = json!({"enum":["add","remove"]});
            fields["from"] = json!({"type":"string","description":"Ключ потребителя с карты"});
            fields["to"] = json!({"type":"string","description":"Ключ зависимости с карты"});
        }
        "dependency-branch-plan" | "dependency-branch" => {
            fields["base"] = json!({"type":"string","description":"Ветка, указывающая на установленный коммит Git"});
            fields["artifact"] =
                json!({"type":"string","description":"Полный SHA из dependencies"});
            fields["changes"] = json!({"type":"array","minItems":1,"maxItems":8,"items":{
            "type":"object","required":["name","source","version","target"],"additionalProperties":false,
            "properties":{
                "source":{"enum":["requirements.txt","package-lock.json"]},
                "name":{"type":"string"},"version":{"type":"string","description":"Текущая точная версия"},
                "target":{"type":"string","description":"Новая точная числовая версия"}
            }}});
            fields["public_npm"] = json!({"type":"boolean","description":"Разрешить отправку названий и целевых версий выбранных публичных npm-пакетов в registry.npmjs.org"});
            if op.name == "dependency-branch" {
                required.extend(["confirm", "approval"]);
                fields.insert("confirm".into(),json!({"const":true,"description":"Явное согласие на отдельную ветку. Токен вводит владелец при подтверждении в панели"}));
                fields.insert("approval".into(),json!({"type":"object","description":"Объект approval из dependency-branch-plan без изменений",
                    "required":["repo","branch","files","plan"],"additionalProperties":false,
                    "properties":{"repo":{"type":"string"},"branch":{"type":"string"},"files":{"type":"array","items":{"type":"string"}},"plan":{"type":"string"}}}));
            }
        }
        "release-track" | "start-release" | "retry-release" | "system-update" => {
            fields["track"] = json!({"enum":["installed","stable","prerelease"],"description":"Канал установщика, стабильные версии или предрелизы"});
            if op.name == "retry-release" {
                fields["plan_id"] = json!({"type":"string","format":"uuid","description":"Идентификатор plan.id из panel.release"});
                fields["generation"] = json!({"type":"integer","minimum":0,"description":"Текущая версия очереди plan.generation"});
                fields["step"] = json!({"type":"integer","minimum":0,"description":"Индекс прерванного шага с нуля"});
                fields["server"] =
                    json!({"type":"string","description":"Идентификатор сервера этого шага"});
            }
            if op.name != "release-track" {
                fields["accept_prerelease"] = json!({"type":"boolean","description":"Для установки предварительной версии явно передайте true"});
            }
            if op.name == "system-update" {
                fields["action"] = json!({"enum":["status","check","apply","rollback"]});
            }
        }
        "personal-save" | "personal-delete" => {
            fields["plan"] = json!({"type":"string","description":"Действующий план из personal-preview для сохранения, из personal-template для удаления."});
            fields["confirm"] = json!({"const":true});
        }
        "bind-domains" => {
            fields["expected_config"] = json!({"type":"string","pattern":"^[a-f0-9]{64}$","description":"Текущая config_version инстанса из projects. Повторно получите настройки при конфликте."});
            fields["direct_running"] = json!({"type":"boolean","description":"Только при proxy.engine=none укажите runtime.running из свежего projects. true разрешает немедленный перезапуск, false допускает изменение только остановленного инстанса. При runtime.unknown=true дождитесь проверки. Для Caddy и Traefik поле не передавайте."});
        }
        "placement-start" => {
            fields["confirm_parallel"] = json!({"type":"boolean","description":"Если в placement-review получено parallel_required=true, передайте true только после проверки риска. Несколько экземпляров могут обработать задачу дважды. Для остановки источника после переноса нужен отдельный placement-stop."});
        }
        "placement-stop" => {
            fields["confirm_stop"] = json!({"const":true,"description":"Подтвердите остановку источника. Внешний прокси требует отдельной проверки владельцем на странице размещения."});
        }
        "deploy" | "preview" => {
            fields["expected_config"] = json!({"type":"string","pattern":"^[a-f0-9]{64}$","description":"При edit передавайте исходную config_version из projects. Изменение адресов требует свежей версии."});
            fields["delivery"] = json!({"enum":["polling","worker","webhook"],"description":"Для профиля из detect. Опрос и фоновый обработчик работают без публикации, а для вебхука нужны домен и порт."});
            fields["external_https"] = json!({"type":"boolean","description":"Подтверждён собственный HTTPS-прокси для вебхука."});
        }
        "unit-plan" | "unit-apply" => {
            fields["action"] = json!({"enum":["enable","disable","limits"]});
            fields["limits"] = json!({"type":"object","additionalProperties":false,"properties":{
                "cpu_percent":{"type":"integer","minimum":0},"memory_high_mib":{"type":"integer","minimum":0},"tasks_max":{"type":"integer","minimum":0}
            }});
        }
        "migration-review" | "migration-start" | "migration-status" => {
            fields["source"] =
                json!({"type":"string","description":"Идентификатор исходного сервера"});
            fields["node"] =
                json!({"type":"string","description":"Идентификатор другого, целевого сервера"});
            if op.name == "migration-review" {
                fields["mode"] = json!({"enum":["move","copy"],"description":"Перенос с остановкой источника или независимая копия"});
                fields["instance"] = json!({"type":"string","description":"Инстанс на источнике, например store:prod"});
                fields["as_instance"] = json!({"type":"string","description":"Новое имя инстанса без проекта. По умолчанию сохраняется прежнее имя"});
                fields["bind"] = json!({"type":"integer","minimum":0,"maximum":65535,"description":"Локальный порт нового инстанса. Ноль оставляет выбор серверу"});
            } else if op.name == "migration-start" {
                fields["confirm_data"] = json!({"const":true,"description":"Согласие на передачу данных и ключей самого приложения"});
                fields["confirm_pause"] =
                    json!({"type":"boolean","description":"Обязательно для работающего источника"});
                fields["confirm_stop"] = json!({"type":"boolean","description":"При move работающий источник останется остановленным"});
                fields["confirm_parallel"] = json!({"type":"boolean","description":"При copy работающего инстанса разрешает два активных экземпляра"});
            }
        }
        "profile-save" => {
            fields["settings"] = json!({"type":"object","required":["name"],"additionalProperties":false,
              "properties":{"name":{"type":"string","maxLength":80},"minutes":{"enum":[1,5]},"packages":{"type":"array","maxItems":12,"uniqueItems":true,"items":{"enum":crate::packages::COMPONENTS}},
              "retention":{"type":"integer","minimum":1,"maximum":3650},"proxy":{"enum":["none","caddy","traefik"]},"managed_ssh":{"type":"boolean"},
              "thresholds":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"integer","minimum":1,"maximum":100}},
              "backup":{"type":"object","additionalProperties":false,"required":["cron","zone","verify"],"properties":{"cron":{"type":"string"},"zone":{"type":"string"},"verify":{"type":"boolean"}}}}});
        }
        "trigger-test" | "trigger-save" => {
            fields["rule"] = json!({"type":"object","required":["name","signal","action"],"additionalProperties":false,"properties":{
                "name":{"type":"string","maxLength":80},"signal":{"enum":["service","disk","updates"]},"service":{"type":"string","description":"Идентификатор из списка services, для события service"},
                "action":{"enum":["notify","restart","cleanup"]},"threshold":{"type":"integer","minimum":1,"maximum":100},
                "delay":{"type":"integer","minimum":0,"maximum":1440},"cooldown":{"type":"integer","minimum":1,"maximum":10080},
                "dry_run":{"type":"boolean","default":true},"ask":{"type":"boolean","description":"Запрашивать решение для перезапуска"}}});
        }
        "care-plan" | "care-start" => {
            fields["servers"] = json!({"type":"array","minItems":1,"maxItems":8,"items":{"type":"object","required":["node"],"additionalProperties":false,"properties":{
                "node":{"type":"string"},"services":{"type":"array","maxItems":32,"items":{"type":"string"}},
                "backups":{"type":"array","maxItems":12,"items":{"type":"string"}},"packages":{"type":"array","maxItems":128,"items":{"type":"string","description":"Имя пакета вместе с архитектурой"}},
                "apps":{"type":"array","maxItems":12,"items":{"type":"string"}},"channels":{"type":"array","items":{"enum":["telegram","discord","mail","webhook"]}}
            }}});
            fields["min_free_mib"] =
                json!({"type":"integer","minimum":1,"maximum":1_000_000_000,"default":512});
        }
        "app-update-plan" | "app-update-start" => {
            fields["targets"] = json!({"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","required":["node","id"],"properties":{"node":{"type":"string"},"id":{"type":"string"}}}});
        }
        "dependency-plan" | "dependency-apply" => {
            fields["reference"] = json!({"type":"string","maxLength":240,"description":"Ветка, тег или полный SHA Git. Для Docker образ из того же репозитория с тегом или digest. Для Compose без Git оставьте строку пустой."});
            fields["release"] =
                json!({"type":"string","description":"Действующий релиз из dependencies."});
            fields["expires"] = json!({"type":"integer","description":"Срок действия плана в секундах Unix. Для новой проверки не передавайте."});
            if op.name == "dependency-apply" {
                fields["confirm"] = json!({"const":true});
                fields["plan"] = json!({"type":"string","description":"Идентификатор из dependency-plan. Применяется только после одобрения владельца."});
            }
        }
        "package-requirements" => {
            fields["method"] = json!({"enum":["docker","compose","systemd"]});
            fields["runtime"] = json!({"enum":["python","python-venv","node","dotnet"],"description":"Проверить инструменты для запуска системной службы. Команды проекта не выполняются."});
            fields["git"] = json!({"type":"boolean","description":"Нужен репозиторий Git. URL и данные доступа не передаются."});
            fields["ssh"] =
                json!({"type":"boolean","description":"Нужен клиент OpenSSH для репозитория."});
        }
        "package-install-plan" | "package-install" => {
            fields["component"] = json!({"type":"string","enum":crate::packages::COMPONENTS});
        }
        "cleanup-preview" | "cleanup-run" => {
            fields["cursor"] = json!({"type":"object","description":"Для продолжения просмотра передайте next_cursor из предыдущей страницы без изменений. При подтверждении используйте cursor и confirmed проверенной страницы. После удаления начните просмотр заново."});
        }
        "app-update-stop" => {
            fields["intent"] = json!({"type":"string","enum":["pause","cancel"],"description":"Приостановить или явно завершить очередь после паузы. Используйте generation из app-update-status."});
        }
        "backup-status" => {
            fields["instances_offset"] = json!({"type":"integer","minimum":0,"description":"Список instances с id, count, latest, checked, protected. Перейдите к next_instances_offset, пока значение не равно null."});
            fields["id"] = json!({"type":"string","description":"Инстанс для списка копий в формате проект:инстанс. В instances перечислены доступные инстансы с архивами, в том числе удалённые."});
            fields["snapshot"] = json!({"type":"string","pattern":"^[0-9a-f]{64}$","description":"При указанном id найдите один снимок по полному номеру. Сверьте destination с исходной версией настроек хранилища."});
            fields["offset"] = json!({"type":"integer","minimum":0,"description":"Ответ содержит items, offset, total и next_offset. Последняя страница возвращает null в next_offset. При backup_protocol=2 поле items[].lineage различает одноимённые установки. retention_pending означает сбой очистки, он не отменяет результат восстановления."});
            fields["limit"] = json!({"type":"integer","minimum":1,"maximum":100});
        }
        "backup-create" | "backup-verify" => {
            fields["destination"] = json!({"type":"string","pattern":"^[0-9a-f]{64}$","description":"Текущая версия настроек из backup-status.destination. Изменение требует новой проверки."});
            if op.name == "backup-create" {
                fields["running"] = json!({"type":"boolean","description":"Точное значение projects.runtime.running. true подтверждает временную остановку записи, false требует уже остановленный инстанс."});
                fields["release"] = json!({"type":"string","description":"Текущий projects.runtime.release выбранного инстанса."});
                fields["lineage"] = json!({"type":"string","pattern":"^[0-9a-f]{32}$","description":"Идентификатор установки из projects.runtime.lineage. Для задания по расписанию обязателен."});
            }
        }
        "backup-save" => {
            fields["settings"] = json!({"type":"object","required":["kind","namespace","keep","password"],
                "properties":{"kind":{"enum":["local","s3","sftp"]},"namespace":{"type":"string","maxLength":40},"keep":{"type":"integer","minimum":1,"maximum":90},
                "password":{"type":"string","minLength":16,"writeOnly":true},"endpoint":{"type":"string","description":"Адрес HTTPS для S3 или доменное имя для SFTP"},
                "bucket":{"type":"string"},"region":{"type":"string"},"login":{"type":"string"},
                "access_key":{"type":"string","writeOnly":true},"secret_key":{"type":"string","writeOnly":true}}});
        }
        "client-list" | "client-plan" | "client-user" | "client-issue" | "client-revoke" => {
            fields["id"] = json!({"type":"string","description":"Установленный инстанс шаблона Outline или Headscale в формате проект:инстанс"});
            if op.name == "client-list" {
                fields["offset"] = json!({"type":"integer","minimum":0,"description":"Начало страницы. Используйте next_offset для продолжения, null означает конец списка."});
            } else {
                let actions: &[&str] = match op.name {
                    "client-user" => &["add-user"],
                    "client-issue" => &["issue-key", "invite"],
                    "client-revoke" => &["revoke-key", "expire-invite", "disconnect"],
                    _ => &[
                        "add-user",
                        "issue-key",
                        "invite",
                        "revoke-key",
                        "expire-invite",
                        "disconnect",
                    ],
                };
                fields["action"] = json!({"enum":actions,"description":"issue-key и revoke-key для Outline. В Headscale expire-invite отзывает приглашение, disconnect требует повторного входа узла"});
                fields["name"] = json!({"type":"string","maxLength":32,"description":"Только для issue-key и add-user. Публичное имя без секретов"});
                fields["target"] = json!({"type":"string","pattern":"^[a-f0-9]{64}$","description":"Для остальных действий передайте target выбранной записи из client-list. Никогда не передавайте сам ключ"});
                if op.right != "read" {
                    fields["confirm"] = json!({"const":true});
                    fields["plan"] = json!({"type":"string","description":"План из client-plan. Изменения подтверждает владелец, только он получает новый секрет"});
                    fields["prepared"] = json!({"type":"integer","description":"Время из client-plan. Срок действия плана 15 минут"});
                }
            }
        }
        "template-apply" => {
            fields["approval"] = json!({"type":"object","required":["plan","expires","confirm"],"properties":{
                "plan":{"type":"string","description":"План из template-plan"},"expires":{"type":"integer"},"confirm":{"const":true},
                "major":{"type":"boolean"},"reviewed_legacy":{"type":"boolean"}}});
        }
        "catalog-check" => {
            fields["package"] = json!({"type":"object","required":["payload","signature"],"properties":{"payload":{"type":"string"},"signature":{"type":"string"}}});
        }
        "job-pause" | "job-delete" | "job-run" => {
            fields["revision"] = json!({"type":"integer","minimum":0,"description":"Версия задания из jobs для проверки перед действием."});
        }
        "job-save" => {
            fields["job"] = json!({"type":"object","required":["action","targets","cron","zone","title"],"properties":{
                "id":{"type":"string","description":"Идентификатор существующего задания. Для создания пропустите."},
                "revision":{"type":"integer","minimum":0,"description":"При редактировании обязательна текущая версия из jobs. Для старого задания 0. Паузу меняет только job-pause."},
                "window_minutes":{"type":"integer","minimum":1,"maximum":60,"description":"Допустимое опоздание начала резервного копирования относительно слота. По умолчанию пять минут."},
                "backup":{"type":"object","description":"Обязательно для action=backup. Сверяются release и lineage из projects.runtime, running и destination. При обновлении релиза расписание сохраняется, при замене инстанса требуется новая сверка.","required":["release","lineage","running","destination"],"additionalProperties":false,
                    "properties":{"release":{"type":"string"},"lineage":{"type":"string","pattern":"^[0-9a-f]{32}$"},"running":{"type":"boolean"},"destination":{"type":"string","pattern":"^[0-9a-f]{64}$"}}},
                "action":{"enum":["updates","inventory","catalog","disks","cleanup","summary","backup"]},"instance":{"type":"string"},
                "verify":{"type":"boolean"},"targets":{"type":"array","items":{"type":"string"}},"zone":{"type":"string"},"cron":{"type":"string"},"title":{"type":"string"}}});
        }
        _ => {}
    }
    if op.name == "save-storage" {
        fields.insert("minutes".into(), json!({"type":"integer","enum":[1,5]}));
        required.push("minutes");
    }
    let extensible =
        op.zone != "clients" && !matches!(op.name, "dependency-branch-plan" | "dependency-branch");
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":extensible})
}

fn contract(actor: &Actor) -> Value {
    let mut paths = json!({});
    let mut ids = std::collections::BTreeSet::new();
    for op in OPS
        .iter()
        .filter(|o| actor.policy.full_spec || visible(actor, o))
    {
        let mut params = vec![];
        let path = if op.scope == "node" {
            params.push(
                json!({"name":"node","in":"path","required":true,"schema":{"type":"string"}}),
            );
            format!("/nodes/{{node}}/{}", op.name)
        } else {
            format!("/panel/{}", op.name)
        };
        let name = op.id();
        ids.insert(name.clone());
        paths[path] = json!({"post":{"operationId":name,"tags":[op.zone],"summary":op.title,
            "x-action":op.right,"x-requires-confirmation":op.needs_human(),
            "parameters":params,"requestBody":{"required":true,"content":{"application/json":{"schema":parameters(op,false)}}},
            "responses":{"200":{"description":"Данные или результат операции"},"202":{"description":"Ожидает решения или выполняется. Проверьте operation_id."},
            "400":{"description":"Проверьте параметры, актуальность версии и состояние задачи"},"401":{"description":"Срок ключа истёк или ключ отозван"},
            "403":{"description":"Доступ не выдан для этой цели или действия"}}}});
    }
    paths["/capabilities"] = json!({"get":{"operationId":"capabilities","summary":"Права этого ключа на каждой цели","responses":{"200":{"description":"Цели, операции и режимы"}}}});
    paths["/operations/{id}"] = json!({"get":{"operationId":"result","summary":"Проверить операцию","parameters":[{"in":"path","name":"id","required":true,"schema":{"type":"string","format":"uuid"}}],"responses":{"200":{"description":"Состояние и результат без секретов"}}}});
    json!({"openapi":"3.1.0","info":{"title":"Arivo API","version":env!("CARGO_PKG_VERSION"),"description":"Список операций описывает протокол. Права и режимы определяет GET /capabilities. Для записи используйте request_id либо заголовок Idempotency-Key."},
        "servers":[{"url":"/api/v1/control"}],"components":{"securitySchemes":{"apiKey":{"type":"http","scheme":"bearer"}}},"security":[{"apiKey":[]}],"paths":paths,"x-operation-count":ids.len()})
}
pub(super) async fn spec(State(s): State<Web>, h: HeaderMap) -> Response {
    let Some(a) = Actor::lookup(&s, &h).await else {
        return unauthorized();
    };
    Json(contract(&a)).into_response()
}

fn tool_name(op: &Op) -> String {
    format!("{}_{}", op.scope, op.name.replace('-', "_"))
}

async fn rpc(s: &Web, a: &Actor, method: &str, params: &Value) -> Result<Value> {
    match method {
        "initialize" => {
            let version = match field(params, "protocolVersion") {
                "2025-03-26" => "2025-03-26",
                "2025-06-18" => "2025-06-18",
                _ => PROTOCOL,
            };
            Ok(
                json!({"protocolVersion":version,"capabilities":{"tools":{},"resources":{}},"serverInfo":{"name":"arivo","version":env!("CARGO_PKG_VERSION")},
                "instructions":"Запросите capabilities и спецификацию arivo://openapi. Согласование выполняет человек. Перед повтором изменения проверьте его номер."}),
            )
        }
        "ping" => Ok(json!({})),
        "resources/list" => Ok(
            json!({"resources":[{"name":"Arivo OpenAPI","uri":SCHEMA,"mimeType":"application/json","description":if a.policy.full_spec{"Все операции панели"}else{"Операции текущего ключа"}}]}),
        ),
        "resources/read" => {
            let uri = text(params, "uri")?;
            let spec = contract(a);
            let result = if uri == SCHEMA {
                spec
            } else {
                let zone = uri
                    .strip_prefix("arivo://openapi/")
                    .context("Неизвестный ресурс")?;
                let mut spec = spec;
                spec["paths"]
                    .as_object_mut()
                    .context("Контракт недоступен")?
                    .retain(|_, v| v["post"]["tags"][0] == zone);
                ensure!(
                    spec["paths"].as_object().is_some_and(|p| !p.is_empty()),
                    "Неизвестная зона"
                );
                spec
            };
            Ok(
                json!({"contents":[{"uri":uri,"mimeType":"application/json","text":result.to_string()}]}),
            )
        }
        "resources/templates/list" => Ok(
            json!({"resourceTemplates":[{"name":"OpenAPI по зонам","uriTemplate":"arivo://openapi/{zone}","mimeType":"application/json"}]}),
        ),
        "tools/list" => {
            let mut tools = vec![
                json!({"name":"capabilities","description":"Доступные цели и ограничения","inputSchema":{"type":"object","properties":{}}}),
                json!({"name":"operation_result","description":"Статус запроса","inputSchema":{"type":"object","required":["id"],"properties":{"id":{"type":"string","format":"uuid"}}}}),
            ];
            for op in OPS.iter().filter(|o| visible(a, o)) {
                tools.push(json!({"name":tool_name(op),"description":op.title,"inputSchema":parameters(op,true),
                    "annotations":{"readOnlyHint":op.right=="read","destructiveHint":op.right=="delete"}}));
            }
            Ok(json!({"tools":tools}))
        }
        "tools/call" => {
            let name = text(params, "name")?;
            let mut args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let answer: Result<Value> = async {
                if name == "capabilities" {
                    return available(s, a).await;
                }
                if name == "operation_result" {
                    return queue::status(s, a, Uuid::parse_str(text(&args, "id")?)?).await;
                }
                let op = OPS
                    .iter()
                    .find(|o| tool_name(o) == name)
                    .context("Неизвестный инструмент")?;
                let node = if op.scope == "node" {
                    text(&args, "node")?.to_owned()
                } else {
                    "local".into()
                };
                if op.scope == "node" {
                    args.as_object_mut()
                        .context("Укажите параметры вызова")?
                        .remove("node");
                }
                invoke(s, a, op.scope, &node, op.name, args).await
            }
            .await;
            let (is_error, answer) = match answer {
                Ok(value) => (false, value.to_string()),
                Err(e) => (true, e.to_string()),
            };
            Ok(json!({"content":[{"type":"text","text":answer}],"isError":is_error}))
        }
        _ => bail!("Метод не поддерживается"),
    }
}

pub(super) async fn mcp(
    State(s): State<Web>,
    h: HeaderMap,
    OperationInput(body): OperationInput,
) -> Response {
    let Some(a) = Actor::lookup(&s, &h).await else {
        return unauthorized();
    };
    if h.get("mcp-protocol-version")
        .is_some_and(|v| !matches!(v.to_str(), Ok(PROTOCOL | "2025-03-26" | "2025-06-18")))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let id = &body["id"];
    let method = field(&body, "method");
    if body["jsonrpc"] != "2.0"
        || method.is_empty()
        || (!id.is_null() && !id.is_string() && !id.is_i64())
    {
        return Json(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Неверный запрос JSON-RPC"}})).into_response();
    }
    if body.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let result = rpc(&s, &a, method, &body["params"]).await;
    Json(match result{
        Ok(v)=>json!({"jsonrpc":"2.0","id":id,"result":v}),
        Err(e)=>json!({"jsonrpc":"2.0","id":id,"error":{"code":if e.to_string()=="Метод не поддерживается"{-32601}else{-32602},"message":e.to_string()}}),
    }).into_response()
}
