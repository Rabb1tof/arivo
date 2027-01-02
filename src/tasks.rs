//! Browser-independent deployment status. Only non-secret display fields are
//! retained. The permanent history remains in the instance event journal.
use crate::{
    deploy::{Config, Method},
    now,
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Clone, Serialize)]
pub struct Progress {
    id: String,
    target: String,
    method: Method,
    actor: &'static str,
    operation: &'static str,
    started: i64,
    finished: Option<i64>,
    state: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    presentation: Option<crate::language::Text>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    cleanup_pending: bool,
}

#[derive(Clone, Default)]
pub struct Tasks(Arc<Mutex<VecDeque<Progress>>>);

impl Tasks {
    pub fn begin(&self, cfg: &Config, actor: &'static str, request: Option<&str>) -> Running {
        self.start(&cfg.id(), cfg.method, actor, "deploy", request)
    }
    pub(crate) fn active_write(&self) -> Option<(String, &'static str)> {
        // A read-only check has its own slot. It can run during a deploy, but
        // is not the reason another write was blocked.
        self.list()
            .into_iter()
            .find(|t| t.finished.is_none() && !matches!(t.operation, "preview" | "project-version"))
            .map(|task| (task.target, task.operation))
    }

    pub fn busy(&self) -> anyhow::Error {
        if let Some((target, operation)) = self.active_write() {
            let key = match operation {
                "bind-domains" => "server.task.bind",
                "lifecycle" => "server.task.state",
                "remove-instance" => "server.task.remove",
                "service-control" => "server.task.service",
                _ => "server.task.deploy",
            };
            anyhow::anyhow!(crate::language::Text {
                key,
                args: serde_json::json!({"target":target})
            })
        } else {
            anyhow::anyhow!(crate::language::Msg("server.ops.finishing"))
        }
    }
    pub fn start(
        &self,
        target: &str,
        method: Method,
        actor: &'static str,
        operation: &'static str,
        request: Option<&str>,
    ) -> Running {
        let id = request
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut tasks = self.0.lock().unwrap();
        tasks.push_front(Progress {
            id: id.clone(),
            target: target.to_string(),
            method,
            operation,
            actor,
            started: now(),
            finished: None,
            state: "running",
            message: String::new(),
            presentation: None,
            cleanup_pending: false,
        });
        // Reads have their own slot and can finish while a deployment is running.
        if tasks.len() > 8
            && let Some(i) = tasks.iter().rposition(|t| t.finished.is_some())
        {
            tasks.remove(i);
        }
        Running {
            tasks: self.clone(),
            id,
        }
    }

    pub fn list(&self) -> Vec<Progress> {
        let mut list = self.0.lock().unwrap();
        list.retain(|t| t.finished.is_none_or(|ts| now() - ts < 120));
        list.iter().cloned().collect()
    }
}

pub struct Running {
    tasks: Tasks,
    id: String,
}
impl Running {
    #[cfg(test)]
    pub fn finish(&self, ok: bool, message: &str) {
        self.complete(if ok { "done" } else { "failed" }, message, false, None);
    }
    pub fn completed(&self, text: impl Into<crate::language::Text>) {
        self.completed_with_cleanup(text, false);
    }
    pub fn completed_with_cleanup(&self, text: impl Into<crate::language::Text>, cleanup: bool) {
        let text = text.into();
        self.complete("done", &text.english(), cleanup, Some(text));
    }
    pub fn failed(&self, error: &anyhow::Error) {
        self.complete(
            if error.is::<crate::broker::MissingMutationReply>() {
                "unknown"
            } else {
                "failed"
            },
            &error.to_string(),
            false,
            crate::problem::presentation(error),
        );
    }
    fn complete(
        &self,
        state: &'static str,
        message: &str,
        cleanup_pending: bool,
        presentation: Option<crate::language::Text>,
    ) {
        let mut tasks = self.tasks.0.lock().unwrap();
        if let Some(t) = tasks
            .iter_mut()
            .find(|t| t.id == self.id && t.finished.is_none())
        {
            t.finished = Some(now());
            t.cleanup_pending = cleanup_pending;
            t.state = state;
            t.message = message.chars().take(360).collect();
            // The public projection must never bypass the message limit.
            t.presentation = presentation.filter(|_| t.message == message);
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        let notice = crate::language::Msg("server.deployment.abandoned");
        self.complete(
            "failed",
            &notice.english(),
            false,
            Some(notice.presentation()),
        );
    }
}

// The journal retains a small index of display-only subjects. Outcomes stay
// in the existing operation ledger and are never copied to the browser.
const RECENT: &str = "operation-subjects";
pub(crate) fn subject(action: &str, data: &serde_json::Value) -> Option<String> {
    use crate::util::field;
    let id = match action {
        "service-control" | "service-restart" => {
            let target = field(data, "id");
            crate::broker::unit(target).ok()?;
            return Some(target.to_owned());
        }
        "deploy" if data["config"].is_object() => format!(
            "{}:{}",
            field(&data["config"], "project"),
            field(&data["config"], "instance")
        ),
        "deploy" => field(data, "update_id").to_owned(),
        "lifecycle" | "dependency-apply" | "bind-domains" | "remove-instance" | "backup-create"
        | "backup-verify" | "template-apply" => field(data, "id").to_owned(),
        "update" | "cleanup-run" | "package-upgrade" | "package-install" | "server-reboot" => {
            return Some("server".into());
        }
        _ => return None,
    };
    let (project, instance) = id.split_once(':')?;
    (crate::deploy::slug(project) && crate::deploy::slug(instance)).then_some(id)
}
// Only the action and update scope belong in the short index. Never copy
// the request, review token or old container names into the display record.
pub(crate) fn service_summary(action: &str, data: &serde_json::Value) -> Option<serde_json::Value> {
    use serde_json::json;
    if action != "service-control" {
        return None;
    }
    let kind = crate::util::field(data, "action");
    match kind {
        "update" if data["project"] == true => Some(json!({"action":kind,"project":true})),
        "check" | "update" | "start" | "stop" | "restart" => Some(json!({"action":kind})),
        _ => None,
    }
}

pub(crate) fn reserve(
    tx: &rusqlite::Connection,
    id: &str,
    action: &str,
    target: String,
    container: Option<String>,
    summary: Option<serde_json::Value>,
) -> anyhow::Result<()> {
    let mut list =
        crate::store::get::<VecDeque<serde_json::Value>>(tx, RECENT)?.unwrap_or_default();
    let mut entry = serde_json::json!({"id":id,"operation":action,"target":target,"started":now(),"container":container});
    if let Some(summary) = summary {
        entry["summary"] = summary;
    }
    list.push_front(entry);
    list.truncate(80);
    crate::store::put(tx, RECENT, &list)
}

pub(crate) async fn recent(
    db: &crate::store::Store,
    running: std::collections::BTreeSet<String>,
    progress: Vec<Progress>,
) -> anyhow::Result<serde_json::Value> {
    use rusqlite::OptionalExtension;
    use serde_json::{Value, json};
    db.run(move|c|{
        let mut list=crate::store::get::<VecDeque<Value>>(c,RECENT)?.unwrap_or_default();
        let mut query=c.prepare_cached("SELECT CASE WHEN result IS NULL THEN 'open'
            WHEN json_extract(result,'$.unknown')=1 OR json_extract(result,'$.ok.unknown')=1 THEN 'unknown'
            WHEN json_type(result,'$.error')='text' THEN 'failed'
            WHEN json_extract(result,'$.ok.cleanup_pending')=1 THEN 'partial'
            WHEN json_type(result,'$.ok') IS NOT NULL THEN 'done' ELSE 'unknown' END,
            json_extract(result,'$.finished'),
            CASE WHEN json_type(result,'$.ok.updated')='integer'
                AND json_extract(result,'$.ok.updated') BETWEEN 1 AND 9007199254740991
                AND json_extract(result,'$.ok.error') IS NULL
                AND coalesce(json_extract(result,'$.ok.state'),'done')='done'
                THEN json_extract(result,'$.ok.updated') END,
            CASE WHEN json_type(result,'$.ok.retained')='array'
                THEN json_array_length(result,'$.ok.retained')>0 END
            FROM operations WHERE id=?1")?;
        for entry in &mut list{
            let id=crate::util::field(entry,"id");
            let (mut state, finished, updated, retained) = query.query_row([id], |row| {
                Ok((row.get::<_,String>(0)?, row.get::<_,Option<i64>>(1)?,
                    row.get::<_,Option<i64>>(2)?, row.get::<_,Option<bool>>(3)?))
            }).optional()?.unwrap_or(("unknown".into(), None, None, None));
            if state=="open"{
                state=if !running.contains(id){"unknown"}else if let Some(task)=progress.iter().find(|t|t.id==id){
                    if task.finished.is_some(){"checking"}else{"running"}
                }else{"accepted"}.into();
            }
            if entry["operation"] == "service-control" && state == "done" {
                let action = &entry["summary"]["action"];
                if let Some(count) = updated && (action.is_null() || action == "update") {
                    // Older entries have no action. Only a confirmed update count
                    // can identify one. Missing cleanup evidence stays unknown.
                    entry["summary"]["action"] = json!("update");
                    entry["summary"]["updated"] = json!(count);
                    if let Some(kept) = retained {
                        entry["summary"]["backup_retained"] = json!(kept);
                    }
                } else if action == "update" {
                    state = "unknown".into();
                }
            }
            entry["state"]=json!(state);
            entry["finished"]=json!(finished);
        }
        Ok(json!(list))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn busy_reports_the_blocking_write_and_never_a_concurrent_preview() {
        let tasks = Tasks::default();
        let change = tasks.start("shop:prod", Method::Compose, "owner", "bind-domains", None);
        let _read = tasks.start("docs:dev", Method::Compose, "owner", "preview", None);
        let reason = crate::problem::presentation(&tasks.busy()).unwrap();
        assert_eq!(reason.key, "server.task.bind");
        let message = reason.render(crate::language::resolve("panel", "ru"));
        assert!(message.contains("настройка доступа") && message.contains("shop:prod"));
        assert!(
            reason
                .render(crate::language::resolve("panel", "de"))
                .contains("Zugriffsrechte")
        );
        assert!(!message.contains("docs:dev"));
        change.finish(true, "saved");
        assert_eq!(
            crate::problem::presentation(&tasks.busy()).unwrap().key,
            "server.ops.finishing"
        );
    }

    #[test]
    fn tasks_are_bounded_redacted_and_disappear_after_completion() {
        let cfg: Config = serde_json::from_value(json!({
            "project":"site","instance":"prod","method":"systemd","source":"app",
            "start":"secret-command", "env":{"TOKEN":"private-fixture"}
        }))
        .unwrap();
        let log = Tasks::default();
        for _ in 0..10 {
            drop(log.begin(&cfg, "git", None))
        }
        let active = log.begin(&cfg, "owner", Some("job"));
        let snapshot = serde_json::to_value(log.list()).unwrap();
        assert_eq!(snapshot[0]["id"], "job");
        assert_eq!(snapshot[0]["state"], "running");
        assert_eq!(snapshot[1]["state"], "failed");
        assert_eq!(snapshot.as_array().unwrap().len(), 8);
        assert!(!snapshot.to_string().contains("private-fixture"));
        assert!(!snapshot.to_string().contains("secret-command"));
        active.finish(true, "published");
        drop(active);
        assert_eq!(log.list()[0].state, "done");
        for t in log.0.lock().unwrap().iter_mut() {
            t.finished = Some(now() - 121);
        }
        assert!(log.list().is_empty());
    }

    #[test]
    fn dropped_tasks_use_a_public_fallback_without_overwriting_completed_receipts() {
        let tasks = Tasks::default();
        drop(tasks.start("site:prod", Method::Docker, "owner", "deploy", None));
        let done = tasks.start("site:next", Method::Docker, "owner", "deploy", None);
        done.completed(crate::language::Text {
            key: "server.deployment.version",
            args: json!({"version":"v1.0+build-28"}),
        });
        drop(done);
        let rows = json!(tasks.list());
        assert_eq!(rows[1]["state"], "failed");
        assert_eq!(
            rows[1]["presentation"]["key"],
            "server.deployment.abandoned"
        );
        assert_eq!(rows[0]["state"], "done");
        let text = crate::language::Text::from_server(&rows[0]["presentation"]).unwrap();
        for tag in ["en", "ru", "de"] {
            assert!(
                text.render(crate::language::resolve("panel", tag))
                    .ends_with("v1.0+build-28")
            );
        }
    }

    #[test]
    fn failed_jobs_attach_only_complete_public_messages() {
        let q = Tasks::default();
        for (error, attached) in [
            (crate::language::Msg("server.deploy.missing").into(), true),
            (anyhow::anyhow!("Instance not found"), false),
            (
                crate::language::Text {
                    key: "server.field.required",
                    args: json!({"key":"д".repeat(390)}),
                }
                .into(),
                false,
            ),
        ] {
            let item = q.start("site:prod", Method::Docker, "owner", "deploy", None);
            item.failed(&error);
            let rows = json!(q.list());
            assert_eq!(rows[0]["state"], "failed");
            assert!(rows[0]["message"].as_str().unwrap().chars().count() <= 360);
            assert_eq!(rows[0].get("presentation").is_some(), attached);
            if attached {
                assert_eq!(rows[0]["presentation"]["key"], "server.deploy.missing");
            }
        }
    }

    #[test]
    fn active_deploy_survives_completed_checks() {
        let q = Tasks::default();
        let write = q.start("app:prod", Method::Compose, "owner", "deploy", Some("long"));
        for _ in 0..12 {
            let check = q.start(
                "other:dev",
                Method::Docker,
                "owner",
                "project-version",
                None,
            );
            check.finish(true, "ok");
        }
        let tasks = q.list();
        assert_eq!(tasks.len(), 8);
        assert!(tasks.iter().any(|t| t.id == "long" && t.finished.is_none()));
        write.finish(true, "ok");
        assert!(q.list().iter().any(|t| t.id == "long" && t.state == "done"));
    }
}
