//! One reviewed queue on the hub. Each next server is reached only after
//! the previous version has been applied AND independently verified.
use super::{Web, command, target};
use crate::{
    language::{Msg, Text},
    now,
    util::{digest, field, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const KEY: &str = "application-wave";
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Destination {
    node: String,
    id: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Step {
    target: Destination,
    server: String,
    from: String,
    to: String,
    release: String,
    template: bool,
    basis: String,
    backup: String,
    warning: String,
    state: String,
    after: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unconfirmed: bool,
    message: String,
    at: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    labels: BTreeMap<String, Value>,
}
impl Step {
    fn status(&mut self, label: impl Into<Text>) {
        let text = label.into();
        self.message = text.english();
        self.labels.insert("message".into(), json!(text));
    }

    fn announce(&self) -> Text {
        let text = self
            .labels
            .get("message")
            .and_then(Text::from_server)
            .unwrap_or_else(|| Text::original(&self.message));
        step_notice(&self.server, &self.target.id, text)
    }

    fn approved(&self, review: &Value) -> Result<()> {
        ensure!(
            review["release"] == self.release && review["basis"] == self.basis,
            crate::language::Msg("server.automation.batch_drift")
        );
        Ok(())
    }
}
fn step_notice(server: &str, id: &str, notice: Text) -> Text {
    Text {
        key: "server.wave.step",
        args: json!({"server":server,"id":id,"notice":notice}),
    }
}

// Do not promote diagnostic strings or hidden inner causes into a notice.
// Keep the 240-character limit for the source and the public error.
fn failure(error: &anyhow::Error) -> Text {
    crate::problem::presentation(error)
        .filter(|text| {
            text.english().chars().count() <= 240 && error.to_string().chars().count() <= 240
        })
        .unwrap_or_else(|| Msg("server.wave.failed").into())
}

// Serialize the exact original ordered fields. Labels cannot change a v1
// approval, even if a different peer supplies them during confirmation.
fn approval_id(created: i64, start: i64, end: i64, steps: &[Step]) -> Result<String> {
    let source = steps
        .iter()
        .cloned()
        .map(|mut step| {
            step.labels.clear();
            step
        })
        .collect::<Vec<_>>();
    Ok(digest(serde_json::to_vec(&(created, start, end, source))?))
}

#[derive(Serialize, Deserialize, Clone)]
struct Plan {
    id: String,
    #[serde(default)]
    generation: u64,
    created: i64,
    start: i64,
    end: i64,
    state: String,
    steps: Vec<Step>,
    boot: Uuid,
}
impl Plan {
    fn public(&self) -> Value {
        let mut result = json!(self);
        for (index, step) in self.steps.iter().enumerate() {
            let row = &mut result["steps"][index];
            // Older local queues have no captions. Validate stored warning
            // metadata again before rendering a paused or resumed review.
            row.as_object_mut().unwrap().remove("labels");
            for key in ["warning", "message"] {
                if !field(row, key).is_empty()
                    && let Some(text) = step.labels.get(key).and_then(Text::from_server)
                    && (key != "warning"
                        || crate::versions::batch_warning(&step.warning, text.key).is_some())
                {
                    row["display"][key] = json!(text.to_string());
                    row["labels"][key] = json!(text);
                }
            }
        }
        result
    }
    fn next(&self) -> Option<usize> {
        self.steps
            .iter()
            .position(|s| s.state != "done" && s.state != "unchanged")
    }
    fn pending(&self) -> bool {
        matches!(
            self.state.as_str(),
            "waiting" | "running" | "stopping" | "paused"
        )
    }
    fn reserve(&mut self, boot: Uuid, at: i64) -> Option<usize> {
        if self.state == "running" || self.state == "stopping" {
            if self.boot != boot {
                if let Some(i) = self.next() {
                    let step = &mut self.steps[i];
                    if step.state == "preparing" && !step.unconfirmed {
                        step.state = "failed".into();
                        step.status(Msg("server.wave.before"));
                    } else {
                        // Releases before 0.18 didn't persist the dispatch marker.
                        // A missing receipt is ambiguous on an interrupted apply.
                        step.unconfirmed = step.after.is_empty();
                        step.state = "unknown".into();
                        step.status(Msg("server.wave.during"));
                    }
                }
                self.state = "paused".into();
                self.boot = boot;
            }
            return None;
        }
        if self.state != "waiting" || at < self.start {
            return None;
        }
        let Some(i) = self.next() else {
            self.state = "done".into();
            return None;
        };
        let step = &mut self.steps[i];
        if at >= self.end {
            step.state = "failed".into();
            step.status(Msg("server.wave.expired"));
            self.state = "paused".into();
            return None;
        }
        step.state = if step.after.is_empty() {
            "preparing"
        } else {
            "verifying"
        }
        .into();
        step.at = at;
        step.message.clear();
        step.labels.remove("message");
        self.state = "running".into();
        self.boot = boot;
        Some(i)
    }
    fn finish(&mut self, i: usize, result: Result<(), Text>) {
        let step = &mut self.steps[i];
        step.at = now();
        match result {
            Ok(()) => {
                step.state = "done".into();
                step.status(Msg("server.wave.verified"));
                self.state = if self.next().is_none() {
                    "done"
                } else if self.state == "stopping" {
                    "paused"
                } else {
                    "waiting"
                }
                .into();
            }
            Err(reason) => {
                if step.unconfirmed {
                    step.state = "unknown".into();
                    step.status(Text {
                        key: "server.wave.unconfirmed",
                        args: json!({"reason":reason}),
                    });
                } else {
                    step.state = "failed".into();
                    step.status(reason);
                }
                self.state = "paused".into();
            }
        }
    }
    fn resume(&mut self, start: i64, end: i64) -> Result<()> {
        ensure!(
            self.state == "paused",
            crate::language::Msg("server.automation.not_paused")
        );
        let i = self
            .next()
            .ok_or(crate::language::Msg("server.automation.complete"))?;
        ensure!(
            !self.steps[i].unconfirmed
                && !(self.steps[i].state == "unknown" && self.steps[i].after.is_empty()),
            crate::language::Msg("server.automation.pending_install")
        );
        self.steps[i].state = "waiting".into();
        self.start = start;
        self.end = end;
        self.state = "waiting".into();
        Ok(())
    }
}
fn window(data: &Value, at: i64) -> Result<(i64, i64)> {
    let start = data["start"].as_i64().unwrap_or(at);
    let end = data["end"].as_i64().unwrap_or(start.saturating_add(3600));
    ensure!(
        start >= at - 900
            && start <= at + 7 * 86400
            && end > at
            && end > start
            && end - start <= 14400,
        crate::language::Msg("server.automation.window")
    );
    Ok((start, end))
}

pub(super) async fn inspect(
    s: &Web,
    node: &str,
    instance: &str,
    template: bool,
    apply: bool,
    planned_copy: bool,
) -> Result<Value> {
    let id = json!({"id":instance});
    if template {
        // A scheduled check may discover other tags. A reviewed queue can
        // only recheck its original selection, never accept a fresh offer.
        let mut p = command(s, node, "template-plan", id).await?;
        ensure!(
            p["major"] != true && p["legacy"] != true,
            crate::language::Msg("server.automation.major")
        );
        ensure!(
            p["unknown_version"] != true,
            Msg("server.recipe_update.unknown_version")
        );
        ensure!(
            p["proposed_tag"].is_null() && p["selection_only"] != true,
            Msg("server.automation.separate")
        );
        if let Some(message) = p["blocked"]
            .as_array()
            .and_then(|v| v.first())
            .and_then(Value::as_str)
            && (apply || !planned_copy || p["backup_only_block"] != true)
        {
            if let Some(reason) = Text::from_server(&p["blocked_labels"][0])
                && reason.key.starts_with("server.recipe_update.")
                && reason.english() == message
            {
                bail!(reason);
            }
            bail!(Text::original(message));
        }
        ensure!(
            p["added"].as_array().is_some_and(Vec::is_empty)
                && p["generated"].as_array().is_some_and(Vec::is_empty)
                && p["volumes_before"] == p["volumes_after"],
            crate::language::Msg("server.automation.separate")
        );
        ensure!(
            p["services"]
                .as_array()
                .is_some_and(|services| services.iter().all(|row| !matches!(
                    field(row, "change"),
                    "source" | "removed" | "added"
                ) && row["was"] == row["needs"])),
            crate::language::Msg("server.automation.service_change")
        );
        if p["template_images"]["enabled"] == true && p["changed"] == true {
            // Catalog labels can be identical even when the image changes.
            // Both the group and care UI render these two fields.
            let (before, after) = crate::placement::template_images(&p)?;
            p["current"] = json!(before);
            p["next"] = json!(after);
        } else if p["template_images"]["enabled"] == true {
            p["current"] = json!(crate::software::app_version(&p, true));
            p["next"] = json!("");
        }
        return Ok(p);
    }
    command(
        s,
        node,
        "app-update-check",
        json!({"id":instance,"refresh":apply,"planned_copy":planned_copy&&!apply}),
    )
    .await
}

fn option(app: &Value, supports_tags: bool) -> Value {
    json!({"id":app["id"], "version":crate::software::app_version(app, supports_tags),
        "method":app["method"], "template":app["template"]})
}

async fn options(s: &Web) -> Result<Value> {
    let servers = s.fleet.nodes(&s.node).await?;
    let mut list = Vec::new();
    for host in servers
        .as_array()
        .ok_or(crate::language::Msg("server.grant.nodes"))?
    {
        let node = text(host, "id")?;
        let mut info = json!({"node":node,"name":field(host,"name"),"items":[]});
        if host["online"] != true || host["control"] != true {
            let error = if host["online"] != true {
                Msg("server.automation.offline")
            } else {
                Msg("server.review_value.observe")
            };
            info["error"] = json!(error);
            info["labels"]["error"] = json!(error.presentation());
        } else {
            match command(s, node, "projects", json!({})).await {
                Ok(apps) => {
                    info["items"] = json!(
                        apps.as_array()
                            .ok_or(Msg("server.wave.missing"))?
                            .iter()
                            .filter(|app| app["runtime"]["running"] == true
                                && app["template"] != "plainstats"
                                && (app["method"] != "systemd" || !field(app, "repo").is_empty()))
                            .map(|app| option(app, host["template_image_tags"] == true))
                            .collect::<Vec<_>>()
                    )
                }
                Err(_) => {
                    let error = Msg("server.wave.instances");
                    info["error"] = json!(error);
                    info["labels"]["error"] = json!(error.presentation());
                }
            }
        }
        list.push(info);
    }
    Ok(json!({"servers":list}))
}

fn selection(data: &Value) -> Result<Vec<Destination>> {
    let targets: Vec<Destination> = serde_json::from_value(data["targets"].clone())
        .map_err(|e| crate::language::Msg("server.automation.order").because(e))?;
    ensure!(
        (1..=16).contains(&targets.len())
            && targets.iter().collect::<BTreeSet<_>>().len() == targets.len(),
        crate::language::Msg("server.automation.count")
    );
    for dest in &targets {
        ensure!(
            dest.id
                .split_once(':')
                .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
            crate::language::Msg("server.deploy.specify_instance")
        );
    }
    Ok(targets)
}

async fn review(s: &Web, data: &Value) -> Result<Plan> {
    let at = now();
    let (start, end) = window(data, at)?;
    let created = data["created"].as_i64().unwrap_or(at);
    ensure!(
        (at - 900..=at).contains(&created),
        crate::language::Msg("server.automation.plan_expired")
    );
    let mut steps = Vec::new();
    for t in selection(data)? {
        let host = target(s, &t.node).await?;
        ensure!(
            host["online"] == true && host["control"] == true,
            crate::language::Text {
                key: "server.checks.batch_denied",
                args: serde_json::json!({"instance": t.id.to_string()})
            }
        );
        let apps = command(s, &t.node, "projects", json!({})).await?;
        let app = apps
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == t.id))
            .ok_or(Msg("server.deploy.gone"))?;
        ensure!(
            app["runtime"]["running"] == true,
            crate::language::Text {
                key: "server.checks.batch_start",
                args: serde_json::json!({"instance": t.id.to_string()})
            }
        );
        let template = !field(app, "template").is_empty();
        let reply = inspect(s, &t.node, &t.id, template, false, false)
            .await
            .map_err(|e| step_notice(field(&host, "name"), &t.id, failure(&e)).because(e))?;
        let release = text(&app["runtime"], "release")?;
        ensure!(
            reply["release"] == release,
            crate::language::Msg("server.automation.release_changed")
        );
        let changed = reply["changed"] == true;
        let mut labels = BTreeMap::new();
        if let Some(message) =
            crate::versions::batch_warning(field(&reply, "warning"), field(&reply, "warning_key"))
        {
            labels.insert("warning".into(), json!(message.presentation()));
        }
        steps.push(Step {
            labels,
            target: t,
            server: field(&host, "name").to_owned(),
            from: field(&reply, "current").into(),
            to: field(&reply, "next").into(),
            release: release.to_owned(),
            template,
            basis: text(&reply, "basis")?.to_owned(),
            backup: field(&reply, "backup").into(),
            warning: field(&reply, "warning").into(),
            state: if changed { "waiting" } else { "unchanged" }.into(),
            after: String::new(),
            unconfirmed: false,
            message: String::new(),
            at: 0,
        });
    }
    let id = approval_id(created, start, end, &steps)?;
    Ok(Plan {
        id,
        generation: 0,
        created,
        start,
        end,
        state: "waiting".into(),
        steps,
        boot: s.maintenance.boot,
    })
}

async fn progress(
    s: &Web,
    plan: &Plan,
    index: usize,
    apply: impl Fn(&mut Plan) -> Result<()> + Clone + Send + 'static,
) -> Result<Plan> {
    let id = plan.id.clone();
    let boot = plan.boot;
    let generation = plan.generation;
    super::commit_progress(
        &s.node.db,
        &s.maintenance.waves,
        KEY,
        move |latest: &mut Plan| {
            // A pause during the current step is the only allowed generation change.
            ensure!(
                latest.id == id
                    && latest.boot == boot
                    && latest.next() == Some(index)
                    && ((latest.state == "running" && latest.generation == generation)
                        || (latest.state == "stopping"
                            && Some(latest.generation) == generation.checked_add(1))),
                crate::language::Msg("server.automation.queue_changed")
            );
            apply(latest)
        },
    )
    .await
}

async fn checkpoint(s: &Web, plan: &Plan, index: usize, release: &str) -> Result<()> {
    let release = release.to_owned();
    progress(s, plan, index, move |latest| {
        latest.steps[index].after = release.clone();
        latest.steps[index].unconfirmed = false;
        latest.steps[index].state = "verifying".into();
        Ok(())
    })
    .await?;
    Ok(())
}

async fn step(s: &Web, plan: &Plan, index: usize) -> Result<()> {
    let work = &plan.steps[index];
    let t = &work.target;
    let node = target(s, &t.node).await?;
    ensure!(
        node["online"] == true && node["control"] == true,
        crate::language::Msg("server.automation.connection")
    );
    let mut release = work.after.clone();
    if release.is_empty() {
        let review = inspect(s, &t.node, &t.id, work.template, true, false).await?;
        work.approved(&review)?;
        // Reserve the mutation before sending it. If no receipt arrives,
        // never dispatch it a second time from the same plan.
        progress(s, plan, index, move |latest| {
            ensure!(
                latest.state == "running" && now() < latest.end,
                crate::language::Msg("server.automation.before_send")
            );
            ensure!(
                !latest.steps[index].unconfirmed,
                crate::language::Msg("server.automation.verify_state")
            );
            latest.steps[index].state = "applying".into();
            latest.steps[index].unconfirmed = true;
            Ok(())
        })
        .await?;
        let applied = if work.template {
            command(s,&t.node,"template-apply",json!({"id":t.id,"approval":{"plan":review["plan"],"expires":review["expires"],"confirm":true}})).await?
        } else {
            command(
                s,
                &t.node,
                "deploy",
                json!({"update_id":t.id,"check":review["check"]}),
            )
            .await?
        };
        release = if work.template {
            text(&applied, "release")?
        } else {
            text(&applied["runtime"], "release")?
        }
        .to_owned();
        ensure!(
            release != work.release,
            crate::language::Msg("server.automation.new_release")
        );
        checkpoint(s, plan, index, &release).await?;
    }
    command(
        s,
        &t.node,
        "verify-instance",
        json!({"id":t.id,"release":release}),
    )
    .await?;
    Ok(())
}

async fn advance(s: &Web) -> Result<bool> {
    let db = &s.node.db;
    let (plan, index) = {
        let _hold = s.maintenance.waves.lock().await;
        let Some(mut plan) = db.load::<Plan>(KEY).await? else {
            return Ok(false);
        };
        let before = plan.state.clone();
        let claimed = plan.reserve(s.maintenance.boot, now());
        if claimed.is_some() || before != plan.state {
            plan.generation = plan
                .generation
                .checked_add(1)
                .ok_or(crate::language::Msg("server.automation.queue_id"))?;
            db.save(KEY, &plan).await?;
        }
        let Some(index) = claimed else {
            return Ok(false);
        };
        (plan, index)
    };
    let result = step(s, &plan, index).await.map_err(|error| failure(&error));
    let latest = progress(s, &plan, index, move |latest| {
        latest.finish(index, result.clone());
        latest.generation = latest
            .generation
            .checked_add(1)
            .ok_or(crate::language::Msg("server.automation.queue_id"))?;
        Ok(())
    })
    .await?;
    let item = &latest.steps[index];
    let write = crate::store::Store::announcement_writer(
        crate::store::UpdatePage::Updates,
        Some((
            &item.target.node,
            "batch",
            if item.state == "done" {
                "done"
            } else {
                "failed"
            },
        )),
        &item.announce(),
    );
    let _ = db.run(move |tx| write(tx)).await;
    Ok(latest.state == "waiting")
}

pub(super) fn kick(s: &Web) {
    let state = s.clone();
    tokio::spawn(crate::trace::Trace::current().scope(async move {
        loop {
            match advance(&state).await {
                Ok(true) => continue,
                Ok(false) => return,
                Err(_) => {
                    let _ = state
                        .node
                        .db
                        .record_text("error", None, Msg("server.wave.record"))
                        .await;
                    return;
                }
            }
        }
    }));
}
pub(super) async fn call(s: &Web, action: &str, data: &Value) -> Result<Value> {
    let db = &s.node.db;
    if action == "app-update-options" {
        return options(s).await;
    }
    if action == "app-update-status" {
        return Ok(json!({"plan":db.load::<Plan>(KEY).await?.as_ref().map(Plan::public)}));
    }
    if action == "app-update-plan" {
        return Ok(review(s, data).await?.public());
    }
    ensure!(
        data["confirm"] == true,
        crate::language::Msg("server.automation.confirm_batch")
    );
    let id = text(data, "id")?;
    let prepared = if action == "app-update-start" {
        // Avoid needless remote version checks while a previous queue owns
        // the slot. The check under the lock below still resolves races.
        ensure!(
            !db.load::<Plan>(KEY)
                .await?
                .as_ref()
                .is_some_and(Plan::pending),
            crate::language::Msg("server.automation.finish")
        );
        let plan = review(s, data).await?;
        ensure!(
            plan.id == id,
            crate::language::Msg("server.automation.order_changed")
        );
        ensure!(
            plan.next().is_some(),
            crate::language::Msg("server.automation.none")
        );
        ensure!(
            plan.steps.iter().all(|v| v.warning.is_empty()) || data["reviewed"] == true,
            crate::language::Msg("server.automation.review")
        );
        Some(plan)
    } else {
        None
    };
    let _hold = s.maintenance.waves.lock().await;
    let current = db.load::<Plan>(KEY).await?;
    let generation = current.as_ref().map_or(0, |p| p.generation);
    let mut plan = if let Some(new) = prepared {
        ensure!(
            !current.as_ref().is_some_and(Plan::pending),
            crate::language::Msg("server.automation.finish")
        );
        new
    } else {
        let mut current = current
            .filter(|p| p.id == id)
            .ok_or(crate::language::Msg("server.automation.plan"))?;
        ensure!(
            data["generation"].as_u64() == Some(generation),
            crate::language::Msg("server.automation.queue_state")
        );
        match action {
            "app-update-stop" => {
                current.state = match (text(data, "intent")?, current.state.as_str()) {
                    ("pause", "running") => "stopping",
                    ("pause", "waiting") => "paused",
                    ("pause", "paused" | "stopping") => return Ok(current.public()),
                    ("cancel", "paused") => "cancelled",
                    _ => bail!(crate::language::Msg("server.automation.pause")),
                }
                .into();
            }
            "app-update-resume" => {
                let (start, end) = window(data, now())?;
                current.resume(start, end)?;
            }
            _ => bail!(crate::language::Msg("server.automation.batch")),
        }
        current
    };
    plan.generation = generation
        .checked_add(1)
        .ok_or(crate::language::Msg("server.automation.queue_id"))?;
    db.save(KEY, &plan).await?;
    if plan.state == "waiting" {
        kick(s);
    }
    Ok(plan.public())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_choices_never_identify_a_template_release_as_the_running_app() {
        let mut app = json!({"id":"tools:prod","method":"compose","template":"it-tools",
            "version":"catalog-7","image_tag":"latest"});
        assert_eq!(option(&app, true)["version"], "");
        app["template_images"] = json!({"enabled":true,"app_version":"1.0.4"});
        assert_eq!(option(&app, true)["version"], "1.0.4");
        assert_eq!(
            option(&json!({"version":"abcdef"}), true)["version"],
            "abcdef"
        );
        let frozen = json!({"id":"tools:prod","template":"it-tools","version":"catalog-7",
            "template_hash":"previous","runtime":{"release":"initial"}});
        assert_eq!(option(&frozen, true)["version"], "");
        assert_eq!(option(&frozen, false)["version"], "catalog-7");
    }

    fn queue() -> Plan {
        Plan {
            id: "test".into(),
            generation: 1,
            created: 1000,
            start: 1200,
            end: 1600,
            state: "waiting".into(),
            boot: Uuid::new_v4(),
            steps: (1..=3)
                .map(|n| Step {
                    target: Destination {
                        node: format!("host{n}"),
                        id: "app:prod".into(),
                    },
                    server: String::new(),
                    from: "1".into(),
                    to: "2".into(),
                    release: "r1".into(),
                    template: false,
                    basis: "token".into(),
                    backup: String::new(),
                    warning: String::new(),
                    labels: Default::default(),
                    state: "waiting".into(),
                    after: String::new(),
                    unconfirmed: false,
                    message: String::new(),
                    at: 0,
                })
                .collect(),
        }
    }
    #[tokio::test]
    async fn captions_do_not_change_v1_review_ids_or_original_evidence() -> Result<()> {
        let mut plan = queue();
        let original = "Проверьте изменения коммита и отсутствие миграций данных.";
        plan.steps[0].warning = original.into();
        let id = |p: &Plan| approval_id(p.created, p.start, p.end, &p.steps);
        let old = id(&plan)?;
        // Pre-localization serialization of the ordered review above.
        assert_eq!(
            old,
            "e7bdd1af099455d2a628a95079f02f38bd7ee396d720461befc13a9287f8804a"
        );
        let value = json!(plan);
        let legacy: Plan = serde_json::from_value(value.clone())?;
        assert_eq!(legacy.public(), value);
        plan.steps[0].labels.insert(
            "warning".into(),
            json!(Msg("server.wave.commit").presentation()),
        );
        assert_eq!(id(&plan)?, old);
        let before = json!(plan);
        for (tag, expected) in [
            ("en", "Review the commit"),
            ("ru", "Проверьте изменения"),
            ("de", "Änderungen des Commits"),
        ] {
            let view = crate::language::resolve("panel", tag)
                .scope(async { plan.public() })
                .await;
            let row = &view["steps"][0];
            assert_eq!(row["warning"], original);
            assert!(field(&row["display"], "warning").contains(expected));
        }
        assert_eq!(before, json!(plan));
        let mut altered = plan.clone();
        altered.steps[0].labels.insert(
            "warning".into(),
            json!(Msg("server.wave.images").presentation()),
        );
        altered.steps[0]
            .labels
            .insert("extra".into(), json!("sensitive-path"));
        let invalid = altered.public();
        assert_eq!(invalid["steps"][0]["warning"], original);
        assert!(invalid["steps"][0].get("labels").is_none());
        assert!(invalid["steps"][0].get("display").is_none());
        assert_eq!(id(&altered)?, old);
        altered.steps[0].warning.clear();
        assert_ne!(id(&altered)?, old);
        altered = plan.clone();
        altered.steps.swap(0, 1);
        assert_ne!(id(&altered)?, old);
        let index = plan.reserve(plan.boot, plan.start).unwrap();
        plan.steps[index].unconfirmed = true;
        plan.finish(index, Err(failure(&anyhow::anyhow!("sensitive-path"))));
        let saved: Plan = serde_json::from_value(json!(plan))?;
        let row = saved.public();
        assert!(!row.to_string().contains("sensitive-path"));
        assert_eq!(
            row["steps"][0]["labels"]["message"]["key"],
            "server.wave.unconfirmed"
        );
        assert_eq!(row["steps"][0]["state"], "unknown");
        assert_eq!(row["steps"][0]["warning"], original);
        assert!(saved.steps[0].announce().english().contains("app:prod"));
        assert!(plan.resume(1201, 1620).is_err());
        Ok(())
    }

    #[test]
    fn stopped_or_paused_queue_holds_its_progress_until_explicit_cancellation() {
        let mut current = queue();
        for state in ["waiting", "running", "stopping", "paused"] {
            current.state = state.into();
            assert!(current.pending(), "{state}");
        }
        for state in ["done", "cancelled"] {
            current.state = state.into();
            assert!(!current.pending(), "{state}");
        }
    }
    #[test]
    fn a_window_closing_between_steps_defers_only_unstarted_work() {
        let mut q = queue();
        let boot = q.boot;
        assert_eq!(q.reserve(boot, q.start - 1), None);
        assert_eq!(q.reserve(boot, q.end - 1), Some(0));
        q.finish(0, Ok(()));
        assert_eq!(q.reserve(boot, q.end), None);
        assert_eq!(q.state, "paused");
        assert_eq!(q.steps[1].at, 0);
        let next = q.end + 60;
        q.resume(next, next + 60).unwrap();
        assert_eq!(q.reserve(boot, next - 1), None);
        assert_eq!(q.reserve(boot, next), Some(1));
        assert_eq!(q.steps[0].state, "done");
    }

    #[test]
    fn failure_on_two_never_starts_three_and_retry_keeps_first() {
        let mut q = queue();
        let b = q.boot;
        assert_eq!(q.reserve(b, 1100), None);
        assert_eq!(q.reserve(b, 1200), Some(0));
        assert_eq!(q.reserve(b, 1200), None);
        q.finish(0, Ok(()));
        assert_eq!(q.reserve(b, 1201), Some(1));
        q.steps[1].after = "accepted".into();
        q.finish(1, Err(failure(&anyhow::anyhow!("health failed"))));
        assert_eq!(q.reserve(b, 1202), None);
        assert_eq!(q.steps[2].at, 0);
        let mut restored: Plan = serde_json::from_value(json!(q)).unwrap();
        restored.resume(1202, 1700).unwrap();
        assert_eq!(restored.reserve(b, 1203), Some(1));
        assert_eq!(restored.steps[1].state, "verifying");
        assert!(!restored.steps[1].labels.contains_key("message"));
        assert!(restored.steps[1].message.is_empty());
        assert_eq!(restored.steps[0].state, "done");
        restored.finish(1, Ok(()));
        assert_eq!(restored.reserve(b, 1204), Some(2));
        restored.finish(2, Ok(()));
        assert_eq!(restored.state, "done");
    }
    #[test]
    fn only_a_verified_receipt_allows_resuming_an_interrupted_application() {
        for confirmed in [false, true] {
            let mut q = queue();
            q.state = "stopping".into();
            q.steps[0].state = "applying".into();
            if confirmed {
                q.steps[0].after = "applied".into();
            }
            // Legacy rows lack the dispatch marker entirely.
            let mut legacy = json!(q);
            legacy["steps"][0]
                .as_object_mut()
                .unwrap()
                .remove("unconfirmed");
            let mut restored: Plan = serde_json::from_value(legacy).unwrap();
            let boot = Uuid::new_v4();
            assert_eq!(restored.reserve(boot, 1300), None);
            assert_eq!(restored.state, "paused");
            assert_eq!(restored.resume(1301, 1500).is_ok(), confirmed);
            if confirmed {
                assert_eq!(restored.reserve(boot, 1302), Some(0));
                assert_eq!(restored.steps[0].state, "verifying");
            } else {
                restored.steps[0].unconfirmed = false; // already paused by a previous version
                assert!(restored.resume(1301, 1500).is_err());
            }
        }
    }
    #[test]
    fn stale_boot_expired_period_duplicate_or_changed_target_stop_the_queue() {
        let mut q = queue();
        let b = q.boot;
        assert_eq!(q.reserve(b, 1300), Some(0));
        assert_eq!(q.reserve(Uuid::new_v4(), 1301), None);
        assert_eq!(q.state, "paused");
        q.resume(1301, 1304).unwrap();
        assert_eq!(q.reserve(b, 1304), None);
        assert_eq!(q.state, "paused");
        assert!(
            q.steps[0]
                .approved(&json!({"basis":"token","release":"changed"}))
                .is_err()
        );
        let target = json!({"id":"app:prod","node":"local"});
        assert!(selection(&json!({"targets":[target,target]})).is_err());
        assert!(window(&json!({"start":i64::MAX}), 100).is_err());
    }
}
