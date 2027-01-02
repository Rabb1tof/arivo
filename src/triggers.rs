//! Edge-triggered rules. A persistent latch is acquired before dispatch.
//! Lack of evidence is not recovery and cannot rearm a failed restart.
use super::super::{UpdateSummary, offers, reminders, server_name};
use super::*;
use crate::api::control;
use crate::language::{Labels, Msg, Text};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Spec {
    name: String,
    signal: String,
    service: String,
    threshold: u8,
    action: String,
    delay: u16,
    cooldown: u16,
    dry_run: bool,
    ask: bool,
}
impl Default for Spec {
    fn default() -> Self {
        Self {
            name: String::new(),
            signal: "service".into(),
            service: String::new(),
            threshold: 90,
            action: "notify".into(),
            delay: 2,
            cooldown: 60,
            dry_run: true,
            ask: false,
        }
    }
}
impl Spec {
    fn parse(data: &Value) -> Result<Self> {
        let spec: Self = serde_json::from_value(data["rule"].clone())
            .map_err(|e| crate::language::Msg("server.automation.trigger").because(e))?;
        named(&spec.name)?;
        ensure!(
            spec.delay <= 1440 && (1..=10080).contains(&spec.cooldown),
            crate::language::Msg("server.automation.delay")
        );
        match spec.signal.as_str() {
            "service" => {
                crate::broker::unit(&spec.service)?;
                ensure!(
                    matches!(spec.action.as_str(), "notify" | "restart"),
                    crate::language::Msg("server.automation.service_action")
                );
                if spec.action == "restart" {
                    crate::broker::restart_target(&spec.service)?;
                }
            }
            "disk" => ensure!(
                (1..=100).contains(&spec.threshold)
                    && spec.service.is_empty()
                    && matches!(spec.action.as_str(), "notify" | "cleanup"),
                crate::language::Msg("server.automation.disk")
            ),
            "updates" => ensure!(
                spec.service.is_empty() && spec.action == "notify",
                crate::language::Msg("server.automation.notify")
            ),
            _ => bail!(crate::language::Msg("server.automation.signal")),
        }
        Ok(spec)
    }
    async fn permission(&self, s: &Web, node: &str) -> Result<()> {
        use crate::local_policy::{Feature, check};
        let grant = match self.action.as_str() {
            "restart" if !self.dry_run => Feature::AutoRestart,
            "cleanup" if !self.dry_run => Feature::Cleanup,
            _ => return Ok(()),
        };
        if node == "local" {
            return s.node.require_feature(grant).await;
        }
        let current = s
            .fleet
            .call(node, "server-permissions", &json!({}))
            .await
            .map_err(|e| crate::language::Msg("server.automation.permissions").because(e))?;
        check(&current, grant)
    }

    fn rights(&self, policy: Option<&Policy>, node: &str, write: bool) -> Result<bool> {
        let empty = &json!({});
        match self.signal.as_str() {
            "service" => {
                check(policy, "node", "services", node, empty)?;
            }
            "disk" => {
                check(policy, "node", "overview", node, empty)?;
            }
            _ => {
                check(policy, "panel", "update-center", node, empty)?;
            }
        }
        let ask = match self.action.as_str() {
            "restart" if write && !self.dry_run => {
                check(
                    policy,
                    "node",
                    "service-restart",
                    node,
                    &json!({"id":self.service}),
                )? == Mode::Ask
            }
            "cleanup" if write && !self.dry_run => {
                check(policy, "node", "cleanup-preview", node, empty)?;
                check(policy, "node", "cleanup-policy", node, empty)?;
                check(policy, "node", "cleanup-run", node, empty)?;
                true
            }
            _ => false,
        };
        Ok(ask || self.ask || self.action == "cleanup")
    }
    fn description_text(&self) -> crate::language::Text {
        let signal = match self.signal.as_str() {
            "service" => Text {
                key: "server.trigger.service",
                args: json!({"service":self.service}),
            },
            "disk" => Text {
                key: "server.trigger.disk",
                args: json!({"threshold":self.threshold}),
            },
            _ => Msg("server.trigger.updates").into(),
        };
        let action = Msg(match self.action.as_str() {
            "restart" if self.ask => "server.trigger.ask",
            "restart" => "server.trigger.restart",
            "cleanup" => "server.trigger.cleanup",
            _ => "server.trigger.notify",
        });
        Text {
            key: if self.dry_run {
                "server.trigger.test"
            } else {
                "server.trigger.condition"
            },
            args: json!({"signal":signal,"action":action.presentation(),"delay":self.delay,"cooldown":self.cooldown}),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Reservation {
    operation: Uuid,
    boot: Uuid,
    expires: i64,
    approval: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Rule {
    id: Uuid,
    node: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    former_node: String,
    spec: Spec,
    author: Origin,
    generation: u64,
    paused: bool,
    since: Option<i64>,
    last_sample: i64,
    #[serde(default)]
    disk_sample: Option<DiskSample>,
    #[serde(default)]
    missing: bool,
    last_fired: i64,
    #[serde(default)]
    last_test: i64,
    latch: Option<String>,
    pending: Option<Reservation>,
    /// Information about current observation is separate from the last action.
    reason: String,
    last: Value,
    #[serde(default)]
    labels: Labels,
    #[serde(default)]
    last_labels: Labels,
}
#[derive(Clone, Serialize, Deserialize)]
struct DiskSample {
    at: i64,
    boot: String,
}

impl DiskSample {
    fn read(data: &Value, at: i64) -> Result<Self> {
        let summary = data["ts"]
            .as_i64()
            .ok_or(crate::language::Msg("server.automation.measured"))?;
        // A fresh overview can contain the very same cached host measurement.
        // Only a native measurement without a host report uses the outer ts.
        let measured = if data["filesystems"].is_null() {
            summary
        } else {
            data["filesystems"]["ts"]
                .as_i64()
                .ok_or(crate::language::Msg("server.automation.disk_time"))?
        };
        ensure!(
            summary.abs_diff(at) <= 180
                && measured.abs_diff(at) <= 180
                && measured <= summary.saturating_add(10),
            crate::language::Msg("server.automation.disk_stale")
        );
        Ok(Self {
            at: measured,
            boot: field(&data["host"], "boot_id").into(),
        })
    }
}

struct Sample {
    active: bool,
    disk: Option<DiskSample>,
    updates: Option<Text>,
    key: String,
    reason: Text,
    allowed: bool,
}
impl Rule {
    fn still_active(&self, sample: &Sample) -> bool {
        sample.active
            && sample.allowed
            && self.latch.as_ref() == Some(&sample.key)
            && match (&self.disk_sample, &sample.disk) {
                (Some(previous), Some(now)) => previous.boot == now.boot && now.at >= previous.at,
                (None, None) => true,
                _ => false,
            }
    }

    fn reason_text(&self) -> Text {
        self.labels.read("reason", &self.reason)
    }
    fn explain(&mut self, reason: impl Into<Text>) {
        self.reason = self.labels.set("reason", reason);
    }
    fn note(&mut self, suffix: Msg) {
        let first = self.reason_text();
        self.explain(Text {
            key: "server.detail.pair",
            args: json!({"first":first,"second":suffix.presentation()}),
        });
    }
    fn record_last(&mut self, at: i64, status: &str, message: Text, include_reason: bool) {
        let mut labels = Labels::default();
        let body = labels.set("message", message);
        self.last = json!({"at":at,"status":status,"message":body});
        if include_reason {
            self.last["reason"] = json!(labels.set("reason", self.reason_text()));
        }
        self.last_labels = labels;
    }
    fn public(&self) -> Value {
        let mut labels = self.labels.clone();
        let description = labels.set("description", self.spec.description_text());
        let last = self
            .last_labels
            .show(self.last.clone(), &["reason", "message"]);
        labels.show(json!({"id":self.id,"name":self.spec.name,"node":self.node,"rule":self.spec,
            "generation":self.generation,"paused":self.paused,"since":self.since,"last_sample":self.last_sample,
            "last_fired":self.last_fired,"last_test":self.last_test,"reason":self.reason,"last":last,
            "author":self.author.name,"pending":self.pending.as_ref().map(|p|p.operation),"description":description}),&["reason","description"])
    }
    fn retired(&self) -> Value {
        let mut row = self.public();
        row["former_node"] = json!(if self.former_node.is_empty() {
            &self.node
        } else {
            &self.former_node
        });
        row["paused"] = json!(true);
        row["pending"] = Value::Null;
        let why = Msg("server.trigger.retired");
        row["reason"] = json!(why);
        row["labels"]["reason"] = json!(why.presentation());
        row
    }
    fn observe(&mut self, sample: &Sample, at: i64) -> bool {
        let clock_back = self.last_sample > at;
        if self.last_sample == 0 || clock_back || self.last_sample < at - 150 {
            self.since = None;
        }
        self.last_sample = at;
        self.explain(sample.reason.clone());
        let measured = if let Some(reading) = &sample.disk {
            match self.disk_sample.as_ref() {
                Some(prev) if prev.boot == reading.boot && prev.at == reading.at => {
                    if at.saturating_sub(reading.at) > 90 {
                        self.since = None;
                    }
                    self.note(Msg("server.trigger.no_sample"));
                    return false;
                }
                // A late sample alone is not a clock correction. Start over
                // only when the panel clock stepped back, or the retained
                // measurement is now outside the allowed future skew.
                Some(prev)
                    if prev.boot == reading.boot
                        && prev.at > reading.at
                        && !clock_back
                        && prev.at <= at.saturating_add(180) =>
                {
                    self.since = None;
                    self.note(Msg("server.trigger.clock"));
                    return false;
                }
                Some(prev)
                    if prev.boot == reading.boot
                        && reading.at > prev.at
                        && reading.at.abs_diff(prev.at) <= 90 => {}
                Some(_) => {
                    self.since = None;
                    self.note(Msg("server.trigger.gap"));
                }
                None => self.since = None,
            }
            self.disk_sample = Some(reading.clone());
            reading.at
        } else {
            at
        };
        self.missing = false;
        if !sample.active {
            self.latch = None;
            self.since = None;
            return false;
        }
        if self.latch.as_ref() == Some(&sample.key) {
            self.note(Msg("server.trigger.held"));
            return false;
        }
        if self.latch.is_some() && self.spec.signal == "updates" {
            self.since = None;
            self.latch = None;
        }
        let since = *self.since.get_or_insert(measured);
        if measured.saturating_sub(since) < i64::from(self.spec.delay) * 60 {
            self.note(Msg("server.trigger.waiting"));
            return false;
        }
        let last = if self.spec.dry_run {
            &mut self.last_test
        } else {
            &mut self.last_fired
        };
        if *last > 0 && at - *last < i64::from(self.spec.cooldown) * 60 {
            self.note(Msg("server.trigger.interval"));
            return false;
        }
        self.latch = Some(sample.key.clone());
        *last = at;
        self.generation += 1;
        true
    }
    async fn save(&self, s: &Web) -> Result<()> {
        if self.node == "local" {
            return s.node.db.save(&format!("trigger:{}", self.id), self).await;
        }
        let rule = self.clone();
        s.node
            .db
            .run(move |db| {
                let tx = db.transaction()?;
                // A sample begun before revoke must never overwrite its pause
                // or recreate the reservation after the revocation committed.
                let attached: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM kv WHERE k=?1)",
                    [format!("device:{}", rule.node)],
                    |r| r.get(0),
                )?;
                ensure!(
                    attached && rule.former_node.is_empty(),
                    crate::language::Msg("server.automation.revoked_rights")
                );
                crate::store::put(&tx, &format!("trigger:{}", rule.id), &rule)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }
    async fn rights(&self, s: &Web) -> Result<bool> {
        let policy = self.author.policy(s).await?;
        check(
            policy.as_ref(),
            "panel",
            "trigger-save",
            &self.node,
            &json!({}),
        )?;
        self.spec.rights(policy.as_ref(), &self.node, true)
    }
}

async fn read(s: &Web, id: Uuid) -> Result<Rule> {
    s.node
        .db
        .load(&format!("trigger:{id}"))
        .await?
        .ok_or_else(|| crate::language::Msg("server.automation.rule_missing").into())
}
pub(super) async fn authorize(
    s: &Web,
    p: &Policy,
    origin: &Origin,
    action: &str,
    data: &Value,
) -> Result<()> {
    let node = text(data, "node")?;
    target(s, node).await?;
    if action == "trigger-list" {
        return Ok(());
    }
    // Check ownership before the approval summary can expose a rule.
    let saved = if action != "trigger-test"
        && (action != "trigger-save" || !field(data, "id").is_empty())
    {
        let r = read(s, uuid(data)?).await?;
        ensure!(
            origin.manages(&r.author) && r.node == node,
            crate::language::Msg("server.automation.rule")
        );
        Some(r)
    } else {
        None
    };
    let rule = if action == "trigger-save" || action == "trigger-test" {
        Spec::parse(data)?
    } else {
        saved
            .ok_or(crate::language::Msg("server.automation.rule_missing"))?
            .spec
    };
    rule.rights(Some(p), node, action != "trigger-test")?;
    Ok(())
}
pub(super) async fn describe(
    s: &Web,
    action: &str,
    data: &Value,
    details: &mut Value,
    labels: &mut crate::review_text::ReviewText,
) -> Result<()> {
    if action != "trigger-list" {
        let spec = if matches!(action, "trigger-test" | "trigger-save") {
            Spec::parse(data)?
        } else {
            read(s, uuid(data)?).await?.spec
        };
        let condition = spec.description_text();
        details["Правило"] = json!(spec.name);
        details["Условие и действие"] = json!(condition.english());
        labels.set("Условие и действие", condition);
        if let Some(paused) = data["paused"].as_bool() {
            labels.set(
                "Состояние",
                crate::language::Msg(if paused {
                    "server.trigger.pause"
                } else {
                    "server.review_value.enable"
                }),
            );
            details["Состояние"] = json!(if paused {
                "Пауза"
            } else {
                "Включить"
            })
        }
    }
    Ok(())
}

async fn sample(s: &Web, node: &str, spec: &Spec) -> Result<Sample> {
    let host = target(s, node).await?;
    ensure!(
        host["online"] == true,
        crate::language::Msg("server.automation.no_connection")
    );
    let mut disk = None;
    let mut updates = None;
    let (active, key, reason, allowed) = match spec.signal.as_str() {
        "service" => {
            let inventory = command(s, node, "services", json!({"refresh":true})).await?;
            if spec.action == "restart" {
                ensure!(
                    inventory["guarded_restart"] == true,
                    crate::language::Msg("server.automation.service_update")
                );
            }
            let docker = spec.service.starts_with("docker:");
            let source = if docker { "Docker" } else { "systemd" };
            ensure!(
                crate::services::source_complete(&inventory, docker),
                crate::language::Text {
                    key: "server.checks.incomplete",
                    args: serde_json::json!({"source": source.to_string()})
                }
            );
            let item = inventory["items"]
                .as_array()
                .and_then(|v| v.iter().find(|r| r["id"] == spec.service))
                .ok_or(crate::language::Msg("server.automation.service_data"))?;
            let running = item["running"]
                .as_bool()
                .ok_or(crate::language::Msg("server.automation.service_state"))?;
            let allowed = host["control"] == true
                && inventory["control"] == true
                && item["managed_by"].is_null()
                && item["manageable"] != false
                && (item["manage"] == true || (source == "systemd" && item["restart"] == true));
            let state = field(item, "state");
            if !running {
                ensure!(
                    matches!(state, "failed" | "dead" | "exited" | "inactive" | "stopped"),
                    crate::language::Msg("server.automation.transition")
                );
            }
            (
                !running,
                spec.service.clone(),
                Text {
                    key: if running {
                        "server.trigger.running"
                    } else {
                        "server.trigger.stopped"
                    },
                    args: json!({"service":spec.service}),
                },
                allowed,
            )
        }
        "disk" => {
            let data = command(s, node, "overview", json!({})).await?;
            let capacity = data["host"]["capacity"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or(crate::language::Msg("server.automation.root"))?;
            let used = data["disk"]
                .as_u64()
                .ok_or(crate::language::Msg("server.automation.disk_data"))?;
            disk = Some(DiskSample::read(&data, now())?);
            let percent = (u128::from(used) * 100 / u128::from(capacity)).min(100);
            (
                percent >= u128::from(spec.threshold),
                "disk".into(),
                Text {
                    key: "server.trigger.usage",
                    args: json!({"percent":percent,"threshold":spec.threshold}),
                },
                host["control"] == true,
            )
        }
        _ => {
            let db = &s.node.db;
            let inv: crate::software::Inventory = db
                .load(&format!("versions:{node}"))
                .await?
                .ok_or(crate::language::Msg("server.automation.check_versions"))?;
            ensure!(
                (now() - 172800..=now() + 120).contains(&inv.checked),
                crate::language::Msg("server.automation.check_stale")
            );
            let muted_items = reminders(db, node).await?;
            let mut summary = UpdateSummary::default();
            let items = offers::rule_offers(&inv, &muted_items, &mut summary);
            updates = summary.message(server_name(&host, node));
            (
                !items.is_empty(),
                digest(serde_json::to_vec(&items)?),
                Text {
                    key: "server.trigger.available",
                    args: json!({"count":items.len()}),
                },
                true,
            )
        }
    };
    Ok(Sample {
        active,
        disk,
        updates,
        key,
        reason,
        allowed: allowed || spec.action == "notify",
    })
}

pub(in crate::api) struct Proposal<'a> {
    pub(in crate::api) id: Uuid,
    pub(in crate::api) node: &'a str,
    pub(in crate::api) generation: u64,
    pub(in crate::api) title: &'a str,
    pub(in crate::api) operation: &'a str,
}
pub(in crate::api) async fn check_proposal(s: &Web, id: Uuid, generation: u64) -> Result<()> {
    let r = read(s, id).await?;
    ensure!(
        !r.paused
            && !r.spec.dry_run
            && r.generation == generation
            && r.pending
                .as_ref()
                .is_some_and(|p| p.approval && p.boot == s.maintenance.boot && p.expires > now()),
        crate::language::Msg("server.automation.paused")
    );
    r.rights(s).await?;
    r.spec.permission(s, &r.node).await?;
    let live = sample(s, &r.node, &r.spec).await?;
    ensure!(
        r.still_active(&live),
        crate::language::Msg("server.automation.trigger_changed")
    );
    Ok(())
}

async fn report(
    s: &Web,
    r: &Rule,
    status: &str,
    detail: Text,
    updates: Option<Text>,
) -> Result<()> {
    let failed = matches!(status, "failed" | "revoked" | "unknown");
    let message = if status == "unknown" {
        Text {
            key: "server.trigger.unknown",
            args: json!({"name":r.spec.name,"node":r.node,"message":detail}),
        }
    } else {
        Text {
            key: "server.trigger.event",
            args: json!({"name":r.spec.name,"node":r.node,"condition":r.spec.description_text(),"message":detail}),
        }
    };
    let simulated = r.spec.dry_run && !failed;
    s.node
        .db
        .record_text(
            if simulated { "schedule" } else { "alert" },
            Some((
                &r.node,
                "scheduler",
                if status == "unknown" {
                    "unknown"
                } else if failed {
                    "failed"
                } else {
                    "done"
                },
            )),
            message.clone(),
        )
        .await?;
    if !simulated {
        let topic = if failed || r.spec.signal == "service" {
            "urgent"
        } else if r.spec.signal == "updates" {
            "updates"
        } else {
            "load"
        };
        // Use the exact observation that fired the rule. A second inventory
        // read could describe another release or a newly muted offer.
        let body = if let Some(summary) = updates {
            vec![
                summary,
                Text {
                    key: "delivery.update_rule",
                    args: json!({"name":r.spec.name}),
                },
            ]
        } else {
            vec![message]
        };
        let delivery = s
            .notify
            .scheduled(
                &s.node.db,
                &r.node,
                topic,
                format!("event-sent:{}", r.id),
                json!([r.generation, status]),
                crate::notify::ReportKind::Rule.task(&s.node, body),
            )
            .await?;
        if !delivery.full.is_empty() {
            // An action may have completed before its report was queued.
            // Do not change the latch, repeat the action or overwrite a
            // newer result if the owner changed this rule meanwhile.
            let _hold = s.maintenance.triggers.lock().await;
            if let Ok(mut current) = read(s, r.id).await
                && current.generation == r.generation
                && current.last == r.last
            {
                let prior = current
                    .last_labels
                    .read("message", field(&current.last, "message"));
                current.last["message"] =
                    json!(current.last_labels.set("message", delivery.annotate(prior)));
                current.save(s).await?;
            }
        }
    }
    Ok(())
}
pub(in crate::api) async fn decision_result(
    s: &Web,
    id: Uuid,
    operation: Uuid,
    state: &str,
) -> Result<()> {
    let message = Msg(match state {
        "done" => "server.trigger.approved",
        "rejected" => "server.trigger.declined",
        "unknown" => "server.trigger.uncertain",
        _ => "server.trigger.failed",
    });
    finish(s, id, operation, state, message.into(), None).await
}
async fn finish(
    s: &Web,
    id: Uuid,
    operation: Uuid,
    status: &str,
    detail: Text,
    updates: Option<Text>,
) -> Result<()> {
    let r = {
        let _hold = s.maintenance.triggers.lock().await;
        let Ok(mut r) = read(s, id).await else {
            return Ok(());
        };
        if r.pending.as_ref().is_none_or(|p| p.operation != operation) {
            return Ok(());
        }
        r.pending = None;
        r.record_last(now(), status, detail.clone(), true);
        r.save(s).await?;
        r
    };
    report(s, &r, status, detail, updates).await
}
enum Firing {
    Requested,
    Completed(Msg),
}
async fn act(s: &Web, r: &Rule, pending: &Reservation) -> Result<Firing> {
    let ask = r.rights(s).await?;
    if r.spec.dry_run {
        return Ok(Firing::Completed(Msg("server.trigger.dry_run")));
    }
    if r.spec.action == "notify" {
        return Ok(Firing::Completed(Msg("server.trigger.met")));
    }
    ensure!(
        !ask || pending.approval,
        crate::language::Msg("server.automation.confirmation_changed")
    );
    r.spec.permission(s, &r.node).await?;
    let live = sample(s, &r.node, &r.spec).await?;
    ensure!(
        r.still_active(&live),
        crate::language::Msg("server.automation.condition")
    );
    if pending.approval {
        let (operation, data) = if r.spec.action == "cleanup" {
            let rules = command(s, &r.node, "cleanup-policy", json!({})).await?;
            ensure!(
                rules["policy"]["mode"] != "report",
                crate::language::Msg("server.automation.report")
            );
            let plan = command(s, &r.node, "cleanup-preview", json!({})).await?;
            ensure!(
                plan["incomplete"] != true,
                crate::language::Msg("server.automation.incomplete")
            );
            if plan["count"] == 0 {
                return Ok(Firing::Completed(Msg("server.trigger.empty")));
            }
            (
                "cleanup-run",
                json!({"confirmed":text(&plan,"confirmed")?,"request_id":pending.operation}),
            )
        } else {
            (
                "service-restart",
                json!({"id":r.spec.service,"request_id":pending.operation,"automatic":true}),
            )
        };
        control::ask_rule(
            s,
            Proposal {
                id: r.id,
                node: &r.node,
                generation: r.generation,
                title: &r.spec.name,
                operation,
            },
            data,
        )
        .await?;
        return Ok(Firing::Requested);
    }
    ensure!(
        r.spec.action == "restart",
        crate::language::Msg("server.automation.owner_confirm")
    );
    let current = read(s, r.id).await?;
    ensure!(
        !current.paused && current.generation == r.generation && !current.rights(s).await?,
        crate::language::Msg("server.automation.rule_rights")
    );
    command(
        s,
        &r.node,
        "service-restart",
        json!({"id":r.spec.service,"automatic":true}),
    )
    .await?;
    verify_restart(s, r.id).await?;
    Ok(Firing::Completed(Msg("server.trigger.restarted")))
}
pub(in crate::api) async fn verify_restart(s: &Web, id: Uuid) -> Result<()> {
    let r = read(s, id).await?;
    for _ in 0..4 {
        if sample(s, &r.node, &r.spec).await.is_ok_and(|v| !v.active) {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    bail!(crate::language::Msg("server.automation.start"))
}
async fn once(s: &Web, id: Uuid) -> Result<()> {
    let base = read(s, id).await?;
    if base.paused {
        return Ok(());
    }
    if let Some(pending) = &base.pending {
        if pending.boot != s.maintenance.boot || pending.expires <= now() {
            finish(
                s,
                id,
                pending.operation,
                "unknown",
                Msg("server.trigger.expired").into(),
                None,
            )
            .await?;
        } else if pending.approval
            && check_proposal(s, id, base.generation).await.is_err()
            && control::cancel_trigger(s, id, pending.operation).await?
        {
            finish(
                s,
                id,
                pending.operation,
                "expired",
                Msg("server.trigger.withdrawn").into(),
                None,
            )
            .await?;
        }
        return Ok(());
    }
    let Ok(authority) = base.rights(s).await else {
        pause_revoked(s, &base).await?;
        return Ok(());
    };
    let sample = sample(s, &base.node, &base.spec).await;
    let (r, pending, updates) = {
        let _hold = s.maintenance.triggers.lock().await;
        let mut r = read(s, id).await?;
        if r.paused || base.generation != r.generation || r.pending.is_some() {
            return Ok(());
        }
        let at = now();
        let data = match sample {
            Ok(data) => data,
            Err(e) => {
                r.last_sample = at;
                r.since = None;
                r.explain(Text {
                    key: "server.trigger.no_reading",
                    args: json!({"reason":crate::problem::short_detail(&e,240)}),
                });
                let notify = !r.missing
                    && !r.spec.dry_run
                    && matches!(r.spec.signal.as_str(), "service" | "disk");
                r.missing = true;
                if notify {
                    r.generation += 1;
                    r.record_last(at, "unknown", r.reason_text(), false);
                }
                r.save(s).await?;
                drop(_hold);
                if notify {
                    report(s, &r, "unknown", r.reason_text(), None).await?;
                }
                return Ok(());
            }
        };
        if !data.allowed && !r.spec.dry_run {
            r.paused = true;
            r.generation += 1;
            r.explain(Msg("server.trigger.denied"));
            r.record_last(at, "revoked", r.reason_text(), false);
            r.save(s).await?;
            drop(_hold);
            report(s, &r, "revoked", r.reason_text(), None).await?;
            return Ok(());
        }
        if !r.observe(&data, at) {
            r.save(s).await?;
            return Ok(());
        }
        let approval = authority && !r.spec.dry_run && r.spec.action != "notify";
        // Cover deletion/recreation of a rule and multiple overlapping rules.
        if !r.spec.dry_run && r.spec.action != "notify" {
            let slot = format!(
                "trigger-limit:{}",
                digest(serde_json::to_vec(&(
                    &r.node,
                    &r.spec.action,
                    &r.spec.service
                ))?)
            );
            let cooldown = s.node.db.load::<i64>(&slot).await?.unwrap_or_default();
            if cooldown > at {
                r.note(Msg("server.trigger.duplicate"));
                r.record_last(at, "limited", r.reason_text(), false);
                r.save(s).await?;
                return Ok(());
            }
            s.node
                .db
                .save(&slot, &(at + i64::from(r.spec.cooldown) * 60))
                .await?;
        }
        let pending = Reservation {
            operation: Uuid::new_v4(),
            boot: s.maintenance.boot,
            expires: at + 900,
            approval,
        };
        r.pending = Some(pending.clone());
        r.record_last(
            at,
            if approval { "pending" } else { "running" },
            r.reason_text(),
            true,
        );
        r.save(s).await?;
        (r, pending, data.updates)
    };
    let result = act(s, &r, &pending).await;
    match result {
        Ok(Firing::Requested) => {
            s.node
                .db
                .record_text(
                    "schedule",
                    Some((&r.node, "scheduler", "requested")),
                    Text {
                        key: "server.trigger.request",
                        args: json!({"name":r.spec.name,"reason":r.reason_text()}),
                    },
                )
                .await
        }
        Ok(Firing::Completed(message)) => {
            finish(
                s,
                r.id,
                pending.operation,
                if r.spec.dry_run { "test" } else { "done" },
                message.into(),
                updates,
            )
            .await
        }
        Err(e) if e.is::<crate::broker::MissingMutationReply>() => {
            decision_result(s, r.id, pending.operation, "unknown").await
        }
        Err(e) => {
            finish(
                s,
                r.id,
                pending.operation,
                "failed",
                crate::problem::short_detail(&e, 240),
                None,
            )
            .await
        }
    }
}

async fn pause_revoked(s: &Web, base: &Rule) -> Result<()> {
    let _hold = s.maintenance.triggers.lock().await;
    let mut r = read(s, base.id).await?;
    if r.paused || r.generation != base.generation {
        return Ok(());
    }
    r.paused = true;
    r.generation += 1;
    r.explain(Msg("server.trigger.revoked"));
    r.record_last(now(), "revoked", r.reason_text(), false);
    r.save(s).await?;
    drop(_hold);
    report(s, &r, "revoked", r.reason_text(), None).await
}

async fn attached_nodes(s: &Web) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::from(["local".to_owned()]);
    for device in s.node.db.list::<Value>("device:").await? {
        ids.insert(text(&device, "id")?.to_owned());
    }
    Ok(ids)
}

pub(super) async fn evaluate(s: &Web) -> Result<()> {
    let rules = s.node.db.list::<Rule>("trigger:").await?;
    if rules.is_empty() {
        return Ok(());
    }
    let attached = attached_nodes(s).await?;
    let mut retired = BTreeSet::new();
    for rule in rules {
        if !attached.contains(&rule.node) {
            // Records written by older versions can predate the atomic pause.
            if rule.former_node.is_empty() && retired.insert(rule.node.clone()) {
                s.node
                    .db
                    .run(move |db| {
                        let tx = db.transaction()?;
                        if crate::store::get::<Value>(&tx, &format!("device:{}", rule.node))?
                            .is_none()
                        {
                            crate::fleet::Fleet::deactivate_rules(&tx, &rule.node, &rule.node)?;
                        }
                        tx.commit()?;
                        Ok(())
                    })
                    .await?;
            }
            continue;
        }
        let at = now();
        if !rule.paused
            && rule.former_node.is_empty()
            && (rule.last_sample <= at - 45
                || rule.spec.signal == "disk" && rule.last_sample > at
                || rule.pending.is_some())
            && let Err(e) = Trace::default()
                .scope(async {
                    Trace::method("scheduler");
                    once(s, rule.id).await
                })
                .await
        {
            s.node
                .db
                .record_text("error",None,Text{key:"server.trigger.save",args:json!({"name":rule.spec.name,"reason":crate::problem::short_detail(&e,240)})},
                )
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn call(s: &Web, source: Origin, action: &str, data: Value) -> Result<Value> {
    let db = &s.node.db;
    let node = text(&data, "node")?;
    let attached = attached_nodes(s).await?;
    let retired = !attached.contains(node);
    let owner = source.owner && !source.key;
    ensure!(
        !retired
            || owner
                && Uuid::parse_str(node).is_ok()
                && matches!(action, "trigger-list" | "trigger-delete"),
        crate::language::Msg("server.automation.rule_server")
    );
    if action == "trigger-list" {
        let rules = db.list::<Rule>("trigger:").await?;
        let items = rules
            .iter()
            .filter(|r| r.node == node && source.manages(&r.author))
            .map(|r| if retired { r.retired() } else { r.public() })
            .collect::<Vec<_>>();
        let mut response = json!({"items":items});
        if owner && !retired {
            response["detached"] = json!(
                rules
                    .iter()
                    .filter(|r| !attached.contains(&r.node))
                    .map(Rule::retired)
                    .collect::<Vec<_>>()
            );
        }
        return Ok(response);
    }
    if matches!(action, "trigger-test" | "trigger-save") {
        let spec = Spec::parse(&data)?;
        let policy = source.policy(s).await?;
        let rights = spec.rights(policy.as_ref(), node, true);
        let observed = sample(s, node, &spec).await;
        if action == "trigger-test" {
            let reply = |active: Option<bool>,
                         reason: Text,
                         allowed: bool,
                         confirmation: Option<bool>| {
                let mut labels = Labels::default();
                let reason = labels.set("reason", reason);
                let description = labels.set("description", spec.description_text());
                let mut result = json!({"active":active,"reason":reason,"allowed":allowed,"description":description});
                if let Some(ok) = confirmation {
                    result["confirmation"] = json!(ok);
                }
                labels.show(result, &["reason", "description"])
            };
            if rights.is_ok()
                && let Err(e) = spec.permission(s, node).await
            {
                return Ok(reply(
                    observed.ok().map(|sample| sample.active),
                    crate::problem::short_detail(&e, 240),
                    false,
                    None,
                ));
            }
            return Ok(match observed {
                Ok(v) => reply(
                    Some(v.active),
                    v.reason,
                    v.allowed && rights.is_ok(),
                    Some(rights.unwrap_or(true)),
                ),
                Err(e) => reply(None, crate::problem::short_detail(&e, 240), false, None),
            });
        }
        rights?;
        if !spec.dry_run && spec.action != "notify" {
            ensure!(
                data["confirm"] == true,
                crate::language::Msg("server.automation.rule_confirm")
            );
            spec.permission(s, node).await?;
            ensure!(
                observed?.allowed,
                crate::language::Msg("server.automation.rule_access")
            )
        }
        let _hold = s.maintenance.triggers.lock().await;
        let all = db.list::<Rule>("trigger:").await?;
        let mut r = if field(&data, "id").is_empty() {
            ensure!(
                all.len() < 64,
                crate::language::Msg("server.automation.rule_limit")
            );
            Rule {
                id: Uuid::new_v4(),
                node: node.into(),
                former_node: String::new(),
                author: source.clone(),
                generation: 0,
                spec: spec.clone(),
                paused: false,
                since: None,
                last_sample: 0,
                disk_sample: None,
                missing: false,
                last_fired: 0,
                last_test: 0,
                latch: None,
                pending: None,
                reason: String::new(),
                labels: Labels::default(),
                last_labels: Labels::default(),
                last: Value::Null,
            }
        } else {
            let old = read(s, uuid(&data)?).await?;
            ensure!(
                source.manages(&old.author)
                    && old.node == node
                    && data["generation"] == old.generation
                    && old.pending.is_none(),
                crate::language::Msg("server.automation.rule_busy")
            );
            old
        };
        ensure!(
            !all.iter().any(|other| other.id != r.id
                && other.node == node
                && other.spec.name == spec.name),
            crate::language::Msg("server.automation.rule_name")
        );
        r.spec = spec;
        r.author = source;
        r.generation += 1;
        r.since = None;
        r.last_sample = 0;
        r.disk_sample = None;
        r.missing = false;
        r.latch = None;
        r.explain(Msg("server.trigger.pending"));
        r.save(s).await?;
        db.record_text(
            "schedule",
            Some((node, "owner", "done")),
            Text {
                key: "server.trigger.save",
                args: json!({"name":r.spec.name,"reason":r.spec.description_text()}),
            },
        )
        .await?;
        return Ok(r.public());
    }
    let id = uuid(&data)?;
    // A disconnected remote executor must not hold up other rule checks
    // while confirming the local grant for this generation.
    if action == "trigger-pause" && data["paused"] == false {
        let prior = read(s, id).await?;
        ensure!(
            source.manages(&prior.author)
                && prior.node == node
                && data["generation"] == prior.generation,
            crate::language::Msg("server.automation.rule_changed")
        );
        prior.spec.permission(s, node).await?;
    }
    let _hold = s.maintenance.triggers.lock().await;
    let mut r = read(s, id).await?;
    ensure!(
        source.manages(&r.author) && r.node == node && data["generation"] == r.generation,
        crate::language::Msg("server.automation.rule_changed")
    );
    let pending = r.pending.as_ref().map(|p| p.operation);
    match action {
        "trigger-check" => {
            drop(_hold);
            ensure!(!r.paused, crate::language::Msg("server.automation.enable"));
            once(s, id).await?;
            return Ok(read(s, id).await?.public());
        }
        "trigger-pause" => {
            r.paused = data["paused"]
                .as_bool()
                .ok_or(crate::language::Msg("server.automation.rule_state"))?;
            r.generation += 1;
            if !r.paused {
                r.rights(s).await?;
            }
            ensure!(
                r.pending.as_ref().is_none_or(|v| v.approval),
                crate::language::Msg("server.automation.wait_action")
            );
            r.pending = None;
            r.since = None;
            r.explain(Msg(if r.paused {
                "server.trigger.paused"
            } else {
                "server.trigger.pending"
            }));
            r.save(s).await?;
        }
        "trigger-delete" => {
            ensure!(
                data["confirm"] == true
                    && (retired || r.pending.as_ref().is_none_or(|v| v.approval)),
                crate::language::Msg("server.automation.rule_delete")
            );
            db.delete(&format!("trigger:{id}")).await?;
        }
        _ => bail!(crate::language::Msg("server.automation.rule_unknown")),
    }
    drop(_hold);
    if let Some(operation) = pending {
        control::cancel_trigger(s, id, operation).await?;
    }
    let key = if action == "trigger-delete" {
        "server.trigger.deleted"
    } else if r.paused {
        "server.trigger.pause_record"
    } else {
        "server.trigger.enabled"
    };
    db.record_text(
        "schedule",
        Some((node, "owner", "done")),
        Text {
            key,
            args: json!({"name":r.spec.name}),
        },
    )
    .await?;
    Ok(r.public())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule() -> Rule {
        Rule {
            id: Uuid::new_v4(),
            node: "local".into(),
            former_node: String::new(),
            generation: 1,
            paused: false,
            author: Origin {
                member: None,
                source: None,
                generation: 0,
                key: false,
                owner: true,
                name: "fixture".into(),
            },
            spec: Spec {
                delay: 2,
                cooldown: 10,
                ..Default::default()
            },
            last_sample: 0,
            disk_sample: None,
            missing: false,
            last_fired: 0,
            last_test: 0,
            since: None,
            latch: None,
            reason: String::new(),
            labels: Labels::default(),
            last_labels: Labels::default(),
            pending: None,
            last: Value::Null,
        }
    }
    #[tokio::test]
    async fn update_rule_reports_the_firing_snapshot_once_and_prioritizes_important_packages()
    -> Result<()> {
        use crate::software::{Component, Inventory};
        let (_dir, s, _socket) = super::super::super::jobs::guards::fixture().await?;
        let db = &s.node.db;
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true}},
            "rules":{"local":{"routes":{"updates":["mail"]}}}}),
        )
        .await?;
        let mut snapshot = crate::metrics::Snapshot::default();
        snapshot.host.name = "edge.example".to_owned();
        s.node
            .metrics
            .latest
            .send_replace(std::sync::Arc::new(snapshot));
        let mut rows = Vec::new();
        for i in 0..11 {
            let mut row =
                Component::new("package", &format!("package-{i}"), "1.2", "private-source");
            row.arch = "amd64".into();
            row.candidate("1.3");
            row.important = i == 10;
            if i == 0 {
                row.checked = Some(now() - 3 * 86400);
            }
            if i == 1 {
                db.save(
                    "reminders:local",
                    &json!({(row.key()):{"version":"1.3","until":now()+3600}}),
                )
                .await?;
            }
            rows.push(row);
        }
        db.save(
            "versions:local",
            &Inventory {
                node: "local".into(),
                checked: now(),
                rows,
                ..Default::default()
            },
        )
        .await?;
        let mut r = rule();
        r.spec = Spec {
            name: "Ops".into(),
            signal: "updates".into(),
            delay: 0,
            dry_run: false,
            ..Default::default()
        };
        r.save(&s).await?;
        once(&s, r.id).await?;
        once(&s, r.id).await?;
        let queue = s.notify.call(&s.node, "deliveries", json!({})).await?;
        assert_eq!(queue.as_array().unwrap().len(), 1);
        let body = field(&queue[0], "message");
        assert!(body.starts_with("edge.example · Updates available (9), including important updates. Showing 8.\npackage-10:amd64 · Important system package · 1.2 → 1.3\n"), "{body}");
        assert_eq!(body.matches("1.2 → 1.3").count(), 8);
        assert!(body.contains("Maintenance → Updates.\nNotification rule · Ops\nTime  "));
        assert!(body.ends_with(" UTC"));
        for excluded in [
            "package-0:",
            "package-1:",
            "private-source",
            "Condition met",
        ] {
            assert!(!body.contains(excluded));
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_full_notification_channel_keeps_the_completed_action_and_the_original_latch()
    -> Result<()> {
        use super::super::super::jobs::guards::fixture;
        let (_dir, s, _listener) = fixture().await?;
        let db = &s.node.db;
        let mut r = rule();
        r.spec.signal = "updates".into();
        r.spec.action = "notify".into();
        r.spec.dry_run = false;
        let operation = Uuid::new_v4();
        r.pending = Some(Reservation {
            operation,
            boot: s.maintenance.boot,
            expires: now() + 120,
            approval: false,
        });
        r.latch = Some("already-processed".into());
        r.save(&s).await?;
        db.save(
            "channels",
            &json!({"channels":{"webhook":{"enabled":true},"mail":{"enabled":true}},
            "rules":{&r.node:{"routes":{"updates":["webhook","mail"]}}}}),
        )
        .await?;
        db.run(|db| {
            for _ in 0..64 {
                db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(1,'webhook','local','busy','waiting',1,0)",[])?;
            }
            Ok(())
        }).await?;
        for _ in 0..2 {
            finish(
                &s,
                r.id,
                operation,
                "done",
                Msg("server.trigger.met").into(),
                None,
            )
            .await?;
        }
        let current = read(&s, r.id).await?;
        assert!(current.pending.is_none());
        assert_eq!(current.latch, r.latch);
        assert_eq!(current.last["status"], "done");
        let message = field(&current.last, "message");
        assert!(
            message.contains(&Msg("server.trigger.met").english())
                && message.contains("Notification queue full"),
            "{message}"
        );
        assert_eq!(db.events(Some("alert".into()), 10).await?.len(), 1);
        assert_eq!(db.events(Some("integration".into()), 10).await?.len(), 1);
        db.run(|db| {
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM deliveries WHERE channel='mail'",
                    [],
                    |row| row.get::<_, i64>(0)
                )?,
                1
            );
            Ok(())
        })
        .await
    }

    #[tokio::test]
    async fn approval_receipt_has_one_result_and_independent_delivery_languages() -> Result<()> {
        use super::super::super::jobs::guards::fixture;
        let (_dir, s, _listener) = fixture().await?;
        // No delivery workers are running. Exercise the real durable queue.
        for (channel, secret, tag) in [
            (
                "discord",
                "https://discord.com/api/webhooks/fixture-only",
                "de",
            ),
            ("webhook", "https://notify.invalid/fixture-only", "ru"),
        ] {
            s.notify.call(&s.node,"channel-set",json!({"channel":channel,"config":{"enabled":true,"secret":secret,"language":tag}})).await?;
        }
        s.notify
            .call(
                &s.node,
                "rules-set",
                json!({"rules":{"routes":{"urgent":["discord","webhook"]}}}),
            )
            .await?;
        let mut r = rule();
        r.spec.name = "owner <name> {name}".into();
        r.spec.signal = "disk".into();
        r.spec.action = "cleanup".into();
        r.spec.dry_run = false;
        r.explain(Msg("server.trigger.pending"));
        let operation = Uuid::new_v4();
        r.pending = Some(Reservation {
            operation,
            boot: s.maintenance.boot,
            expires: now() + 120,
            approval: true,
        });
        r.save(&s).await?;
        decision_result(&s, r.id, Uuid::new_v4(), "done").await?;
        assert_eq!(read(&s, r.id).await?.pending.unwrap().operation, operation);
        decision_result(&s, r.id, operation, "unknown").await?;
        let previous = read(&s, r.id).await?;
        assert_eq!(previous.last["status"], "unknown");
        assert!(previous.pending.is_none());
        let deliveries = || s.notify.call(&s.node, "deliveries", json!({}));
        let sent = deliveries().await?;
        assert_eq!(sent.as_array().unwrap().len(), 2);
        for (index, tag, wording) in [
            ("discord", "de", "Keine Bestätigung"),
            ("webhook", "ru", "Сверьте"),
        ] {
            let item = sent
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["channel"] == index)
                .unwrap();
            assert_eq!(item["language"], tag);
            assert!(field(item, "message").contains(wording));
            assert!(field(item, "message").contains(&r.spec.name));
        }
        let history = s.node.db.events(Some("alert".into()), 10).await?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["outcome"], "unknown");
        for (tag, marker) in [
            ("de", "Keine Bestätigung"),
            ("en", "No confirmation"),
            ("ru", "Сверьте"),
        ] {
            let lang = crate::language::resolve("panel", tag);
            let mut rows = json!(history);
            let visible = lang
                .scope(async {
                    decision_result(&s, r.id, operation, "done").await.unwrap();
                    crate::store::present("events", &mut rows);
                    read(&s, r.id).await.unwrap().public()
                })
                .await;
            assert_eq!(visible["generation"], r.generation);
            assert_eq!(visible["last"]["at"], previous.last["at"]);
            assert_eq!(visible["last"]["status"], "unknown");
            assert!(field(&visible["last"], "message").contains(marker));
            assert!(field(&rows[0]["display"], "message").contains(marker));
            assert_eq!(rows[0]["id"], history[0]["id"]);
        }
        assert_eq!(deliveries().await?, sent);
        assert_eq!(s.node.db.events(Some("alert".into()), 10).await?, history);
        Ok(())
    }

    #[tokio::test]
    async fn revoked_target_retires_rules_and_pending_approvals_even_when_a_name_is_reused()
    -> Result<()> {
        use super::super::super::jobs::guards::fixture;
        let (_dir, s, _listener) = fixture().await?;
        let db = &s.node.db;
        let id = Uuid::new_v4().simple().to_string();
        let other = Uuid::new_v4().simple().to_string();
        let device = |id: &str| json!({"id":id,"name":"Edge","fingerprint":"fixture","control":true,"updates":false,"created":1});
        db.save(&format!("device:{id}"), &device(&id)).await?;
        let owner = rule().author;
        let mut r = rule();
        r.spec.name = "Edge alerts".into();
        r.node = id.clone();
        let ticket = Uuid::new_v4();
        r.pending = Some(Reservation {
            operation: ticket,
            boot: s.maintenance.boot,
            expires: now() + 120,
            approval: true,
        });
        r.save(&s).await?;
        let other_ticket = Uuid::new_v4();
        let completed = Uuid::new_v4();
        for (rid, node, state) in [
            (ticket, &id, "pending"),
            (other_ticket, &other, "pending"),
            (completed, &id, "done"),
        ] {
            db.save(
                &format!("receipt:{rid}"),
                &json!({"id":rid,"actor_id":r.id,"kind":"trigger","node":node,"state":state}),
            )
            .await?;
        }
        let current = call(&s, owner.clone(), "trigger-list", json!({"node":id})).await?;
        assert_eq!(current["items"][0]["pending"], ticket.to_string());
        s.fleet.manage("revoke", json!({"id":id})).await?;
        assert!(r.save(&s).await.is_err());
        assert!(check_proposal(&s, r.id, r.generation).await.is_err());
        for (rid, state) in [
            (ticket, "expired"),
            (other_ticket, "pending"),
            (completed, "done"),
        ] {
            let record = db.load::<Value>(&format!("receipt:{rid}")).await?.unwrap();
            assert_eq!(record["id"], rid.to_string());
            assert_eq!(record["state"], state);
        }
        db.save(&format!("device:{other}"), &device(&other)).await?;
        evaluate(&s).await?;
        let next = call(&s, owner.clone(), "trigger-list", json!({"node":other})).await?;
        assert_eq!(next["items"], json!([]));
        assert_eq!(next["detached"][0]["former_node"], "Edge");
        let retired = call(&s, owner.clone(), "trigger-list", json!({"node":id})).await?;
        let paused = read(&s, r.id).await?;
        assert!(paused.paused && paused.pending.is_none() && paused.generation > r.generation);
        assert!(retired["items"][0]["paused"] == true);
        let request = json!({"node":id,"id":r.id,"generation":paused.generation,"confirm":true,"paused":false});
        let key = Origin::delegated(Uuid::new_v4(), 1, true, "automation".into(), None);
        for action in ["trigger-list", "trigger-delete"] {
            assert!(
                call(&s, key.clone(), action, request.clone())
                    .await
                    .is_err()
            );
        }
        for action in ["trigger-check", "trigger-pause", "trigger-save"] {
            assert!(
                call(&s, owner.clone(), action, request.clone())
                    .await
                    .is_err()
            );
        }
        call(&s, owner, "trigger-delete", request).await?;
        assert!(db.list::<Rule>("trigger:").await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn pre_upgrade_rule_without_a_registered_node_is_retired_without_running() -> Result<()> {
        let (_dir, s, _listener) = super::super::super::jobs::guards::fixture().await?;
        let mut r = rule();
        r.node = Uuid::new_v4().simple().to_string();
        s.node.db.save(&format!("trigger:{}", r.id), &r).await?;
        let inventory = call(
            &s,
            r.author.clone(),
            "trigger-list",
            json!({"node":"local"}),
        )
        .await?;
        assert_eq!(inventory["detached"][0]["id"], r.id.to_string());
        evaluate(&s).await?;
        evaluate(&s).await?;
        let retired = read(&s, r.id).await?;
        assert!(retired.paused && retired.generation == r.generation + 1);
        assert_eq!(retired.last_sample, 0);
        Ok(())
    }

    fn signal(active: bool) -> Sample {
        Sample {
            active,
            disk: None,
            updates: None,
            allowed: true,
            key: "stopped".into(),
            reason: Text::literal("Fixture"),
        }
    }
    #[test]
    fn cached_storage_cannot_extend_a_disk_alarm_or_rearm_it() -> Result<()> {
        let disk = |active, overview, at, boot| -> Result<_> {
            let data = json!({"ts":overview, "filesystems":{"ts":at},"host":{"boot_id":boot}});
            Ok(Sample {
                disk: Some(DiskSample::read(&data, overview)?),
                ..signal(active)
            })
        };
        let mut r = rule();
        r.spec.signal = "disk".into();
        assert!(!r.observe(&disk(true, 1000, 1000, "a")?, 1000));
        assert!(!r.observe(&disk(true, 1060, 1000, "a")?, 1060));
        let mut r: Rule = serde_json::from_slice(&serde_json::to_vec(&r)?)?;
        assert!(!r.observe(&disk(true, 1120, 1000, "a")?, 1120));
        assert!(
            r.since.is_none()
                && r.reason_text().args["second"]["key"] == "server.trigger.no_sample"
        );
        assert!(disk(true, 1181, 1000, "a").is_err());
        assert!(!r.observe(&disk(true, 1180, 1180, "a")?, 1180));
        assert!(!r.observe(&disk(true, 1240, 1240, "a")?, 1240));
        assert!(!r.observe(&disk(true, 1300, 1300, "b")?, 1300));
        let reason = r.reason_text();
        for tag in ["en", "ru", "de"] {
            let language = crate::language::resolve("panel", tag);
            let display = reason.render(language);
            for expected in [Msg("server.trigger.gap"), Msg("server.trigger.waiting")] {
                assert!(
                    display.contains(&expected.presentation().render(language)),
                    "{tag} {display}"
                );
            }
        }
        assert!(!r.observe(&disk(true, 1360, 1299, "b")?, 1360));
        assert!(!r.observe(&disk(true, 1420, 1420, "b")?, 1420));
        let reason = r.reason_text();
        for tag in ["en", "ru", "de"] {
            let language = crate::language::resolve("panel", tag);
            let display = reason.render(language);
            for expected in [Msg("server.trigger.gap"), Msg("server.trigger.waiting")] {
                assert!(
                    display.contains(&expected.presentation().render(language)),
                    "{tag} {display}"
                );
            }
        }
        assert!(!r.observe(&disk(false, 1480, 1480, "b")?, 1480));
        assert!(r.since.is_none());
        assert!(!r.observe(&disk(true, 1540, 1540, "b")?, 1540));
        assert!(!r.observe(&disk(true, 1600, 1600, "b")?, 1600));
        assert!(r.observe(&disk(true, 1660, 1660, "b")?, 1660));
        assert!(r.still_active(&disk(true, 1660, 1660, "b")?));
        assert!(!r.still_active(&disk(true, 1660, 1660, "c")?));
        assert!(!r.observe(&disk(false, 1670, 1660, "b")?, 1670));
        assert!(r.latch.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn disk_rule_restarts_measurement_after_clock_correction_and_keeps_latch() -> Result<()> {
        let (_dir, s, _socket) = super::super::super::jobs::guards::fixture().await?;
        let db = &s.node.db;
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true}},
            "rules":{"local":{"routes":{"load":["mail"]}}}}),
        )
        .await?;
        let mut r = rule();
        r.spec.signal = "disk".into();
        r.spec.service.clear();
        r.spec.action = "notify".into();
        r.spec.dry_run = false;
        let base = now() - 120;
        let reading = |at, active| Sample {
            disk: Some(DiskSample {
                at,
                boot: "same-boot".into(),
            }),
            key: "disk".into(),
            ..signal(active)
        };
        assert!(!r.observe(&reading(base + 3600, false), base + 3600));
        r.save(&s).await?;
        let mut snap = crate::metrics::Snapshot {
            ts: base,
            ..Default::default()
        };
        snap.host.capacity = 100;
        snap.host.boot_id = "same-boot".into();
        snap.usage.disk = Some(95);
        s.node
            .metrics
            .latest
            .send_replace(std::sync::Arc::new(snap));
        evaluate(&s).await?;
        let mut stored = read(&s, r.id).await?;
        assert_eq!(stored.since, Some(base));
        assert_eq!(stored.disk_sample.as_ref().unwrap().at, base);
        assert!(!stored.observe(&reading(base + 60, true), now()));
        assert!(stored.observe(&reading(base + 120, true), now()));
        let fired = stored.last_fired;
        assert!(!stored.observe(&reading(base + 50, false), now()));
        assert_eq!(stored.disk_sample.as_ref().unwrap().at, base + 120);
        assert!(stored.latch.is_some());
        assert!(!stored.observe(&reading(base - 3600, true), base - 3600));
        assert!(stored.latch.is_some());
        assert_eq!(stored.last_fired, fired);
        Ok(())
    }

    #[tokio::test]
    async fn a_saved_test_never_spends_or_resets_the_working_notification_interval() -> Result<()> {
        let (_dir, s, _socket) = super::super::super::jobs::guards::fixture().await?;
        let db = &s.node.db;
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true}},
            "rules":{"local":{"routes":{"load":["mail"]}}}}),
        )
        .await?;
        let owner = rule().author;
        let publish = |used, at| {
            let mut snap = crate::metrics::Snapshot {
                ts: at,
                ..Default::default()
            };
            snap.host.capacity = 100;
            snap.usage.disk = Some(used);
            s.node
                .metrics
                .latest
                .send_replace(std::sync::Arc::new(snap));
        };
        let count = async || {
            db.run(|db| {
                Ok(db.query_row(
                    "SELECT count(*) FROM deliveries WHERE channel='mail'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await
        };
        let mut current = json!({});
        for (i, dry) in [true, false, false].into_iter().enumerate() {
            let ts = now() - 15 + i as i64 * 4;
            let spec = json!({"name":"Disk","signal":"disk","action":"notify","threshold":90,
                "delay":0,"cooldown":60,"dry_run":dry});
            let query =
                |r: &Value| json!({"node":"local","id":r["id"],"generation":r["generation"]});
            publish(50, ts);
            let mut edit = query(&current);
            edit["rule"] = spec;
            let saved = call(&s, owner.clone(), "trigger-save", edit).await?;
            let normal = call(&s, owner.clone(), "trigger-check", query(&saved)).await?;
            assert!(normal["since"].is_null());
            publish(95, ts + 1);
            current = call(&s, owner.clone(), "trigger-check", query(&normal)).await?;
            assert_eq!(count().await?, i64::from(!dry));
            assert_eq!(
                current["labels"]["reason"]["args"]["second"]["key"] == "server.trigger.interval",
                i == 2
            );
            assert_eq!(current["last"]["status"], if dry { "test" } else { "done" });
        }
        Ok(())
    }

    #[test]
    fn only_a_continuous_signal_with_recovery_can_fire_again() -> Result<()> {
        let mut r = rule();
        let down = signal(true);
        assert!(!r.observe(&down, 1000));
        assert!(!r.observe(&down, 1060));
        assert!(r.observe(&down, 1120));
        let stored = serde_json::to_string(&r)?;
        let mut next: Rule = serde_json::from_str(&stored)?;
        for ts in [1180, 1240, 1600, 1720, 1860] {
            assert!(!next.observe(&down, ts));
        }
        assert!(!next.observe(&signal(false), 1880));
        assert!(!next.observe(&down, 1900));
        assert!(next.observe(&down, 2020));
        assert!(!next.observe(&signal(false), 2080));
        assert!(!next.observe(&down, 2140));
        assert!(!next.observe(&down, 2260));
        assert!(next.reason_text().args["second"]["key"] == "server.trigger.interval");
        Ok(())
    }
    #[test]
    fn lost_telemetry_never_counts_as_sustained_downtime_or_recovery() {
        let mut r = rule();
        let down = signal(true);
        assert!(!r.observe(&down, 1000));
        assert!(!r.observe(&down, 1300));
        assert!(!r.observe(&down, 1200));
        assert!(r.observe(&down, 1320));
        assert!(!r.observe(&down, 2500));
        assert!(!r.observe(&down, 2620));
    }
}
