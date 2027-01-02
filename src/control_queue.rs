//! Small durable receipts survive retries and reconnects. Unapproved request
//! bodies (including env variables) exist only in the bounded in-memory queue.
use super::{Actor, Denied, Grant, Mode, Op, Web, authorize, execute, node_call};
use crate::{
    language::{Msg, Text},
    now,
    review_text::ReviewText,
    trace::Trace,
    util::{digest, field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

// Derived from the validated proposal only. The command, approval stamp
// and idempotency fingerprint remain independent of display preferences.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ReviewContext {
    Placement {
        instance: String,
        parallel_required: bool,
    },
    Cleanup {
        automatic: bool,
    },
}

#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    id: Uuid,
    actor_id: Uuid,
    kind: String,
    actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rule_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_error_key: Option<String>,
    op: String,
    title: String,
    node: String,
    resource: String,
    created: i64,
    expires: i64,
    state: String,
    fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    job_grant: Option<String>,
    boot: Uuid,
    summary: Value,
    #[serde(default, skip_serializing_if = "ReviewText::is_empty")]
    summary_labels: ReviewText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    review_context: Option<ReviewContext>,
    resolved_by: Option<String>,
    result: Option<Value>,
}
// A boot id alone cannot distinguish a long-running operation from one whose
// result could not be saved in this process. Track only live operation ids.
#[derive(Clone, Default)]
pub(super) struct Active(std::sync::Arc<std::sync::Mutex<BTreeSet<String>>>);
struct Execution(Active, String);

impl Active {
    fn claim(&self, id: Uuid) -> Result<Execution> {
        let key = id.to_string();
        ensure!(
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key.clone()),
            crate::language::Msg("server.automation.in_progress")
        );
        Ok(Execution(self.clone(), key))
    }

    fn state<'a>(&self, id: &str, state: &'a str, current: bool, expires: i64, at: i64) -> &'a str {
        match state {
            "pending" if expires <= at || !current => "expired",
            "running"
                if !current
                    || !self
                        .0
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains(id) =>
            {
                "unknown"
            }
            _ => state,
        }
    }
}

impl Drop for Execution {
    fn drop(&mut self) {
        self.0
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
    }
}

const VERIFY_RESULT: Msg = Msg("server.receipt.verify");
const REFUSED: Msg = Msg("server.receipt.failed");

impl Receipt {
    fn title_text(&self) -> Text {
        self.op
            .split_once('.')
            .and_then(|(scope, name)| crate::permission::lookup(scope, name))
            .map(|op| op.title.presentation())
            .unwrap_or_else(|| Text::original(&self.title))
    }
    fn actor_text(&self) -> Text {
        match (&self.rule_name, self.kind.as_str()) {
            (Some(name), "trigger") => Text {
                key: "server.receipt.rule",
                args: json!({"name":name}),
            },
            _ => Text::literal(&self.actor),
        }
    }

    fn effective(&self, s: &Web) -> &str {
        s.control.active.state(
            &self.id.to_string(),
            &self.state,
            self.boot == s.control.boot.0,
            self.expires,
            now(),
        )
    }
    fn reads_backup(&self, grant: &crate::permission::Policy) -> bool {
        self.op == "node.backup-create"
            && !self.resource.is_empty()
            && grant.permits(&self.node, &self.resource)
            && crate::permission::lookup("node", "backup-status")
                .is_some_and(|read| grant.mode_for(read, &self.node, &self.resource) == Mode::Allow)
    }

    fn public(&self, s: &Web, reads_backup: bool) -> Value {
        let state = self.effective(s);
        let mut view = json!({"operation_id":self.id,"actor":self.actor,"kind":self.kind,"operation":self.op,
            "title":self.title,"node":self.node,"resource":self.resource,"created":self.created,"expires":self.expires,
            "state":state,"summary":self.summary,"resolved_by":self.resolved_by,"result":self.result});
        let summary = self.summary_labels.show(&self.summary);
        if summary.as_object().is_some_and(|fields| !fields.is_empty()) {
            view["summary_display"] = summary;
        }
        // The operation ID is immutable. A display change must never touch
        // the stored receipt, fingerprint or approved parameters.
        if let Some((scope, name)) = self.op.split_once('.')
            && let Some(op) = crate::permission::lookup(scope, name)
        {
            view["title"] = json!(op.title);
            view["title_key"] = json!(op.title.0);
        }
        if self.rule_name.is_some() && self.kind == "trigger" {
            let actor = self.actor_text();
            view["actor"] = json!(actor.to_string());
            view["labels"]["actor"] = json!(actor);
        }
        if let Some(context) = &self.review_context {
            view["review_context"] = json!(context);
        }
        if state == "unknown" {
            view["result"] = json!({"error":VERIFY_RESULT});
            view["result_error_key"] = json!(VERIFY_RESULT.0);
        } else if state == "failed"
            && let Some(message) = self.result.as_ref().and_then(|r| r["error"].as_str())
        {
            if self.result_error_key.as_deref() == Some(REFUSED.0) {
                view["result"]["error"] = json!(REFUSED);
                view["result_error_key"] = json!(REFUSED.0);
            } else {
                view["result"]["error"] = json!(Text::original(message).to_string());
            }
        }
        if self.op == "node.backup-create"
            && !reads_backup
            && let Some(result) = view["result"].as_object_mut()
        {
            // Permissions can be narrower now than when the owner approved.
            result.remove("snapshot");
            result.remove("index_pending");
        }
        view
    }
    async fn save(&self, s: &Web) -> Result<()> {
        s.node.db.save(&format!("receipt:{}", self.id), self).await
    }

    fn confirmed_os_action(&self) -> bool {
        let Some(value) = self.result.as_ref() else {
            return false;
        };
        self.state == "done"
            && self
                .op
                .strip_prefix("node.")
                .and_then(|op| crate::packages::confirmation(op, value))
                == Some(true)
    }

    async fn audited(
        &self,
        s: &Web,
        expected: Option<&'static str>,
        message: Text,
    ) -> Result<bool> {
        let key = self.id.to_string();
        let actor = match self.kind.as_str() {
            "key" => "api",
            "trigger" => "scheduler",
            _ => "member",
        };
        let outcome = match self.state.as_str() {
            "unknown" => Some((key.as_str(), actor, "unknown")),
            "failed" => Some((key.as_str(), actor, "failed")),
            _ => None,
        };
        let append = crate::store::Store::text_writer("operation", outcome, message, Value::Null);
        let mut next = self.clone();
        let key = format!("receipt:{}", self.id);
        s.node
            .db
            .finish_write(move |db| {
                let persist = |tx: &rusqlite::Connection, next: &Receipt| -> Result<()> {
                    let current = crate::store::get::<Receipt>(tx, &key)?;
                    match (current, expected) {
                        (Some(row), Some(before)) => ensure!(
                            row.fingerprint == next.fingerprint
                                && row.boot == next.boot
                                && row.state == before,
                            crate::language::Msg("server.automation.request_changed")
                        ),
                        (None, None) => {}
                        _ => bail!(crate::language::Msg("server.automation.reviewed")),
                    }
                    crate::store::put(tx, &key, next)
                };
                let tx = db.transaction()?;
                persist(&tx, &next)?;
                if let Err(error) = append(&tx) {
                    if expected != Some("running") || !next.confirmed_os_action() {
                        return Err(error);
                    }
                    // The node already confirmed the OS operation. Roll back
                    // any partial journal write, then persist the sanitized
                    // receipt alone under the same running-state guard.
                    drop(tx);
                    next.result
                        .as_mut()
                        .ok_or(crate::language::Msg("server.automation.result"))?["audit_failed"] =
                        json!(true);
                    let retry = db.transaction()?;
                    persist(&retry, &next)?;
                    retry.commit()?;
                    return Ok(true);
                }
                tx.commit()?;
                Ok(false)
            })
            .await
    }

    async fn finish(&mut self, s: &Web) {
        // Only retry the local write. The target action can already have
        // succeeded, including one-time credentials that are never persisted.
        let message = Text {
            key: match self.state.as_str() {
                "done" => "server.receipt.done",
                "unknown" => "server.receipt.unknown",
                _ => "server.receipt.error",
            },
            args: json!({"actor":self.actor_text(),"node":self.node,"title":self.title_text()}),
        };
        for delay in [0, 100, 250, 600] {
            if delay > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            }
            match self.audited(s, Some("running"), message.clone()).await {
                Ok(audit_failed) => {
                    if audit_failed && let Some(result) = &mut self.result {
                        result["audit_failed"] = json!(true);
                    }
                    return;
                }
                Err(e) if e.is::<rusqlite::Error>() => {}
                Err(_) => break,
            }
        }
        self.state = "unknown".into();
        self.result = Some(json!({"error":VERIFY_RESULT.english()}));
        // If even this write fails, dropping Execution makes the durable
        // running claim read as unknown on retries, in the inbox and on restart.
        let _ = self
            .audited(
                s,
                Some("running"),
                Text {
                    key: "server.receipt.missing",
                    args: json!({"node":self.node,"title":self.title_text()}),
                },
            )
            .await;
    }
}
pub(super) struct Pending {
    actor: Actor,
    operation: &'static Op,
    data: Value,
    expires: i64,
    snapshot: String,
}

fn summary(data: &Value) -> Value {
    let mut result = json!({});
    for (name, src) in [
        ("", data),
        ("config.", &data["config"]),
        ("settings.", &data["settings"]),
        ("job.", &data["job"]),
    ] {
        for key in [
            "project",
            "source",
            "update_id",
            "snapshot",
            "component",
            "impact",
            "end",
            "release",
            "instance",
            "method",
            "template",
            "branch",
            "version",
            "port",
            "bind",
            "publish",
            "service",
            "id",
            "channel",
            "action",
            "enabled",
            "window_minutes",
            "generation",
            "revision",
            "intent",
            "plan_id",
            "server",
            "step",
            "delete_data",
            "target",
            "domain",
            "kind",
            "endpoint",
            "bucket",
            "namespace",
            "keep",
            "cron",
            "zone",
            "host",
            "mode",
            "engine",
            "minutes",
        ] {
            let value = &src[key];
            if value.is_boolean()
                || value.is_number()
                || value
                    .as_str()
                    .is_some_and(|s| s.len() <= 150 && !s.contains(['?', '@', '\n', '\r']))
            {
                result[format!("{name}{key}")] = value.clone();
            }
        }
        for key in ["ids", "targets", "domains", "ports"] {
            if let Some(items) = src[key].as_array() {
                let public=items.iter().take(32).filter_map(|v|{
                    if let Some(t)=v.as_str(){
                        return (t.len()<=255&&!t.contains(['\n','?','@'])).then(||json!(t))
                    }
                    if key=="ports" {return Some(json!({"host":v["host"].as_u64(),"target":v["target"].as_u64(),"public":v["public"].as_bool(),"protocol":field(v,"protocol").chars().take(4).collect::<String>()}))}
                    None
                }).collect::<Vec<_>>();
                result[format!("{name}{key}")] = json!(public);
            }
        }
    }
    if let Some(vars) = data["config"]["env"].as_object() {
        result["variables"] = json!(vars.len())
    }
    if data["config"].get("compose_yaml").is_some() {
        result["compose"] = json!(format!(
            "Загруженный файл · {}",
            &digest(field(&data["config"], "compose_yaml"))[..12]
        ))
    }
    if let Some(cfg) = data.get("config")
        && !field(cfg, "repo").is_empty()
        && let Ok(url) = url::Url::parse(field(cfg, "repo"))
    {
        result["git"] = json!(format!(
            "{}{}",
            url.host_str().unwrap_or_default(),
            url.path()
        ));
    }
    result
}

#[derive(Default)]
struct Checked {
    stamp: String,
    revision: String,
    cleanup_revision: Option<String>,
    job_revision: Option<u64>,
    deadline: Option<i64>,
    review: Value,
    summary_labels: ReviewText,
    review_context: Option<ReviewContext>,
    launch_guard: Option<Value>,
    builds: Option<String>,
}

// API and MCP share this check at proposal time and again when the owner
// approves. The root executor repeats it under deployment.lock. A saved
// instance's direct flag can outlive a change of the server's proxy mode.
async fn binding_review(s: &Web, node: &str, data: &Value, app: &Value) -> Result<String> {
    let version = data["expected_config"]
        .as_str()
        .filter(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
        .ok_or(crate::language::Msg("server.automation.config"))?;
    ensure!(
        app["config_version"] == version,
        crate::deploy::STALE_CONFIG
    );
    if let Some(previous) = data.get("previous_domains") {
        ensure!(previous == &app["domains"], crate::deploy::STALE_CONFIG);
    }
    let domains = data
        .get("domains")
        .map(|value| {
            value
                .as_array()
                .ok_or(crate::language::Msg("server.apps.domain_list"))
        })
        .transpose()?;
    if let Some(names) = domains {
        ensure!(
            names.len() <= crate::catalog::MAX_DOMAINS,
            crate::language::Msg("server.automation.domains")
        );
        let mut unique = BTreeSet::new();
        for value in names {
            let host = crate::util::hostname(
                value
                    .as_str()
                    .ok_or(crate::language::Msg("server.automation.domain"))?,
            )?;
            ensure!(
                unique.insert(host),
                crate::language::Msg("server.deploy.duplicate")
            );
        }
    }
    let port = data
        .get("publish")
        .map(|v| {
            v.as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .ok_or(crate::language::Msg("server.deploy.check_external"))
        })
        .transpose()?;
    if let Some(value) = data.get("redirect_aliases") {
        let redirect = value
            .as_bool()
            .ok_or(crate::language::Msg("server.gateway.redirect_mode"))?;
        ensure!(
            !redirect
                || domains
                    .or_else(|| app["domains"].as_array())
                    .is_some_and(|names| names.len() >= 2),
            crate::language::Msg("server.deploy.redirect")
        );
    }
    ensure!(
        port.is_some() || domains.is_some() || data.get("redirect_aliases").is_some(),
        crate::language::Msg("server.deploy.address")
    );
    let runtime = &app["runtime"];
    ensure!(
        runtime["running"].is_boolean()
            && (runtime["unknown"].is_null() || runtime["unknown"] == false)
            && (runtime["publication_pending"].is_null()
                || runtime["publication_pending"] == false)
            && (runtime["recovery"].is_null() || runtime["recovery"] == ""),
        crate::runtime::BIND_STATE
    );
    let mode = crate::runtime::BIND_MODE;
    ensure!(
        data.get("direct_public").is_none_or(Value::is_boolean),
        mode
    );
    let proxy = node_call(s, node, "proxy", json!({})).await?;
    ensure!(
        proxy.get("managed").is_none_or(|v| v == true)
            && proxy["pending"].is_null()
            && proxy["trial"].is_null()
            && proxy["transition"]["state"] != "running",
        mode
    );
    let engine = field(&proxy, "engine");
    match engine {
        "none" => {
            let running = data["direct_running"].as_bool().ok_or(mode)?;
            ensure!(runtime["running"] == running, crate::runtime::BIND_STATE);
            let port = port.ok_or(mode)?;
            ensure!(
                (port > 0) == (data["direct_public"] == true)
                    && domains.is_none_or(Vec::is_empty)
                    && data["redirect_aliases"] != true,
                mode
            );
        }
        "caddy" | "traefik" => {
            ensure!(
                data.get("direct_running").is_none()
                    && data["direct_public"] != true
                    && app["direct_public"] != true,
                mode
            );
        }
        _ => bail!(mode),
    }
    Ok(engine.to_owned())
}

async fn snapshot(s: &Web, node: &str, op: &Op, data: &Value, resource: &str) -> Result<Checked> {
    let mut state = json!({"version":env!("CARGO_PKG_VERSION")});
    let mut review_context = None;
    let mut summary_labels = ReviewText::default();
    if !resource.is_empty() {
        let apps = node_call(s, node, "projects", json!({})).await?;
        if let Some(old) = apps
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == resource))
        {
            if op.name == "bind-domains" {
                state["binding_engine"] = json!(binding_review(s, node, data, old).await?);
            }
            state["current"] = json!({
                "release":old["runtime"]["release"],
                "changed":old["runtime"]["changed"],
                "config_version":old["config_version"],
                "domains":old["domains"],
                "publish":old["publish"],
                "running":old["runtime"]["running"],
                "unknown":old["runtime"]["unknown"]
            });
            if op.name == "backup-create" {
                state["current"]["lineage"] = old["runtime"]["lineage"].clone();
            }
            if op.name == "template-apply" {
                state["current"]["template"] = old["template"].clone();
            }
        } else if op.name == "bind-domains" {
            bail!(crate::language::Msg("server.automation.missing"));
        }
    }
    if op.name == "save-cleanup" {
        let current = node_call(s, node, "cleanup-policy", json!({})).await?;
        let (details, automatic) =
            crate::cleanup::Policy::review(&current, data, &mut summary_labels)?;
        state["launch"] = details;
        review_context = Some(ReviewContext::Cleanup { automatic });
        state["cleanup_revision"] = current["revision"].clone();
    }
    if op.name == "access-log-save" {
        let status = node_call(s, node, "access-log-settings", json!({})).await?;
        ensure!(
            status["revision"].is_string(),
            crate::language::Msg("server.automation.journal_version")
        );
        let policy: crate::requests::Settings = serde_json::from_value(status["settings"].clone())?;
        let (next, reset) = policy.check_save(data, true)?;
        state["access_policy"] = status["revision"].clone();
        let choice_text = |flag: bool| {
            Msg(if flag {
                "server.review_value.on"
            } else {
                "server.review_value.off"
            })
        };
        for (key, value) in [
            ("Сбор", next.enabled),
            ("Полные IP", next.full_ip),
            ("Учётные записи", next.identify),
            ("Распознавание клиентов", next.user_agent),
            ("Тип сети", next.network),
        ] {
            summary_labels.set(key, choice_text(value));
        }
        summary_labels.set(
            "История",
            Msg(if reset {
                "server.review_value.wipe"
            } else {
                "server.review_value.keep"
            }),
        );
        summary_labels.set("Источники",Text{key:"server.review_value.collection",args:json!({"panel":choice_text(next.panel).presentation(),"proxy":choice_text(next.proxy).presentation()})});
        summary_labels.set(
            "Хранение",
            Text {
                key: "server.review_value.retention",
                args: json!({"days":next.days,"mib":next.mib}),
            },
        );
        if next.projects.is_empty() {
            summary_labels.set(
                "Проекты через прокси",
                Msg("server.review_value.all_projects"),
            );
        }
        if next.domains.is_empty() {
            summary_labels.set(
                "Домены через прокси",
                Msg("server.review_value.all_domains"),
            );
        }
        let choice = |flag: bool| {
            if flag {
                "Включено"
            } else {
                "Выключено"
            }
        };
        let filter = |items: &[String], all: &str| {
            if items.is_empty() {
                json!(all)
            } else {
                json!(items)
            }
        };
        state["launch"] = json!({
            "История":if reset{"Удалится вся история обращений всех приложений на сервере"}else{"Сохраняется в пределах выбранных лимитов"},
            "Сбор":choice(next.enabled),"Полные IP":choice(next.full_ip),
            "Учётные записи":choice(next.identify),"Распознавание клиентов":choice(next.user_agent),
            "Тип сети":choice(next.network),"Источники":format!("Панель · {}, прокси · {}",choice(next.panel),choice(next.proxy)),
            "Проекты через прокси":filter(&next.projects,"Все проекты"),
            "Домены через прокси":filter(&next.domains,"Все домены"),
            "Хранение":format!("{} дн., до {} МиБ",next.days,next.mib)
        });
    }
    if op.name == "backup-create" {
        let status = node_call(s, node, "backup-status", json!({"id":resource,"limit":1})).await?;
        let target = crate::backups::Approval::from_status(&status, &state["current"])?;
        ensure!(
            data["release"] == target.release
                && data.get("lineage").is_none_or(|v| v == &target.lineage)
                && data["destination"] == target.destination
                && data["running"] == target.running
                && data["confirm"] == true,
            crate::backups::reconfirm()
        );
        summary_labels.set(
            "Настройки · Простой",
            Msg(if target.running {
                "server.review_value.backup"
            } else {
                "server.review_value.stopped"
            }),
        );
        state["destination"] = json!(target.destination);
        state["launch"] = json!({"Инстанс":resource,"Хранилище":&target.destination[..12],
            "Простой":if target.running{"Остановка записи на время копирования"}else{"Инстанс останется остановленным"}});
    }
    if op.name == "deploy" && data["config"].is_object() {
        let cfg = &data["config"];
        let mut query = json!({"config":cfg,"edit":data["edit"]==true,
            "placement":data["edit"]!=true,"merge_env":data["merge_env"]==true,
            "external_https":data["external_https"],"keep_compose":data["keep_compose"]==true,
            "remove_env":data["remove_env"].as_array().cloned().unwrap_or_default()});
        if let Some(delivery) = data.get("delivery") {
            query["delivery"] = delivery.clone();
        }
        if let Some(expected) = data.get("expected_config") {
            query["expected_config"] = expected.clone();
        }
        let reply = node_call(s, node, "preview", query).await?;
        ensure!(
            reply["choose_service"] != true
                && !reply["missing"].as_array().is_some_and(|v| !v.is_empty()),
            crate::language::Msg("server.automation.service")
        );
        if cfg["method"] == "compose" {
            ensure!(
                data["preview"].is_string() && data["preview"] == reply["hash"],
                crate::language::Msg("server.automation.compose_refresh")
            )
        }
        ensure!(
            reply["deployment_review"]
                .as_object()
                .is_some_and(|r| !r.is_empty()),
            crate::language::Msg("server.automation.conditions")
        );
        ensure!(
            reply["launch_plan"]["blocked"] != true,
            crate::language::Msg("server.automation.launch_review")
        );
        ensure!(
            data["edit"] != true
                || (reply["launch_plan"]["instance"] == resource
                    && reply["launch_guard"].is_object()),
            crate::language::Msg("server.automation.components")
        );
        ensure!(
            data.get("launch_guard")
                .is_none_or(|v| v == &reply["launch_guard"]),
            crate::language::Msg("server.automation.new_plan")
        );
        state["launch_guard"] = reply["launch_guard"].clone();
        state["launch"] = reply["deployment_review"].clone();
        for (name, value) in state["launch"].as_object().into_iter().flatten() {
            if let Some(source) = value.as_str() {
                summary_labels.deployment(
                    Msg("server.launch.settings").into(),
                    name,
                    source,
                    &reply["deployment_labels"][name],
                );
            }
        }
        if data["edit"] != true && cfg.get("image_tag").is_some() {
            let pins = crate::placement::reviewed_template_pins(
                &reply,
                text(cfg, "template")?,
                text(cfg, "image_tag")?,
            )?;
            let images = crate::placement::pin_summary(&pins);
            let name = crate::placement::image_summary(
                &mut summary_labels,
                Msg("server.launch.settings").into(),
                &images,
            );
            state["launch"][name] = json!(images);
        }
        state["builds"] = json!(crate::placement::reviewed_builds(&reply)?);
        state["review"] = json!([
            reply["hash"],
            reply["revision"],
            reply["bind"],
            reply["service"]
        ]);
    } else if op.name == "deploy" {
        let reply = node_call(
            s,
            node,
            "project-version",
            json!({"id":resource,"review_targets":true}),
        )
        .await?;
        ensure!(
            reply["launch_plan"]["blocked"] != true
                && reply["launch_plan"]["instance"] == resource
                && reply["launch_guard"].is_object()
                && data
                    .get("launch_guard")
                    .is_none_or(|v| v == &reply["launch_guard"]),
            crate::language::Msg("server.automation.new_plan")
        );
        state["launch_guard"] = reply["launch_guard"].clone();
        ensure!(
            reply["available"] == true
                && reply["check"].is_string()
                && reply["check"] == data["check"],
            crate::language::Msg("server.automation.version")
        );
        state["review"] = json!([reply["check"], reply["latest"]]);
        summary_labels.set(
            "Настройки · Обновление",
            Msg("server.review_value.verified"),
        );
        state["launch"] =
            json!({"Обновление":"Только проверенная версия с прежними условиями запуска"});
    }
    let mut deadline = None;
    // The catalog flow can replace the image behind a saved tag even
    // without an explicit image_tag. Older agents lack review_expires.
    if op.name == "template-apply"
        && (data.get("image_tag").is_some()
            || data["approval"]["unknown_version"] == true
            || s.fleet.supports_image_tags(node).await?)
    {
        let invalid = Msg("server.automation.app_plan");
        let approval: crate::template_update::Approval =
            serde_json::from_value(data["approval"].clone()).map_err(|e| invalid.because(e))?;
        let mut query = json!({"id":resource,"review_expires":approval.expires});
        for key in ["image_tag", "values"] {
            if let Some(value) = data.get(key) {
                query[key] = value.clone();
            }
        }
        let reply = node_call(s, node, "template-plan", query).await?;
        // A slow registry check can exhaust the original review window.
        // Recheck the same deadline after each round trip, never extend it.
        crate::template_update::check(&reply, &approval, now())?;
        ensure!(
            reply["id"] == resource
                && reply["expires"] == approval.expires
                && reply["proposed_tag"] == data["image_tag"]
                && reply["template"] == state["current"]["template"]
                && reply["release"].is_string()
                && reply["release"] == state["current"]["release"]
                && reply["selection_only"].is_boolean()
                && reply["unknown_version"].is_boolean(),
            invalid
        );
        let (before, after) = crate::placement::template_images(&reply)?;
        let images = format!("{before} → {after}");
        let name = crate::placement::image_summary(
            &mut summary_labels,
            Msg("server.launch.settings").into(),
            &images,
        );
        state["launch"][name] = json!(images);
        let impact = if reply["selection_only"] == true {
            Some(Msg("server.review_value.image_selection"))
        } else if reply["unknown_version"] == true {
            Some(Msg("server.review_value.image_unknown"))
        } else {
            None
        };
        if let Some(effect) = impact {
            let prefix =
                crate::runtime::deploy_review::labels::Line::from(Msg("server.launch.settings"));
            summary_labels.set(&format!("{} · impact", prefix.source), effect);
            state["launch"]["impact"] = json!(effect.presentation().english());
        }
        state["image_plan"] = json!(approval.plan);
        deadline = Some(approval.expires);
    }
    if op.scope == "panel" {
        if matches!(op.name, "invite" | "disable-fleet") {
            let current = s.fleet.status().await?;
            ensure!(
                data["revision"] == current["revision"],
                crate::language::Msg("server.automation.connections")
            );
            state["listener"] = current.clone();
            state["launch"] = if op.name == "invite" {
                let (name, address, port) = crate::fleet::Fleet::invitation(data)?;
                let local = data["local"] == true;
                let control = data["control"] == true;
                summary_labels.set(
                    "Настройки · Слушатель",
                    Text {
                        key: if local {
                            "server.review_value.tunnel"
                        } else {
                            "server.review_value.public"
                        },
                        args: json!({"port":port.to_string()}),
                    },
                );
                summary_labels.set(
                    "Настройки · Управление",
                    Msg(if control {
                        "server.review_value.allow"
                    } else {
                        "server.review_value.observe"
                    }),
                );
                summary_labels.set(
                    "Настройки · Обновление агента",
                    Msg(if control && data["updates"] == true {
                        "server.review_value.allow"
                    } else {
                        "server.review_value.off"
                    }),
                );
                summary_labels.set("Настройки · Приглашение", Msg("server.review_value.once"));
                json!({"Новое устройство":name,"Адрес":address,
                    "Слушатель":format!("TCP {port} · {}",if local{"только через локальный туннель"}else{"все сетевые интерфейсы IPv4"}),
                    "Управление":if control{"Разрешить"}else{"Только наблюдение"},
                    "Обновление агента":if control && data["updates"]==true{"Разрешить"}else{"Выключено"},
                    "Приглашение":"Одноразовое, действует 10 минут. Получит только владелец"})
            } else {
                summary_labels.set("Настройки · Последствия",Text{key:"server.review_value.disconnect",args:json!({"online":current["online"],"total":current["servers"],"count":current["invitations"]})});
                json!({"Последствия":format!("Прервётся управление удалёнными серверами. В сети {} из {}. Активные приглашения будут отозваны · {}",current["online"],current["servers"],current["invitations"])})
            };
        }
        if op.name == "rollback-panel" {
            let current = s.rollout.status().await?;
            ensure!(
                current["rollback"] == true
                    && current["rollback_version"].is_string()
                    && current["rollback_version"] == data["expected"],
                crate::language::Msg("server.automation.rollback")
            );
            state["launch"] = json!({"Текущая версия":current["current"],"Вернуть версию":current["rollback_version"]});
        }
        if matches!(op.name, "job-save" | "job-pause" | "job-delete" | "job-run") {
            let id = if op.name == "job-save" {
                field(&data["job"], "id")
            } else {
                field(data, "id")
            };
            if !id.is_empty() {
                let job = s
                    .node
                    .db
                    .load::<Value>(&format!("job:{id}"))
                    .await?
                    .ok_or(crate::language::Msg("server.automation.job"))?;
                state["job"] = json!([id, job["revision"].as_u64().unwrap_or(0), job["paused"]]);
            }
        }
        let nodes = s.fleet.nodes(&s.node).await?;
        if matches!(op.name, "placement-start" | "placement-stop") {
            let approval =
                s.placements
                    .approval_summary(&nodes, op.name, data, &mut summary_labels)?;
            state["launch"] = approval.details;
            deadline = approval.deadline;
            review_context = Some(ReviewContext::Placement {
                instance: approval.instance,
                parallel_required: approval.parallel_required,
            });
        }
        state["servers"] = Value::Array(
            nodes
                .as_array()
                .ok_or(crate::language::Msg("server.grant.nodes"))?
                .iter()
                .map(|r| json!([r["id"], r["control"], r["updates"], r["version"]]))
                .collect(),
        );
    }
    Ok(Checked {
        stamp: digest(state.to_string()),
        revision: state["review"][1].as_str().unwrap_or_default().into(),
        cleanup_revision: state["cleanup_revision"].as_str().map(str::to_owned),
        job_revision: state["job"][1].as_u64(),
        deadline,
        review: state["launch"].take(),
        summary_labels,
        review_context,
        launch_guard: state.get("launch_guard").filter(|v| v.is_object()).cloned(),
        builds: state["builds"].as_str().map(str::to_owned),
    })
}

async fn load(s: &Web, id: Uuid) -> Result<Option<Receipt>> {
    s.node.db.load(&format!("receipt:{id}")).await
}
fn fingerprint(a: &Actor, node: &str, op: &Op, data: &Value) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        a.id,
        a.generation,
        node,
        op.id(),
        data,
    ))?))
}

pub(super) async fn replay(s: &Web, a: &Actor, op: &Op, node: &str, data: &Value) -> Result<bool> {
    let Some(id) = data["request_id"]
        .as_str()
        .and_then(|v| Uuid::parse_str(v).ok())
    else {
        return Ok(false);
    };
    let hash = fingerprint(a, node, op, data)?;
    Ok(load(s, id)
        .await?
        .is_some_and(|r| r.actor_id == a.id && r.kind == a.kind && r.fingerprint == hash))
}

const JOB_CHANGES: [&str; 3] = ["panel.job-save", "panel.job-pause", "panel.job-delete"];

fn job_change(op: &str) -> bool {
    JOB_CHANGES.contains(&op)
}

// authorize() checked both the old and proposed targets under one grant.
// Pin that exact grant instead of retaining the deleted job or its secrets.
fn job_grant(a: &Actor) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        a.id,
        a.kind,
        a.generation,
        a.source,
        &a.policy,
    ))?))
}

// These panel actions require access to every current server under one
// assignment. Read only the IDs, including offline devices, in this snapshot.
fn job_nodes(db: &rusqlite::Connection) -> Result<Vec<String>> {
    let mut ids = db.prepare_cached(
        "SELECT 'local' UNION ALL SELECT substr(k,8) FROM kv WHERE k GLOB 'device:*'",
    )?;
    Ok(ids
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn job_allowed(policy: &crate::permission::Policy, op: &str, nodes: &[String]) -> bool {
    op.strip_prefix("panel.")
        .and_then(|name| crate::permission::lookup("panel", name))
        .is_some_and(|action| policy.check(action, "local", "", &Value::Null).is_ok())
        && nodes.iter().all(|id| policy.permits(id, ""))
}

impl Receipt {
    async fn job_visible(&self, s: &Web, a: &Actor) -> Result<bool> {
        if self.node != "local"
            || !self.resource.is_empty()
            || self.job_grant.as_ref() != Some(&job_grant(a)?)
        {
            return Ok(false);
        }
        let nodes = s.node.db.run(|db| job_nodes(db)).await?;
        Ok(job_allowed(&a.policy, &self.op, &nodes))
    }
}

pub(super) async fn job_replay(
    s: &Web,
    actors: &[Actor],
    op: &Op,
    node: &str,
    data: &Value,
) -> Result<Option<Value>> {
    if !job_change(&op.id()) {
        return Ok(None);
    }
    let Some(id) = data["request_id"]
        .as_str()
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        return Ok(None);
    };
    let Some(saved) = load(s, id).await? else {
        return Ok(None);
    };
    for actor in actors {
        if saved.actor_id == actor.id
            && saved.kind == actor.kind
            && saved.fingerprint == fingerprint(actor, node, op, data)?
            && saved.job_visible(s, actor).await?
        {
            return Ok(Some(saved.public(s, false)));
        }
    }
    bail!(Denied)
}

fn operation_visible(
    policy: &crate::permission::Policy,
    operation: &str,
    node: &str,
    target: &str,
) -> bool {
    let Some(name) = operation.strip_prefix("node.") else {
        return true;
    };
    if !matches!(
        name,
        "deploy"
            | "lifecycle"
            | "service-restart"
            | "service-control"
            | "bind-domains"
            | "remove-instance"
            | "dependency-apply"
            | "template-apply"
            | "package-upgrade"
            | "package-install"
            | "cleanup-run"
    ) {
        return true;
    }
    crate::permission::lookup("node", name).is_some_and(|op| {
        policy.permits(node, target) && policy.mode_for(op, node, target) != Mode::Deny
    })
}

pub(super) async fn status(s: &Web, a: &Actor, id: Uuid) -> Result<Value> {
    let record = load(s, id)
        .await?
        .filter(|r| r.actor_id == a.id && r.kind == a.kind)
        .ok_or(crate::language::Msg("server.automation.operation"))?;
    ensure!(
        operation_visible(&a.policy, &record.op, &record.node, &record.resource)
            && (!job_change(&record.op) || record.job_visible(s, a).await?),
        crate::language::Msg("server.automation.operation")
    );
    Ok(record.public(s, record.reads_backup(&a.policy)))
}
pub(super) async fn submit(
    s: &Web,
    a: &Actor,
    op: &'static Op,
    node: &str,
    data: Value,
    mode: Mode,
) -> Result<Value> {
    match prepare(s, a, op, node, data, mode).await? {
        Prepared::Saved(value) => Ok(value),
        Prepared::Run(work) => {
            let (receipt, pending, executing) = *work;
            run(s, receipt, pending, None, executing).await
        }
    }
}

enum Prepared {
    Saved(Value),
    Run(Box<(Receipt, Pending, Execution)>),
}

pub(in crate::api) async fn cancel_trigger(s: &Web, rule: Uuid, id: Uuid) -> Result<bool> {
    let mut pending = s.control.gate.lock().await;
    let Some(mut item) = load(s, id).await? else {
        return Ok(false);
    };
    if item.kind != "trigger" || item.actor_id != rule || item.state != "pending" {
        return Ok(false);
    }
    item.state = "expired".into();
    item.save(s).await?;
    pending.remove(&id);
    Ok(true)
}

// A trigger can only enqueue a reviewed action. It cannot reach the
// immediate branch or act as an owner. Re-check the live rule on approval.
pub(in crate::api) async fn ask_rule(
    s: &Web,
    request: super::automation::Proposal<'_>,
    data: Value,
) -> Result<()> {
    use crate::permission::{Policy, Target, lookup};
    let op = lookup("node", request.operation)
        .ok_or(crate::language::Msg("server.automation.rule_unknown"))?;
    ensure!(
        matches!(op.name, "service-restart" | "cleanup-run"),
        crate::language::Msg("server.automation.rule_denied")
    );
    let actor = Actor {
        id: request.id,
        source: None,
        kind: "trigger",
        diagnostic: false,
        name: request.title.to_string(),
        generation: request.generation,
        policy: Policy {
            mode: Mode::Ask,
            targets: vec![Target {
                node: request.node.into(),
                ..Default::default()
            }],
            operations: vec![op.id()],
            ..Default::default()
        },
    };
    let saved = prepare(s, &actor, op, request.node, data, Mode::Ask).await?;
    ensure!(
        matches!(saved, Prepared::Saved(_)),
        crate::language::Msg("server.automation.decision")
    );
    Ok(())
}

async fn prepare(
    s: &Web,
    a: &Actor,
    op: &'static Op,
    node: &str,
    mut data: Value,
    mode: Mode,
) -> Result<Prepared> {
    if op.zone == "clients" {
        // Validate even custom approval rules on reads before an untrusted
        // request can be summarized or kept in the volatile approval queue.
        crate::client_access::Request::parse(op.name, &data)?;
    }
    let id = Uuid::parse_str(text(&data, "request_id")?)
        .map_err(|e| crate::language::Msg("server.automation.id").because(e))?;
    let hash = fingerprint(a, node, op, &data)?;
    let repeat = |r: Receipt| -> Result<Prepared> {
        ensure!(
            r.actor_id == a.id
                && r.kind == a.kind
                && r.fingerprint == hash
                && (!job_change(&r.op) || r.job_grant.as_ref() == Some(&job_grant(a)?)),
            crate::language::Msg("server.operation.conflict")
        );
        Ok(Prepared::Saved(r.public(s, r.reads_backup(&a.policy))))
    };
    if let Some(existing) = load(s, id).await? {
        return repeat(existing);
    }
    let resource = crate::permission::resource(op, &data)?;
    let fresh = a.refresh(s).await?;
    if op.scope == "panel" {
        data.as_object_mut()
            .ok_or(crate::language::Msg("server.automation.object"))?
            .remove("request_id");
        if matches!(op.name, "invite" | "disable-fleet") {
            data["revision"] = s.fleet.status().await?["revision"].take();
        }
        if op.name == "rollback-panel" && data.get("expected").is_none() {
            data["expected"] = s.rollout.status().await?["rollback_version"].take();
        }
    }
    // Node receipts cannot collide with IDs supplied directly by other clients.
    else {
        data["request_id"] = json!(Uuid::new_v4());
    }
    if op.name == "deploy" {
        let object = data
            .as_object_mut()
            .ok_or(crate::language::Msg("server.automation.startup"))?;
        for key in [
            "reviewed_revision",
            "reviewed_builds",
            "placement_revision",
            "manual_create",
            "guard_launch",
            "delegated",
        ] {
            object.remove(key);
        }
    }
    let Checked {
        stamp,
        revision,
        cleanup_revision,
        job_revision,
        mut deadline,
        review,
        mut summary_labels,
        review_context,
        launch_guard,
        builds,
    } = if mode == Mode::Ask {
        snapshot(s, node, op, &data, &resource).await?
    } else {
        Checked::default()
    };
    let mut details = if op.name == "migration-start" {
        s.placements.migration_summary(&data, &mut summary_labels)?
    } else {
        summary(&data)
    };
    if details.get("compose").is_some()
        && let Some(file) = data["config"]["compose_yaml"].as_str()
    {
        summary_labels.set(
            "compose",
            Text {
                key: "server.review_value.file",
                args: json!({"hash":&digest(file)[..12]}),
            },
        );
    }
    if op.scope == "panel" && super::automation::handles(op.name) {
        super::automation::decision(s, op.name, &data, &mut details, &mut summary_labels).await?;
    }
    if op.name == "channel-set"
        && let Some(language) = data["config"].get("language")
    {
        let tag = crate::language::choice(
            field(&data, "channel"),
            language.as_str().unwrap_or_default(),
        )
        .ok_or(Msg("server.receipt.language"))?;
        details["message_language"] = json!(tag);
    }
    if op.name == "channel-set"
        && let Some(value) = data["config"].get("timezone")
    {
        let zone = crate::notify::parse_zone(value)?;
        if zone.is_empty() {
            let default = Msg("server.delivery.default_zone");
            details["message_timezone"] = json!(default.english());
            summary_labels.set("message_timezone", default);
        } else {
            details["message_timezone"] = json!(zone);
        }
    }
    if op.name == "dependency-branch" {
        let query = crate::dependency_edit::review_query(&data)?;
        let review = node_call(s, node, "dependency-branch-plan", query).await?;
        ensure!(
            mode == Mode::Ask
                && review["approval"] == data["approval"]
                && review["artifact"] == data["artifact"]
                && review["base"] == data["base"]
                && review["id"] == data["id"]
                && review["release"] == data["release"],
            crate::language::Msg("server.automation.write_plan")
        );
        // Persist only the node's redacted diff, never a caller's file body.
        details = json!({"git_change":review});
    }
    if op.name == "deploy" && data["config"]["template"] == "adguard-home" {
        let dns: crate::network_templates::Access =
            serde_json::from_value(data["config"]["dns"].clone())
                .map_err(|e| crate::language::Msg("server.automation.dns").because(e))?;
        dns.check()?;
        details["DNS · TCP и UDP 53"] = json!(format!("{} · {}", dns.interface, dns.address));
        details["Разрешённые клиенты"] = json!(dns.clients.join(", "));
    }
    if op.zone == "clients" && op.right != "read" {
        let asked = now();
        let checked = node_call(s, node, "client-plan", data.clone()).await?;
        crate::client_access::confirm(op.name, &data, &checked)?;
        // The agent owns the clock used to issue this plan. Subtract the
        // round trip rather than extending a nearly expired approval.
        let prepared = checked["prepared"]
            .as_i64()
            .ok_or(crate::language::Msg("server.automation.time"))?;
        let ttl = checked["valid_for"]
            .as_i64()
            .unwrap_or_else(|| prepared.saturating_add(900).saturating_sub(asked));
        ensure!(
            (1..=900).contains(&ttl) && asked + ttl > now(),
            crate::language::Msg("server.automation.expired")
        );
        deadline = Some(asked + ttl);
        summary_labels.set(
            "Подключение",
            Msg(if checked["local"] == true {
                "server.review_value.local"
            } else {
                "server.review_value.external"
            }),
        );
        crate::client_access::review_labels(&checked, &mut summary_labels);
        details = json!({"Сервис":checked["provider"],"Инстанс":text(&checked,"id")?,
            "Адрес":text(&checked,"endpoint")?,
            "Подключение":if checked["local"].as_bool().ok_or(Msg("server.receipt.publish"))?{"Только на сервере"}else{"Внешний адрес"},
            "Действие":checked["title"],
            "Получатель":checked["recipient"],"Последствия":checked["impact"]});
    }
    if op.name == "bind-domains" {
        // A domain-only change may be the entire operation. Present every
        // reviewed name, including aliases beyond the generic summary cap.
        if let Some(names) = data.get("domains") {
            details["domains"] = names.clone();
        }
        if let Some(redirect) = data["redirect_aliases"].as_bool() {
            summary_labels.set(
                "Переход на основной домен",
                Msg(if redirect {
                    "server.review_value.enable"
                } else {
                    "server.review_value.disable"
                }),
            );
            details["Переход на основной домен"] = json!(if redirect {
                "Включить"
            } else {
                "Отключить"
            });
        }
        if let Some(running) = data.get("direct_running") {
            summary_labels.set(
                "Простой",
                Msg(if running == true {
                    "server.review_value.restart"
                } else {
                    "server.review_value.idle"
                }),
            );
            summary_labels.set(
                "Публикация",
                Msg(if data["direct_public"] == true {
                    "server.review_value.direct"
                } else {
                    "server.review_value.local"
                }),
            );
            details["Простой"] = json!(match running.as_bool() {
                Some(true) => "Инстанс может перезапуститься сразу после подтверждения",
                Some(false) => "Только для остановленного инстанса",
                None => bail!(Msg("server.review_value.recheck")),
            });
            details["Публикация"] = json!(if data["direct_public"] == true {
                "Прямой доступ по IP, HTTP без шифрования"
            } else {
                "Только на самом сервере"
            });
        } else {
            summary_labels.set("Публикация", Msg("server.review_value.proxy"));
            details["Публикация"] = json!("Через прокси");
        }
    }
    if matches!(op.name, "package-install" | "package-upgrade") {
        details["Начало окна"] = json!(data["start"].as_i64());
        details["Пакеты"] = json!(
            data["packages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
                .filter(|v| v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-+:~".contains(&b)))
                .take(256)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if op.name.starts_with("probe-") {
        details["Наблюдатель"] = json!(
            field(&data, "observer")
                .chars()
                .take(80)
                .collect::<String>()
        );
        if let Ok(site) = serde_json::from_value::<crate::observation::Site>(data["site"].clone()) {
            site.validate()?;
            details["Адрес"] = json!(format!(
                "{} · {}:{} · {}",
                site.instance, site.host, site.port, site.kind
            ));
        }
    }
    if matches!(op.name, "linux-account-apply" | "linux-account-delete") {
        let checked = node_call(s, node, "linux-account-plan", data.clone()).await?;
        crate::linux_accounts::confirm(op.name, &data, &checked)?;
        details = json!({"Операция Linux":checked["summary"],"Описание":checked["label"],"Последствия":checked["notice"]});
    }
    if op.name == "ssh-apply" {
        let checked = node_call(s, node, "ssh-plan", data.clone()).await?;
        ensure!(
            data["confirm"] == true
                && data["verified_access"] == true
                && data["prepared"] == checked["prepared"]
                && text(&data, "plan")? == text(&checked, "plan")?,
            crate::language::Msg("server.automation.ssh")
        );
        summary_labels.set(
            "Действие",
            Msg(if checked["action"] == "grant" {
                "server.review_value.grant"
            } else {
                "server.review_value.revoke"
            }),
        );
        details = json!({"Пользователь Linux":checked["user"],"Действие":if checked["action"]=="grant"{"Выдать временный доступ"}else{"Отозвать временный доступ"},
            "Отпечаток":checked["fingerprint"],"Срок до (UTC)":time::OffsetDateTime::from_unix_timestamp(checked["expires"].as_i64().ok_or(Msg("server.receipt.expiry"))?)?.to_string(),
            "Резервная учётная запись":checked["recovery"]});
    }
    if op.name == "infrastructure-link" {
        let plan = crate::topology::call(
            &s.node,
            &s.fleet,
            "link-preview",
            &data,
            Some(&fresh.policy),
        )
        .await?;
        // The local preview checks both endpoints and binds each caption
        // to its complete source. Keep that source in the approval itself.
        for (name, key) in [("Потребитель", "from"), ("Зависимость", "to")] {
            details[name] = plan[key].clone();
            if let Some(text) = Text::from_server(&plan["labels"][key]) {
                summary_labels.set(name, text);
            }
        }
    }
    if matches!(
        op.name,
        "release-track" | "start-release" | "retry-release" | "system-update"
    ) {
        if let Some(track) = data.get("track") {
            let name: crate::update::Track =
                serde_json::from_value(track.clone()).map_err(|e| {
                    crate::language::Msg("server.automation.destination_channel").because(e)
                })?;
            summary_labels.set(
                "Канал",
                Msg(match name {
                    crate::update::Track::Installed => "server.review_value.installed",
                    crate::update::Track::Stable => "server.review_value.stable",
                    crate::update::Track::Prerelease => "server.review_value.prerelease",
                }),
            );
            details["Канал"] = json!(match name {
                crate::update::Track::Installed => "Канал установщика",
                crate::update::Track::Stable => "Стабильные выпуски",
                crate::update::Track::Prerelease => "Предрелизы",
            });
        }
        if crate::update::preview(field(&data, "version")) || data["accept_prerelease"] == true {
            summary_labels.set("Тип выпуска", Msg("server.review_value.risk"));
            details["Тип выпуска"] = json!("Предрелиз. Возможны ошибки");
        }
    }
    if op.name == "disk-mount" {
        let target = text(&data, "target")?;
        crate::disks::mount_unit(target)?;
        let checked = node_call(s, node, "disk-mount-plan", json!({"target":target})).await?;
        ensure!(
            data["confirm"] == true && text(&data, "plan")? == text(&checked, "plan")?,
            crate::language::Msg("server.automation.connection_plan")
        );
        details["Каталог только для чтения"] = json!(target);
        details["UUID раздела"] = checked["uuid"].clone();
    }
    if op.name == "cleanup-run" {
        let mut query = json!({});
        if let Some(cursor) = data.get("cursor") {
            query["cursor"] = cursor.clone();
        }
        if let Some(only) = data.get("only") {
            query["only"] = only.clone();
        }
        let preview = node_call(s, node, "cleanup-preview", query).await?;
        ensure!(
            data.get("only").is_none() || preview["selectable"] == true,
            crate::language::Msg("server.automation.selective")
        );
        ensure!(
            text(&data, "confirmed")? == text(&preview, "confirmed")?,
            crate::language::Msg("server.automation.list_changed")
        );
        let files = preview["items"]
            .as_array()
            .ok_or(crate::language::Msg("server.automation.cleanup"))?;
        details["Будет удалено объектов"] = json!(files.len());
        if preview["incomplete"] == true || data.get("cursor").is_some() {
            summary_labels.set("Область очистки", Msg("server.review_value.partial"));
            details["Область очистки"] = json!(
                "Только выбранные объекты этой части списка. Остальные файлы требуют отдельной проверки."
            );
        }
        details["Оценка в байтах"] = preview["bytes"].clone();
        let names = files
            .iter()
            .take(20)
            .map(|item| field(item, "name"))
            .collect::<Vec<_>>()
            .join(", ");
        details[if files.len() > 20 {
            "Первые 20 объектов"
        } else {
            "Объекты"
        }] = json!(names);
    }
    if op.name == "personal-save" || op.name == "personal-delete" {
        let saving = op.name == "personal-save";
        let checked = if saving {
            node_call(
                s,
                node,
                "personal-preview",
                json!({"id":text(&data,"id")?,"release":data["release"]}),
            )
            .await?
        } else {
            crate::personal::panel(&s.node, &s.fleet, "personal-template", &data).await?
        };
        ensure!(
            data["confirm"] == true && text(&data, "plan")? == text(&checked, "plan")?,
            crate::language::Msg("server.automation.personal")
        );
        details["Личный шаблон"] = json!(
            text(if saving { &data } else { &checked }, "name")?
                .chars()
                .take(64)
                .collect::<String>()
        );
        let method = checked["recipe"]["config"]["method"].clone();
        match method.as_str() {
            Some("systemd") => summary_labels.set("Способ запуска", Msg("server.personal.program")),
            Some("compose") => {
                summary_labels.set("Способ запуска", Text::literal("Docker Compose"))
            }
            Some("docker") => summary_labels.set("Способ запуска", Text::literal("Docker")),
            _ => {}
        }
        details["Способ запуска"] = method;
        details["Переменных без значений"] = json!(
            checked["recipe"]["fields"]
                .as_object()
                .map_or(0, |x| x.len())
        );
    }
    if op.name == "unit-apply" {
        let id = text(&data, "id")?;
        let action = text(&data, "action")?;
        let checked = node_call(
            s,
            node,
            "unit-plan",
            json!({"id":id,"action":action,"limits":data["limits"]}),
        )
        .await?;
        ensure!(
            data["confirm"] == true && text(&data, "plan")? == text(&checked, "plan")?,
            crate::language::Msg("server.automation.service_plan")
        );
        details.as_object_mut().unwrap().remove("id");
        details.as_object_mut().unwrap().remove("action");
        details["Служба"] = json!(text(&checked, "id")?);
        summary_labels.set(
            "Изменение",
            Msg(match action {
                "enable" => "server.review_value.start",
                "disable" => "server.review_value.stop",
                _ => "server.review_value.limits",
            }),
        );
        details["Изменение"] = json!(match action {
            "enable" => "Включить автозапуск",
            "disable" => "Отключить автозапуск",
            _ => "Изменить лимиты",
        });
        if action == "limits" {
            for (field, title) in [
                ("memory_high_mib", "Порог памяти, МиБ"),
                ("cpu_percent", "Процессор, %"),
                ("tasks_max", "Лимит задач"),
            ] {
                if let Some(n) = data["limits"][field].as_u64() {
                    details[title] = if n == 0 {
                        summary_labels.set(title, Msg("server.review_value.remove_limit"));
                        json!("Снять ограничение")
                    } else {
                        json!(n)
                    };
                }
            }
        }
    }
    if op.name == "app-update-start" {
        let plan = super::super::maintenance::call(s, "app-update-plan", data.clone()).await?;
        ensure!(
            text(&plan, "id")? == text(&data, "id")?,
            Msg("server.automation.order_changed")
        );
        for step in plan["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|step| step["template"] == true && step["state"] == "waiting")
        {
            let prefix = format!(
                "{} · {}",
                field(&step["target"], "node"),
                field(&step["target"], "id")
            );
            let images = format!("{} → {}", field(step, "from"), field(step, "to"));
            let name = crate::placement::image_summary(
                &mut summary_labels,
                prefix.as_str().into(),
                &images,
            );
            details[format!("{prefix} · {name}")] = json!(images);
        }
        let targets = data["targets"]
            .as_array()
            .ok_or(crate::language::Msg("server.automation.update_order"))?
            .iter()
            .take(16)
            .map(|p| {
                format!(
                    "{} · {}",
                    field(p, "node").chars().take(64).collect::<String>(),
                    field(p, "id").chars().take(85).collect::<String>()
                )
            })
            .collect::<Vec<_>>();
        details["Порядок обновления"] = json!(targets.join(" → "));
        details["Начало окна"] = json!(data["start"].as_i64());
    }
    if op.name == "dependency-apply" {
        let checked=node_call(s,node,"dependency-plan",json!({
            "id":text(&data,"id")?,"release":text(&data,"release")?,"reference":data["reference"],
            "expires":data["expires"]
        })).await?;
        ensure!(
            data["confirm"] == true
                && checked["changed"] == true
                && data["reference"] == checked["reference"]
                && data["expires"] == checked["expires"]
                && text(&data, "plan")? == text(&checked, "plan")?,
            crate::language::Msg("server.automation.app_plan")
        );
        details["Проверенная версия"] = checked["reference"].clone();
        details["План действует до"] = checked["expires"].clone();
        for row in checked["artifacts"].as_array().into_iter().flatten() {
            details[format!("Сборка · {}", field(row, "label"))] = json!(format!(
                "{} → {}",
                field(row, "current"),
                field(row, "target")
            ));
        }
        details["Изменений в отчётах"] = checked["diff"]["count"].clone();
    }
    if op.name == "template-apply" {
        details["Переход на основную версию"] = json!(data["approval"]["major"] == true);
        details["План действует до"] = data["approval"]["expires"].clone();
        details["Старая установка"] = json!(data["approval"]["reviewed_legacy"] == true);
    }
    if op.name == "catalog-apply" {
        let state = node_call(s, node, "catalog-status", json!({})).await?;
        if state["available"]["hash"] == data["hash"] {
            details["Каталог"] = state["available"]["label"].clone();
        }
    }
    // Legacy callers may omit the revision. Pin the reviewed job all the way
    // through the scheduler lock, even if it changes after the final snapshot.
    if let Some(revision) = job_revision
        && matches!(op.name, "job-pause" | "job-run" | "job-delete")
    {
        ensure!(
            data.get("revision")
                .is_none_or(|v| v.as_u64() == Some(revision)),
            crate::language::Msg("server.automation.job_changed")
        );
        data["revision"] = json!(revision);
    }
    if let Some(revision) = cleanup_revision {
        // Compare again while committing on the executor. Another tab can
        // change the policy after the approval snapshot was read.
        data["expected_revision"] = json!(revision);
        details = review;
    } else if matches!(op.name, "placement-start" | "placement-stop") {
        ensure!(
            review.is_object(),
            crate::language::Msg("server.automation.placement")
        );
        details = review;
    } else if op.name == "access-log-save" {
        // Only the validated, complete policy describes the requested scope.
        // Generic summaries cap arrays at 32 items and call revision a commit.
        ensure!(
            review.is_object(),
            crate::language::Msg("server.automation.journal")
        );
        details = review;
    } else if let Some(fields) = review.as_object() {
        for (name, value) in fields {
            ensure!(
                name.len() <= 256 && value.is_string(),
                crate::language::Msg("server.backup.description")
            );
            details[format!("Настройки · {name}")] = value.clone();
        }
    }
    if let Some(guard) = launch_guard {
        data["launch_guard"] = guard;
    }
    if let Some(builds) = builds {
        data["reviewed_builds"] = json!(builds);
    }
    if !revision.is_empty() {
        details["revision"] = json!(revision);
        if data["config"].is_object() {
            if data["edit"] == true {
                data["reviewed_revision"] = json!(revision);
            } else {
                data["placement_revision"] = json!(revision);
            }
        }
    }
    let receipt = Receipt {
        id,
        actor_id: a.id,
        actor: a.name.clone(),
        rule_name: (a.kind == "trigger").then(|| a.name.clone()),
        result_error_key: None,
        kind: a.kind.into(),
        node: node.into(),
        op: op.id(),
        title: op
            .title
            .presentation()
            .render(crate::language::resolve("panel", "en")),
        resource,
        created: now(),
        expires: deadline.unwrap_or_else(|| now() + 900),
        boot: s.control.boot.0,
        fingerprint: hash.clone(),
        job_grant: job_change(&op.id()).then(|| job_grant(a)).transpose()?,
        summary: details,
        summary_labels,
        review_context,
        resolved_by: None,
        result: None,
        state: if mode == Mode::Ask {
            "pending"
        } else {
            "running"
        }
        .into(),
    };
    let request = Pending {
        actor: fresh,
        operation: op,
        data,
        expires: receipt.expires,
        snapshot: stamp,
    };
    let executing = {
        let mut pending = s.control.gate.lock().await;
        pending.retain(|_, r| r.expires > now());
        if let Some(existing) = load(s, id).await? {
            return repeat(existing);
        }
        // A member's access could change while a remote plan was prepared.
        a.refresh(s).await?;
        if mode == Mode::Ask {
            ensure!(
                receipt.expires > now(),
                crate::language::Msg("server.automation.expired")
            );
            ensure!(
                pending.len() < 64,
                crate::language::Msg("server.automation.full")
            );
            receipt
                .audited(
                    s,
                    None,
                    Text{key:"server.receipt.ask",args:json!({"actor":receipt.actor_text(),"title":receipt.title_text(),"node":node})},
                )
                .await?;
            pending.insert(id, request);
            return Ok(Prepared::Saved(receipt.public(s, false)));
        }
        let executing = s.control.active.claim(id)?;
        receipt.save(s).await?;
        executing
    };
    Ok(Prepared::Run(Box::new((receipt, request, executing))))
}

async fn run(
    s: &Web,
    mut record: Receipt,
    request: Pending,
    human: Option<Grant>,
    executing: Execution,
) -> Result<Value> {
    // Finish and persist even if the caller drops the HTTP connection.
    let web = s.clone();
    let task = Trace::current().scope(async move {
        let issuing = matches!(request.operation.name, "client-issue" | "invite");
        let result = async {
            let actor = request.actor.refresh(&web).await?;
            let current =
                authorize(&web, &actor, request.operation, &record.node, &request.data).await?;
            ensure!(current == Mode::Allow || human.is_some(), Denied);
            if let Some(g) = &human {
                ensure!(
                    !*g.revoked.borrow() && g.expires > now() && request.expires > now(),
                    crate::language::Msg("server.automation.approval")
                );
                ensure!(
                    snapshot(
                        &web,
                        &record.node,
                        request.operation,
                        &request.data,
                        &record.resource
                    )
                    .await?
                    .stamp
                        == request.snapshot,
                    crate::language::Msg("server.automation.parameters")
                );
            }
            if actor.kind == "trigger" {
                Trace::user(&record.actor_text().english());
            } else {
                Trace::user(&actor.name);
            }
            if actor.kind == "key" {
                Trace::method("API");
            } else {
                Trace::known_method(crate::language::Msg("server.trace.panel"));
            }
            let reboot = (request.operation.name == "server-reboot")
                .then(|| field(&request.data, "boot").to_owned());
            let value = execute(
                &web,
                &actor,
                request.operation,
                &record.node,
                request.data,
                human.as_ref(),
                &[],
            )
            .await?;
            if request.operation.scope == "node" {
                ensure!(
                    crate::packages::confirmation(request.operation.name, &value) != Some(false)
                        && reboot
                            .as_ref()
                            .is_none_or(|boot| crate::packages::confirms_boot(&value, boot)),
                    crate::broker::MissingMutationReply
                );
            }
            if actor.kind == "trigger" && request.operation.name == "service-restart" {
                super::automation::verify_restart(&web, actor.id).await?;
            }
            Ok::<_, anyhow::Error>(value)
        }
        .await;
        record.state = match &result {
            Ok(_) => "done",
            Err(e) if e.is::<crate::broker::MissingMutationReply>() => "unknown",
            Err(_) => "failed",
        }
        .into();
        if let Ok(value) = &result {
            // The one-time response may include private parameters. Keep only
            // status fields and a reference to the resulting object for retries.
            let mut out = json!({});
            let flags: &[&str] = match request.operation.name {
                "server-reboot" => {
                    if value["state"] == "pending" {
                        out["state"] = json!("pending");
                    }
                    &["audit_failed", "status_failed"]
                }
                "package-refresh" => {
                    if value["refreshed"].is_i64() {
                        out["refreshed"] = value["refreshed"].clone();
                    }
                    &["audit_failed", "status_failed"]
                }
                "package-install" | "package-upgrade" => &[
                    "applied",
                    "scheduled",
                    "unchanged",
                    "audit_failed",
                    "status_failed",
                ],
                "package-cancel" => &["cancelled", "audit_failed"],
                _ => {
                    for key in [
                        "ok",
                        "applied",
                        "updated",
                        "available",
                        "running",
                        "removed",
                        "cleanup_pending",
                    ] {
                        if value[key].is_boolean() || value[key].is_number() {
                            out[key] = value[key].clone()
                        }
                    }
                    if value["runtime"]["release"].is_string() {
                        out["release"] = value["runtime"]["release"].clone()
                    }
                    &[]
                }
            };
            for &key in flags {
                if value[key] == true {
                    out[key] = json!(true);
                }
            }
            // Keep the cleanup outcome for a lost reply, never the container
            // names or review token. Older executors may omit this evidence.
            if request.operation.name == "service-control"
                && record.summary["action"] == "update"
                && let Some(retained) = value["retained"].as_array()
            {
                out["backup_retained"] = json!(!retained.is_empty());
            }
            if request.operation.name == "backup-create"
                && value["index_pending"] == true
                && crate::backups::confirms_archive(value, &record.resource)
            {
                out["snapshot"] = value["snapshot"].clone();
                out["index_pending"] = json!(true);
            }
            if record.op == "node.dependency-branch" {
                out = json!({"branch":value["branch"],"commit":value["commit"],
                    "verified":value["verified"],"base_current":value["base_current"]});
            }
            if request.operation.name == "dependency-apply" {
                out["release"] = value["release"].clone();
                out["revision"] = value["revision"].clone();
                out["healthy"] = value["healthy"].clone();
            }
            if request.operation.name == "template-apply" {
                if let Some(release) = value["release"]
                    .as_str()
                    .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    out["release"] = json!(release);
                }
                for key in ["healthy", "http", "selection_only"] {
                    if value[key].is_boolean() {
                        out[key] = value[key].clone();
                    }
                }
                if let Some(tag) = value["image_tag"].as_str()
                    && crate::template_tags::validate_tag(tag).is_ok()
                {
                    out["image_tag"] = json!(tag);
                }
            }
            record.result = Some(out)
        } else if record.state == "unknown" {
            record.result = Some(json!({"error":VERIFY_RESULT.english()}));
        } else {
            record.result_error_key = Some(REFUSED.0.into());
            record.result = Some(json!({"error":REFUSED.english()}))
        }
        record.finish(&web).await;
        drop(executing);
        if record.kind == "trigger" {
            super::automation::decision_result(&web, record.actor_id, record.id, &record.state)
                .await?;
        }
        let mut view = record.public(&web, human.is_some());
        // Use the committed OS receipt for both approval and immediate
        // replies. finish() may add an audit warning missing from the node.
        if record.confirmed_os_action() {
            return Ok(view);
        }
        if record.state == "unknown" && (!issuing || result.is_err()) {
            return Ok(view);
        }
        if issuing {
            // Only the approving human's live session receives the one-time
            // credential. It is not part of the persisted result or status.
            let g = human
                .as_ref()
                .ok_or(crate::language::Msg("server.automation.owner_confirm"))?;
            ensure!(
                !*g.revoked.borrow() && g.expires > now(),
                crate::language::Msg("server.automation.session")
            );
            let mut value = result?;
            view["one_time"] = value["one_time"].take();
        } else if human.is_none() {
            view["result"] = result?;
        } else {
            result?;
        }
        Ok(view)
    });
    tokio::spawn(crate::language::current().scope(task)).await?
}

pub(super) async fn decide(s: &Web, g: &Grant, data: &Value) -> Result<Value> {
    // Once a decision is committed, closing the tab must not strand it
    // between removing the pending body and handing it off to the executor.
    let (web, grant, data) = (s.clone(), g.clone(), data.clone());
    let task = Trace::current().scope(async move { decide_once(&web, &grant, &data).await });
    tokio::spawn(crate::language::current().scope(task)).await?
}

async fn decide_once(s: &Web, g: &Grant, data: &Value) -> Result<Value> {
    let id = Uuid::parse_str(text(data, "id")?)?;
    let approve = data["approve"]
        .as_bool()
        .ok_or(crate::language::Msg("server.automation.approve"))?;
    let mut pending = s.control.gate.lock().await;
    ensure!(!*g.revoked.borrow() && g.expires > now(), Denied);
    let mut record = load(s, id)
        .await?
        .ok_or(crate::language::Msg("server.automation.request"))?;
    ensure!(
        Some(record.actor_id) != g.member,
        crate::language::Msg("server.automation.self_approval")
    );
    ensure!(
        record.effective(s) == "pending",
        crate::language::Msg("server.automation.stale_request")
    );
    let pending_request = pending
        .get(&id)
        .ok_or(crate::language::Msg("server.automation.request_plan"))?;
    ensure!(
        pending_request.expires > now(),
        crate::language::Msg("server.automation.request_expired")
    );
    let write = if approve && record.op == "node.dependency-branch" {
        Some(crate::dependency_edit::owner_grant(data)?)
    } else {
        None
    };
    record.resolved_by = Some(g.owner.clone());
    record.state = if approve { "running" } else { "rejected" }.into();
    let executing = approve.then(|| s.control.active.claim(id)).transpose()?;
    record
        .audited(
            s,
            Some("pending"),
            Text {
                key: if approve {
                    "server.receipt.approve"
                } else {
                    "server.receipt.reject"
                },
                args: json!({"owner":g.owner,"title":record.title_text()}),
            },
        )
        .await
        .map_err(|e| crate::language::Msg("server.automation.decision_save").because(e))?;
    let mut request = pending
        .remove(&id)
        .ok_or(crate::language::Msg("server.automation.outdated"))?;
    if let Some(access) = write {
        request.data["write"] = access;
    }
    drop(pending);
    if let Some(executing) = executing {
        return run(s, record, request, Some(g.clone()), executing).await;
    }
    if record.kind == "trigger" {
        super::automation::decision_result(s, record.actor_id, record.id, &record.state).await?;
    }
    Ok(record.public(s, true))
}

/// Keep session, durable receipt and in-memory revocation together even
/// when the browser drops the connection during a directory change.
pub(super) async fn team(s: &Web, g: &Grant, data: Value, nodes: Value) -> Result<Value> {
    let s = s.clone();
    let g = g.clone();
    tokio::spawn(Trace::current().scope(async move {
        let mut pending = s.control.gate.lock().await;
        let requests = pending
            .iter()
            .filter(|(_, r)| r.actor.kind == "user" && r.expires > now())
            .map(|(id, r)| (*id, r.actor.id))
            .collect::<Vec<_>>();
        let (reply, cancelled) = s.auth.team(&g, &data, &nodes, &requests).await?;
        pending.retain(|id, r| r.expires > now() && !cancelled.contains(id));
        Ok(reply)
    }))
    .await?
}

// Keep the durable operation history for idempotent retries. A notification
// page needs only the most recent 120 receipts and *every* actionable approval.
struct Notice {
    id: String,
    can_decide: bool,
    record: Option<Receipt>,
}
fn inbox_receipts(
    db: &rusqlite::Connection,
    control: &super::Control,
    member: Option<&super::Member>,
    owner: bool,
    summary: bool,
) -> Result<Vec<Notice>> {
    let viewer = member.map(|m| m.id.to_string());
    if let Some(member) = member {
        // A directory change can commit after the session check but before
        // this transaction. Never mark or reveal rows using the old grant.
        let current: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv WHERE k=?1 AND COALESCE(json_extract(v,'$.version'),0)=?2)",
            rusqlite::params![format!("member:{}", member.id), i64::try_from(member.version)?],
            |r| r.get(0),
        )?;
        ensure!(current && owner == (member.role == "owner"), Denied);
    }
    let boot = control.boot.0.to_string();
    let active = &control.active;
    let at = now();
    let mut grants = Vec::new();
    let (index, filter) = if owner {
        ("receipt_recent", "")
    } else {
        let member = member.context(Denied)?;
        let nodes = job_nodes(db)?;
        for (source, policy) in member.assignments() {
            if !policy.operations.iter().any(|op| job_change(op)) {
                continue;
            }
            let grant = job_grant(&Actor::for_member(member, source, policy))?;
            for op in JOB_CHANGES {
                if job_allowed(policy, op, &nodes) {
                    grants.push(json!([op, grant]));
                }
            }
        }
        // Apply the same predicate before LIMIT in both branches. A hidden
        // receipt must not displace a visible one or become a markable ID.
        ("receipt_by_actor", "AND json_extract(v,'$.actor_id')=?1 AND json_extract(v,'$.kind')='user'
          AND (json_extract(v,'$.op') NOT IN (SELECT value FROM job_ops)
            OR (json_extract(v,'$.node')='local' AND json_extract(v,'$.resource')=''
              AND (json_extract(v,'$.op'),json_extract(v,'$.job_grant')) IN (SELECT op,grant_id FROM allowed_jobs)))")
    };
    // Both components are fixed constants, never supplied by a caller.
    let mut query=db.prepare_cached(&format!("
            WITH job_ops AS (SELECT value FROM json_each(?5)),
            allowed_jobs AS (SELECT value->>0 AS op,value->>1 AS grant_id FROM json_each(?6)),
            recent AS MATERIALIZED (
              SELECT k FROM kv INDEXED BY {index}
              WHERE k GLOB 'receipt:*' {filter}
              ORDER BY json_extract(v,'$.created') DESC,k LIMIT 120
            ), wanted AS MATERIALIZED (
              SELECT k FROM recent UNION
              SELECT k FROM kv INDEXED BY receipt_pending
              WHERE k GLOB 'receipt:*' AND json_extract(v,'$.state')='pending'
                AND json_extract(v,'$.boot')=?2 AND json_extract(v,'$.expires')>?3 {filter}
            )
            SELECT wanted.k,json_extract(v,'$.actor_id'),json_extract(v,'$.state'),
                   json_extract(v,'$.boot'),json_extract(v,'$.expires'),CASE WHEN ?4 THEN NULL ELSE v END,
                   json_extract(v,'$.op'),json_extract(v,'$.node'),json_extract(v,'$.resource')
              FROM wanted CROSS JOIN kv ON kv.k=wanted.k ORDER BY wanted.k"))?;
    let rows = query.query_map(
        rusqlite::params![
            viewer,
            boot,
            at,
            summary,
            serde_json::to_string(&JOB_CHANGES)?,
            serde_json::to_string(&grants)?
        ],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
            ))
        },
    )?;
    let mut visible = Vec::new();
    for row in rows {
        let (key, actor, status, process, expires, body, op, node, resource) = row?;
        if !owner
            && !member.is_some_and(|m| {
                m.assignments()
                    .any(|(_, p)| operation_visible(p, &op, &node, &resource))
            })
        {
            continue;
        }
        let state = active.state(
            key.trim_start_matches("receipt:"),
            &status,
            process == boot,
            expires,
            at,
        );
        visible.push(Notice {
            id: format!("{}-{state}", key.trim_start_matches("receipt:")),
            can_decide: owner && viewer.as_ref() != Some(&actor) && state == "pending",
            record: body.as_deref().map(serde_json::from_str).transpose()?,
        });
    }
    Ok(visible)
}

fn inbox_events(
    db: &rusqlite::Connection,
    summary: bool,
    owner: bool,
    viewer: Option<&super::Member>,
) -> Result<Vec<Value>> {
    let mut allowed = BTreeSet::new();
    if !owner {
        let viewer = viewer.context(Denied)?;
        let op = crate::permission::lookup("panel", "update-center").context(Denied)?;
        for (_, policy) in viewer.assignments() {
            for target in &policy.targets {
                if target.project.is_empty() && policy.mode_for(op, &target.node, "") == Mode::Allow
                {
                    allowed.insert(target.node.clone());
                }
            }
        }
        if allowed.is_empty() {
            return Ok(Vec::new());
        }
    }
    // The journal itself is bounded. Stop the cursor after 60 visible
    // events, never after 60 unrelated entries or hidden servers.
    let mut q = db.prepare_cached(
        "SELECT id,kind,target,ts,actor,CASE WHEN ?1 THEN NULL ELSE message END,
             CASE WHEN ?1 OR meta IS NULL THEN NULL WHEN json_valid(meta)
                  THEN COALESCE(CAST(json_extract(meta,'$.destination') AS TEXT),'updates')
                  ELSE 'updates' END,
             CASE WHEN ?1 THEN NULL ELSE meta END
             FROM events LEFT JOIN event_text ON event_id=events.id WHERE kind='update'
             OR (?2 AND kind IN ('error','deploy','security','alert','backup','schedule'))
             ORDER BY id DESC",
    )?;
    let mut cursor = q.query(rusqlite::params![summary, owner])?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next()? {
        let target = row.get::<_, Option<String>>(2)?;
        if !owner && !target.as_ref().is_some_and(|id| allowed.contains(id)) {
            continue;
        }
        let id = row.get::<_, i64>(0)?;
        rows.push(if summary {json!({"id":id})} else {
                let meta = crate::store::event_metadata(row, 7)?;
                // Discard the destination hint as well if the optional
                // metadata cannot be decoded, just as for malformed JSON.
                let destination = match row.get_ref(7)? {
                    rusqlite::types::ValueRef::Null => None,
                    _ if meta.is_some() => Some(crate::store::event_metadata(row, 6)?
                        .unwrap_or_else(|| "updates".to_owned())),
                    _ => Some("updates".to_owned()),
                };
                json!({"id":id, "kind":row.get::<_,String>(1)?, "target":target,
                    "ts":row.get::<_,i64>(3)?, "actor":row.get::<_,Option<String>>(4)?, "message":row.get::<_,String>(5)?,
                    "destination":destination,
                    "presentation":crate::store::presentation(meta)})
            });
        if rows.len() == 60 {
            break;
        }
    }
    Ok(rows)
}

pub(super) async fn inbox(s: &Web, g: &Grant, owner: bool, data: &Value) -> Result<Value> {
    let key = format!(
        "inbox-seen:{}",
        g.member
            .map(|id| id.to_string())
            .unwrap_or_else(|| "owner".into())
    );
    let summary = data["summary"] == true;
    let viewer = if g.member.is_some() {
        Some(s.auth.current_member(g).await?)
    } else {
        None
    };
    let control = s.control.clone();
    let action = field(data, "action").to_owned();
    let selected = field(data, "id").to_owned();
    // Keep visibility, per-state receipt IDs and read markers in the same
    // snapshot. An older view cannot prune a newer tab's acknowledgement.
    let (records, events, episodes, ids, seen, viewer, watches) = s
        .node
        .db
        .run(move |db| {
            let tx = db.transaction()?;
            let records = inbox_receipts(&tx, &control, viewer.as_ref(), owner, summary)?;
            let events = inbox_events(&tx, summary, owner, viewer.as_ref())?;
            let episodes = crate::docker_events::notices(&tx, owner, viewer.as_ref())?;
            let ids = events
                .iter()
                .map(|event| format!("event-{}", event["id"]))
                .chain(
                    episodes
                        .iter()
                        .map(|episode| field(episode, "id").to_owned()),
                )
                .chain(records.iter().map(|notice| notice.id.clone()))
                .collect::<BTreeSet<_>>();
            let mut seen = crate::store::get::<BTreeSet<String>>(&tx, &key)?.unwrap_or_default();
            match action.as_str() {
                "read-all" => {
                    seen.clone_from(&ids);
                    crate::store::put(&tx, &key, &seen)?;
                }
                "read" => {
                    ensure!(
                        ids.contains(&selected),
                        crate::language::Msg("server.automation.notification")
                    );
                    seen.retain(|id| ids.contains(id));
                    seen.insert(selected);
                    crate::store::put(&tx, &key, &seen)?;
                }
                "" | "list" => {}
                _ => bail!(crate::language::Msg(
                    "server.automation.notification_action"
                )),
            }
            let watches = (owner && !summary)
                .then(|| crate::ssh_protection::inbox_watches(&tx))
                .transpose()?;
            tx.commit()?;
            Ok((records, events, episodes, ids, seen, viewer, watches))
        })
        .await?;
    let mut messages = episodes;
    for event in events {
        let id = format!("event-{}", event["id"]);
        if summary {
            continue;
        }
        let target = field(&event, "target");
        let ssh = (event["kind"] == "security" && event["actor"] == "ssh")
            || (event["kind"] == "alert" && event["actor"] == "ssh-identity");
        let node = if (event["kind"] == "update" || ssh)
            && (target == "local" || Uuid::parse_str(target).is_ok())
        {
            target
        } else {
            ""
        };
        let destination = if ssh {
            "ssh-users"
        } else if event["actor"] == "advisory" {
            "security"
        } else if event["kind"] == "update" {
            match field(&event, "destination") {
                page @ ("panel" | "system" | "templates" | "security" | "updates") => page,
                "" => "",
                _ => "updates",
            }
        } else {
            ""
        };
        messages.push(json!({"id":id,"created":event["ts"],"title":event["message"],"kind":event["kind"],"state":"info","node":node,"destination":destination,"presentation":event["presentation"]}));
    }
    let mut decisions = 0;
    for notice in records {
        if notice.can_decide {
            decisions += 1;
        }
        if let Some(record) = notice.record {
            let reads_backup = owner
                || viewer.as_ref().is_some_and(|member| {
                    member
                        .assignments()
                        .any(|(_, grant)| record.reads_backup(grant))
                });
            let mut row = record.public(s, reads_backup);
            row["id"] = json!(notice.id);
            row["can_decide"] = json!(notice.can_decide);
            messages.push(row);
        }
    }
    let unread = ids.difference(&seen).count();
    let mut reply = json!({"unread":unread,"decisions":decisions});
    // Shorten the visible owner's bell interval only for active SSH events.
    // No broker or agent calls are made from this path.
    if owner && s.node.db.run(|db|{
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM kv w
            WHERE k GLOB 'ssh-watch:*' AND json_extract(v,'$.settings.enabled')=1
            AND (json_extract(v,'$.settings.root')=1 OR json_extract(v,'$.settings.new_ip')=1
              OR json_extract(v,'$.settings.failures')=1 OR json_extract(v,'$.settings.all_logins')=1)
            AND (k='ssh-watch:local' OR EXISTS(SELECT 1 FROM kv d WHERE d.k='device:'||substr(w.k,11))))",[],|row|row.get::<_,bool>(0))?)
    }).await? {
        reply["poll_after_seconds"]=json!(5);
        reply["latest_event"]=json!(ids.iter().filter_map(|s|s.strip_prefix("event-")?.parse::<i64>().ok()).max());
    }
    if summary {
        return Ok(reply);
    }
    messages.sort_by_key(|v| std::cmp::Reverse(v["created"].as_i64().unwrap_or_default()));
    for row in &mut messages {
        row["read"] = json!(seen.contains(field(row, "id")));
    }
    if let Some(watches) = watches {
        reply["ssh_watches"] = watches;
    }
    reply["items"] = Value::Array(messages);
    Ok(reply)
}
