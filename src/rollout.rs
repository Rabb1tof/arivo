//! Persistent, sequential upgrades. A hub restart resumes by checking the
//! observed version. Ambiguous results never trigger a blind second update.
use crate::{
    broker::Task,
    fleet::Fleet,
    language::{Labels, Msg, Text},
    node::Node,
    now,
    store::{Store, UpdatePage},
    update::{Op, Track, preview},
    util::{field, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;
#[derive(Clone, Serialize, Deserialize)]
struct Step {
    id: String,
    name: String,
    state: String,
    since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    legacy_queued: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    legacy_pending: bool,
    message: String,
    #[serde(default)]
    labels: Labels,
}

fn last_message(last: &Value) -> Option<Text> {
    let message = last["message"].as_str().filter(|s| !s.is_empty())?;
    Some(Text::from_server(&last["labels"]["message"]).unwrap_or_else(|| Text::original(message)))
}

async fn audit(db: &Store, message: impl Into<Text>) -> Result<()> {
    let write = Store::announcement_writer(UpdatePage::Panel, None, &message.into());
    db.run(move |conn| write(conn)).await
}

impl Step {
    fn describe(&mut self, message: impl Into<Text>) {
        self.message = self.labels.set("message", message);
    }

    fn detail(&self) -> Text {
        self.labels.read("message", &self.message)
    }

    async fn record(&self, db: &Store) -> Result<()> {
        audit(
            db,
            Text {
                key: "server.rollout.node",
                args: json!({"name":self.name,"detail":self.detail()}),
            },
        )
        .await
    }

    fn outcome(&self, status: &Value, version: &str) -> Option<(&'static str, Text)> {
        let last = &status["last"];
        let state = last["state"].as_str()?;
        if let Some(id) = self.request_id {
            // Before the acknowledgement is saved, a legacy failure could
            // belong to an older attempt. Only the exact installed target
            // and an untagged success can establish completion in this gap.
            let legacy = last.get("request_id").is_none()
                && (self.legacy_queued || (self.legacy_pending && state == "done"));
            if last["request_id"] != json!(id) && !legacy {
                return None;
            }
        } else if state != "done" && last["time"].as_i64().unwrap_or(0) < self.since {
            // A plan already in progress during an upgrade has no saved ID or ack.
            return None;
        }
        match state {
            "done" if status["current"] == version => {
                Some(("done", Msg("server.rollout.online").into()))
            }
            "reverted" | "rolled_back" => Some(("reverted", Msg("server.rollout.reverted").into())),
            "failed" => Some((
                "failed",
                last_message(last).unwrap_or_else(|| Msg("server.rollout.stopped").into()),
            )),
            _ => None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    #[serde(default)]
    id: Uuid,
    #[serde(default)]
    generation: u64,
    version: String,
    #[serde(default)]
    track: Track,
    steps: Vec<Step>,
}
#[derive(Clone)]
pub struct Rollout {
    node: Node,
    fleet: Fleet,
    gate: Arc<Mutex<()>>,
    wake: Arc<tokio::sync::Notify>,
}
fn eligible(version: &str, target: &semver::Version) -> bool {
    semver::Version::parse(version).is_ok_and(|v| v.cmp_precedence(target).is_lt())
}
const NEEDS_INSTALLER: &str = "server.rollout.needs_installer";
const DIFFERENT_PIN: &str = "server.rollout.different_pin";
const CHECK_AGENT: &str = "server.rollout.check_agent";
const SETUP_AGENT: &str = "server.rollout.setup_agent";
const PRIVATE_AGENT: &str = "server.rollout.private_agent";

fn block(row: &mut Value, reason: &'static str) {
    row["track_unsupported"] = json!(true);
    row["track_reason"] = json!(Msg(reason));
    row["track_reason_key"] = json!(reason);
    row["update_available"] = json!(false);
}

fn refusal(row: &Value) -> Msg {
    row["track_reason_key"]
        .as_str()
        .filter(|key| key.starts_with("server.rollout."))
        .and_then(Msg::known)
        .unwrap_or(Msg(CHECK_AGENT))
}

fn pinned_preview(status: &Value, track: Track, version: &str) -> bool {
    track == Track::Installed
        && status["official"] == true
        && status["pinned"] == true
        && preview(version)
}

fn source_issue(remote: &Value, track: Track, version: &str) -> Option<&'static str> {
    if remote["configured"] == false {
        return Some(SETUP_AGENT);
    }
    if track == Track::Prerelease {
        if remote["prerelease_supported"] == false {
            return Some(PRIVATE_AGENT);
        }
        // Older status responses may have only the official-channel marker.
        return (remote["configured"] != true
            || (remote["prerelease_supported"] != true && remote["official"] != true))
            .then_some(CHECK_AGENT);
    }
    if remote["configured"] != true || !remote["official"].is_boolean() {
        return Some(CHECK_AGENT);
    }
    // A private mirror may serve the exact reviewed version. Let the usual
    // signature, architecture and expected-version checks decide at apply.
    if remote["official"] == false {
        return None;
    }
    // 0.11.0 and 0.11.1 report the pin flag, but not the tag. A cached check
    // of the installer channel is evidence only when the agent is pinned too.
    let matched = match remote["pinned_version"].as_str() {
        Some(pin) => pin == version,
        None => remote["checked_track"] == "installed" && remote["available"] == version,
    };
    (remote["pinned"] != true || !matched).then_some(DIFFERENT_PIN)
}

impl Plan {
    fn active(&self) -> bool {
        self.steps
            .iter()
            .find(|step| step.state != "done")
            .is_some_and(|s| matches!(s.state.as_str(), "waiting" | "applying"))
    }
}
fn order(nodes: &[Value], ids: &[String], version: &str) -> Result<Plan> {
    let target = semver::Version::parse(version)?;
    ensure!(
        ids.iter().all(|id| nodes.iter().any(|n| n["id"] == *id)),
        crate::language::Msg("server.automation.not_listed")
    );
    let mut steps = vec![];
    for v in nodes {
        let id = text(v, "id")?;
        let older = eligible(field(v, "version"), &target);
        let selected = ids.iter().any(|key| key == id);
        if id == "local" && older {
            ensure!(selected, crate::language::Msg("server.automation.panel"))
        }
        if !selected {
            continue;
        }
        ensure!(
            v["online"] == true && v["updates"] == true,
            crate::language::Msg("server.automation.agent_update")
        );
        if !older {
            continue;
        }
        let name = if id == "local" {
            "Arivo".to_string()
        } else {
            text(v, "name")?.to_owned()
        };
        steps.push(Step {
            id: id.into(),
            name,
            state: "waiting".into(),
            since: 0,
            request_id: None,
            legacy_queued: false,
            legacy_pending: false,
            message: String::new(),
            labels: Labels::default(),
        });
    }
    ensure!(
        !steps.is_empty(),
        crate::language::Msg("server.automation.no_updates")
    );
    steps.sort_by_key(|s| s.id != "local");
    Ok(Plan {
        id: Uuid::new_v4(),
        generation: 1,
        version: version.into(),
        track: Track::Installed,
        steps,
    })
}
impl Rollout {
    pub fn new(node: Node, fleet: Fleet) -> Self {
        Self {
            node,
            fleet,
            gate: Default::default(),
            wake: Default::default(),
        }
    }
    pub(crate) async fn status(&self) -> Result<Value> {
        if self.node.broker.enabled() {
            self.node
                .broker
                .run(Task::Update {
                    action: Op::Status,
                    track: Track::Installed,
                    expected: None,
                    request_id: None,
                })
                .await
        } else {
            Ok(json!({"current":env!("CARGO_PKG_VERSION"),"configured":false}))
        }
    }
    async fn agent_issue(
        &self,
        node: &Value,
        track: Track,
        pinned: bool,
        version: &str,
    ) -> Option<&'static str> {
        let limits = &node["snapshot"]["privileges"];
        if limits["enabled"].is_array()
            && !crate::local_policy::allowed(limits, crate::local_policy::Feature::Updates)
        {
            return Some("server.rollout.denied");
        }
        if node["local"] == true
            || node["online"] != true
            || node["control"] != true
            || node["updates"] != true
        {
            return None;
        }
        if (track != Track::Installed || pinned)
            && !Fleet::at_least(field(node, "version"), (0, 11, 0))
        {
            return Some(NEEDS_INSTALLER);
        }
        if !pinned && track != Track::Prerelease {
            return None;
        }
        // Never run a remote release check or expose its URL on a status read.
        // Each candidate is queried concurrently, within one short UI deadline.
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.request(field(node, "id"), "update-status", json!({})),
        )
        .await;
        match result {
            Ok(Ok(remote)) => source_issue(&remote, track, version),
            _ => Some(CHECK_AGENT),
        }
    }

    pub async fn call(&self, op: &str, data: Value) -> Result<Value> {
        let _guard = self.gate.lock().await;
        let db = &self.node.db;
        let mut plan: Option<Plan> = db.load("rollout").await?;
        if let Some(old) = &mut plan
            && old.id.is_nil()
        {
            old.id = Uuid::new_v4();
            db.save("rollout", old).await?;
        }
        let mut track: Track = db.load("release-track").await?.unwrap_or_default();
        if op == "release-track" {
            ensure!(
                plan.as_ref().is_none_or(|p| !p.active()),
                crate::language::Msg("server.automation.finish_update")
            );
            let requested: Track = serde_json::from_value(data["track"].clone())
                .map_err(|e| crate::language::Msg("server.automation.select_channel").because(e))?;
            let current = self.status().await?;
            ensure!(
                current["configured"] == true,
                crate::language::Msg("server.automation.track")
            );
            ensure!(
                match requested {
                    Track::Stable => current["official"] == true,
                    Track::Prerelease => current["prerelease_supported"] == true,
                    Track::Installed => true,
                },
                crate::language::Msg("server.automation.track_unavailable")
            );
            if requested != track {
                db.save("release-track", &requested).await?;
                track = requested;
                let message = match track {
                    Track::Stable => Msg("server.rollout.stable"),
                    Track::Installed => Msg("server.rollout.installed"),
                    Track::Prerelease => Msg("server.rollout.prerelease"),
                };
                audit(db, message).await?;
            }
        }
        if op == "check-release" {
            self.node
                .broker
                .run(Task::Update {
                    action: Op::Check,
                    track,
                    expected: None,
                    request_id: None,
                })
                .await?;
        }
        let mut status = self.status().await?;
        crate::update::annotate(&mut status, track);
        status["history"] = crate::update::history().clone();
        if let Some(message) = last_message(&status["last"]) {
            status["last"]["message"] = json!(message.to_string());
            status["last"]["labels"] = json!({"message":message});
        }
        if let Some(reason) = status["rollback_reason_key"]
            .as_str()
            .filter(|s| s.starts_with("server.installer."))
            .and_then(crate::language::Msg::known)
        {
            status["rollback_reason"] = json!(reason);
        }
        let mut nodes = self.fleet.nodes(&self.node).await?;
        let rows = nodes
            .as_array_mut()
            .ok_or(crate::language::Msg("server.automation.nodes"))?;
        if let Some(local) = rows.iter().find(|r| r["local"] == true) {
            let limits = &local["snapshot"]["privileges"];
            if status["rollback"] == true
                && limits["enabled"].is_array()
                && !crate::local_policy::allowed(limits, crate::local_policy::Feature::Rollback)
            {
                status["rollback"] = json!(false);
                let reason = crate::language::Msg("server.installer.disabled");
                status["rollback_reason"] = json!(reason);
                status["rollback_reason_key"] = json!(reason.0);
            }
        }
        let available = field(&status, "available");
        let target = semver::Version::parse(available).ok();
        let pinned = pinned_preview(&status, track, available);
        for row in rows.iter_mut() {
            row["update_available"] = json!(
                target
                    .as_ref()
                    .is_some_and(|v| eligible(field(row, "version"), v))
            );
        }
        // One slow or disconnected agent must not block other agents in series.
        let checks = futures_util::future::join_all(
            rows.iter()
                .enumerate()
                .filter(|(_, r)| r["update_available"] == true)
                .map(|(index, row)| async move {
                    (index, self.agent_issue(row, track, pinned, available).await)
                }),
        )
        .await;
        for (index, reason) in checks {
            if let Some(reason) = reason {
                block(&mut rows[index], reason);
            }
        }
        if rows
            .iter()
            .any(|r| r["local"] == true && r["track_unsupported"] == true)
        {
            for row in rows.iter_mut().filter(|r| r["update_available"] == true) {
                block(row, "server.rollout.enable_panel");
            }
        }
        if op == "start-release" {
            ensure!(
                plan.as_ref().is_none_or(|p| !p.active()),
                crate::language::Msg("server.automation.updating")
            );
            let ids = serde_json::from_value::<Vec<String>>(data["ids"].clone())?;
            let version = text(&data, "version")?;
            ensure!(
                field(&status, "available") == version,
                crate::language::Msg("server.automation.version_list")
            );
            ensure!(
                data.get("track")
                    .is_none_or(|_| Track::parse(&data).ok() == Some(track)),
                crate::language::Msg("server.automation.track_changed")
            );
            ensure!(
                !preview(version) || data["accept_prerelease"] == true,
                crate::language::Msg("server.ops.prerelease")
            );
            if let Some(blocked) = rows
                .iter()
                .find(|r| r["track_unsupported"] == true && ids.iter().any(|id| r["id"] == *id))
            {
                bail!(refusal(blocked))
            }
            let mut selected = order(nodes.as_array().unwrap(), &ids, version)?;
            selected.track = track;
            plan = Some(selected);
            db.save("rollout", &plan).await?;
            self.wake.notify_one();
        }
        if op == "retry-release" {
            let p = plan
                .as_mut()
                .ok_or(crate::language::Msg("server.automation.no_job"))?;
            ensure!(
                p.track == track,
                crate::language::Msg("server.automation.track_plan")
            );
            ensure!(
                !preview(&p.version) || data["accept_prerelease"] == true,
                crate::language::Msg("server.automation.prerelease_retry")
            );
            let (index, step) = p
                .steps
                .iter_mut()
                .enumerate()
                .find(|(_, s)| matches!(s.state.as_str(), "failed" | "reverted" | "unknown"))
                .ok_or(crate::language::Msg("server.automation.no_retry"))?;
            ensure!(
                data["plan_id"] == json!(p.id)
                    && data["generation"].as_u64() == Some(p.generation)
                    && data["step"].as_u64() == Some(index as u64)
                    && data["server"] == step.id
                    && data["version"] == p.version
                    && data["track"] == json!(p.track),
                crate::language::Msg("server.automation.step_changed")
            );
            let device = nodes
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["id"] == step.id)
                .ok_or(crate::language::Msg("server.automation.removed"))?;
            ensure!(
                device["online"] == true,
                crate::language::Msg("server.automation.no_connection")
            );
            if device["version"] != p.version && device["track_unsupported"] == true {
                bail!(refusal(device))
            }
            step.state = if device["version"] == p.version {
                "done"
            } else {
                "waiting"
            }
            .into();
            step.message.clear();
            step.labels = Labels::default();
            step.request_id = None;
            step.legacy_queued = false;
            step.legacy_pending = false;
            p.generation = p
                .generation
                .checked_add(1)
                .ok_or(crate::language::Msg("server.automation.create_plan"))?;
            db.save("rollout", &plan).await?;
            self.wake.notify_one();
        }
        // Change only the response after all admission checks and any writes.
        if let Some(p) = &mut plan {
            for step in &mut p.steps {
                if !step.message.is_empty() {
                    let detail = step.detail();
                    step.labels.set("message", detail.clone());
                    step.message = detail.to_string();
                }
            }
        }
        Ok(
            json!({"release":status,"nodes":nodes,"plan":plan,"checks":db.load::<bool>("check-updates").await?.unwrap_or(true)}),
        )
    }
    async fn request(&self, id: &str, op: &str, payload: Value) -> Result<Value> {
        if id == "local" {
            self.node.call(op, payload).await
        } else {
            self.fleet.call(id, op, &payload).await
        }
    }
    pub(crate) async fn tick(&self) -> Result<bool> {
        let _guard = self.gate.lock().await;
        let db = &self.node.db;
        let Some(mut p) = db.load::<Plan>("rollout").await? else {
            return Ok(false);
        };
        let Some(index) = p.steps.iter().position(|s| s.state != "done") else {
            return Ok(false);
        };
        let step = p.steps[index].clone();
        match step.state.as_str() {
            "waiting" => {
                // Older panels may already have queued an installer pin.
                if step.id != "local" && preview(&p.version) {
                    let pinned = p.track == Track::Installed
                        && pinned_preview(&self.status().await?, p.track, &p.version);
                    let nodes = self.fleet.nodes(&self.node).await?;
                    if let Some(row) = nodes
                        .as_array()
                        .and_then(|list| list.iter().find(|row| row["id"] == step.id))
                        && eligible(field(row, "version"), &semver::Version::parse(&p.version)?)
                        && let Some(reason) =
                            self.agent_issue(row, p.track, pinned, &p.version).await
                    {
                        p.steps[index].state = "failed".into();
                        p.steps[index].describe(Msg(reason));
                        db.save("rollout", &p).await?;
                        p.steps[index].record(db).await?;
                        return Ok(false);
                    }
                }
                let id = Uuid::new_v4();
                let target = &mut p.steps[index];
                target.state = "applying".into();
                target.since = now();
                target.request_id = Some(id);
                let version = semver::Version::parse(&p.version)?;
                target.legacy_pending = step.id != "local"
                    && self
                        .fleet
                        .connected_version(&step.id)
                        .await
                        .is_some_and(|v| {
                            v.cmp_precedence(&semver::Version::new(0, 3, 2)).is_lt()
                                && v.cmp_precedence(&version).is_lt()
                        });
                db.save("rollout", &p).await?;
                let response = self
                    .request(
                        &step.id,
                        "system-update",
                        json!({"action":"apply","version":p.version,"request_id":id,"track":p.track,"accept_prerelease":preview(&p.version)}),
                    )
                    .await;
                let target = &mut p.steps[index];
                match response {
                    Ok(ack) => {
                        target.legacy_pending = false;
                        target.legacy_queued =
                            ack["state"] == "queued" && ack.get("request_id").is_none();
                    }
                    Err(e) if e.is::<crate::broker::MissingMutationReply>() => {
                        // Keep the durable applying claim, including the legacy
                        // acknowledgement gap. The next tick reads status only.
                        target.describe(Msg("server.rollout.unconfirmed"));
                    }
                    Err(e) => {
                        target.legacy_pending = false;
                        target.state = "failed".into();
                        target.describe(crate::problem::short_detail(&e, 1024));
                    }
                }
            }
            "applying" => {
                let status = self
                    .request(&step.id, "update-status", json!({}))
                    .await
                    .ok();
                let (state, detail) =
                    match status.as_ref().and_then(|s| step.outcome(s, &p.version)) {
                        Some(outcome) => outcome,
                        _ if now() - step.since > 300 => {
                            ("unknown", Msg("server.rollout.unknown").into())
                        }
                        _ => return Ok(true),
                    };
                p.steps[index].state = state.into();
                p.steps[index].describe(detail);
                // A failed journal write cannot undo an external update or
                // leave an already confirmed step waiting indefinitely.
                if p.steps[index].record(db).await.is_err() {
                    let detail = p.steps[index].detail();
                    p.steps[index].describe(Text {
                        key: "server.rollout.audit_failed",
                        args: json!({"detail":detail}),
                    });
                }
            }
            _ => return Ok(false),
        }
        db.save("rollout", &p).await?;
        Ok(true)
    }
    pub async fn run(self) {
        loop {
            match self.tick().await {
                Ok(false) => self.wake.notified().await,
                Ok(true) => tokio::time::sleep(std::time::Duration::from_secs(5)).await,
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(30)).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lost_apply_or_audit_uses_only_status_for_the_same_attempt() -> Result<()> {
        use crate::broker::{read_packet, write_packet};
        use tokio::net::UnixListener;
        for fault in ["refused", "disconnect", "uncertain", "audit", "timeout"] {
            let home = tempfile::tempdir()?;
            let path = home.path().join("test.sock");
            let server = UnixListener::bind(&path)?;
            let db = crate::store::Store::open(std::path::Path::new(":memory:"))?;
            let node = Node::new(db.clone(), home.path().into(), Some(path));
            let fleet = Fleet::new(db.clone());
            let nodes = fleet.nodes(&node).await?;
            let version = "99.0.0";
            let plan = order(nodes.as_array().unwrap(), &["local".into()], version)?;
            db.save("rollout", &plan).await?;
            if fault == "audit" {
                db.run(|db| {
                    db.execute_batch(
                        "CREATE TEMP TRIGGER reject_update BEFORE INSERT ON events
                        WHEN NEW.kind='update' BEGIN SELECT RAISE(FAIL,'audit unavailable'); END;",
                    )?;
                    Ok(())
                })
                .await?;
            }
            let driver = Rollout::new(node, fleet);
            let launch = async {
                let (mut client, _) = server.accept().await?;
                let request: Value = serde_json::from_slice(&read_packet(&mut client).await?)?;
                assert_eq!(request["action"], "apply");
                let id = Uuid::parse_str(text(&request, "request_id")?)?;
                let reply = match fault {
                    "refused" => json!({"error":"denied"}),
                    "disconnect" | "timeout" => return Ok::<_, anyhow::Error>(id),
                    "uncertain" => json!({"error":"no acknowledgement","unknown":true}),
                    _ => json!({"data":{"state":"queued","request_id":id}}),
                };
                write_packet(&mut client, &serde_json::to_vec(&reply)?).await?;
                Ok(id)
            };
            let (_, id) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                tokio::try_join!(driver.tick(), launch)
            })
            .await??;
            let mut active = db.load::<Plan>("rollout").await?.unwrap();
            assert_eq!(active.steps[0].request_id, Some(id));
            if fault == "refused" {
                assert_eq!(active.steps[0].state, "failed");
                assert!(!driver.tick().await?);
                continue;
            }
            assert_eq!(active.steps[0].state, "applying");
            for attempt in [Uuid::new_v4(), id] {
                if fault == "timeout" && attempt == id {
                    active.steps[0].since = now() - 301;
                    db.save("rollout", &active).await?;
                }
                let status = async {
                    let (mut client, _) = server.accept().await?;
                    let req: Value = serde_json::from_slice(&read_packet(&mut client).await?)?;
                    assert_eq!(req["action"], "status");
                    let last = json!({"state":if fault=="timeout" {"queued"} else {"done"},"request_id":attempt});
                    let reply = json!({"data":{"current":version,"last":last}});
                    write_packet(&mut client, &serde_json::to_vec(&reply)?).await
                };
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    tokio::try_join!(driver.tick(), status)
                })
                .await??;
                let step = db.load::<Plan>("rollout").await?.unwrap().steps.remove(0);
                let expected = if attempt != id {
                    "applying"
                } else if fault == "timeout" {
                    "unknown"
                } else {
                    "done"
                };
                assert_eq!(step.state, expected, "{fault}");
                assert_eq!(step.request_id, Some(id));
            }
            assert!(!driver.tick().await?);
        }
        Ok(())
    }

    #[test]
    fn interrupted_legacy_dispatch_only_accepts_untagged_success_on_the_target() -> Result<()> {
        let target = "0.3.2";
        let id = Uuid::new_v4();
        let mut state = json!({
            "id": "edge", "name": "Old agent", "state":"applying",
            "since":100, "message":"", "request_id":id, "legacy_pending":true
        });
        let step: Step = serde_json::from_value(state.clone())?;
        let mut status = json!({"current":target,"last":{"time":30,"state":"done"}});
        assert_eq!(step.outcome(&status, target).unwrap().0, "done");
        for result in ["failed", "reverted", "rolled_back", "queued"] {
            status["last"]["state"] = json!(result);
            assert!(step.outcome(&status, target).is_none());
        }
        status["last"]["state"] = json!("done");
        status["current"] = json!("0.3.1");
        assert!(step.outcome(&status, target).is_none());
        status["current"] = json!(target);
        status["last"]["request_id"] = json!(Uuid::new_v4());
        assert!(step.outcome(&status, target).is_none());
        state["legacy_pending"] = json!(false);
        let current: Step = serde_json::from_value(state)?;
        status["last"] = json!({"state":"done"});
        assert!(current.outcome(&status, target).is_none());
        Ok(())
    }

    #[test]
    fn results_belong_to_an_attempt_regardless_of_agent_clock() -> Result<()> {
        let legacy = json!({"id":"edge","name":"Edge","state":"applying","since":100,"message":""});
        let mut step: Step = serde_json::from_value(legacy)?;
        let mut status =
            json!({"current":"2.0.0","last":{"time":85,"state":"failed","message":"disk full"}});
        assert!(step.outcome(&status, "2.0.0").is_none());
        status["last"]["time"] = json!(101);
        let (state, detail) = step.outcome(&status, "2.0.0").unwrap();
        assert_eq!(state, "failed");
        assert_eq!(detail.key, "server.detail.original");
        assert_eq!(detail.args["text"], "disk full");
        let id = Uuid::new_v4();
        step.request_id = Some(id);
        assert!(step.outcome(&status, "2.0.0").is_none());
        status["last"]["time"] = json!(85);
        step.legacy_queued = true;
        let (state, detail) = step.outcome(&status, "2.0.0").unwrap();
        assert_eq!(state, "failed");
        assert_eq!(detail.key, "server.detail.original");
        assert_eq!(detail.args["text"], "disk full");
        step.legacy_queued = false;
        let step: Step = serde_json::from_value(serde_json::to_value(step)?)?;
        for (state, result) in [
            ("failed", "failed"),
            ("reverted", "reverted"),
            ("rolled_back", "reverted"),
            ("done", "done"),
        ] {
            for time in [85, 115] {
                status["last"] = json!({"state":state,"time":time,"request_id":Uuid::new_v4()});
                assert!(step.outcome(&status, "2.0.0").is_none());
                status["last"]["request_id"] = json!(id);
                assert_eq!(step.outcome(&status, "2.0.0").unwrap().0, result);
            }
        }
        assert!(step.outcome(&status, "3.0.0").is_none());
        Ok(())
    }
    #[test]
    fn release_precedence_matches_the_installer_for_prereleases_and_build_metadata() -> Result<()> {
        let v = semver::Version::parse("1.2.3")?;
        assert!(eligible("1.2.3-rc.2", &v));
        assert!(eligible("1.2.2+local", &v));
        assert!(!eligible("1.2.3+ci.12", &v));
        assert!(!eligible("invalid", &v));
        assert!(!eligible("1.3.0", &v));
        Ok(())
    }
    #[test]
    fn installer_filters_only_official_prerelease_pins() {
        let v = "0.16.0-rc.1";
        let pinned = json!({"configured":true,"official":true,"pinned":true});
        assert!(pinned_preview(&pinned, Track::Installed, v));
        assert!(!pinned_preview(&pinned, Track::Installed, "0.16.0"));
        assert!(!pinned_preview(&pinned, Track::Prerelease, v));
        assert!(!pinned_preview(
            &json!({"official":false,"pinned":true}),
            Track::Installed,
            v
        ));
        assert!(!pinned_preview(
            &json!({"official":true,"pinned":false}),
            Track::Installed,
            v
        ));
        assert_eq!(
            source_issue(&pinned, Track::Installed, v),
            Some(DIFFERENT_PIN)
        );
        assert_eq!(
            source_issue(
                &json!({"configured":true,"official":false}),
                Track::Installed,
                v
            ),
            None
        );
        assert_eq!(
            source_issue(&json!({"configured":false}), Track::Installed, v),
            Some(SETUP_AGENT)
        );
        assert_eq!(
            source_issue(&json!({}), Track::Installed, v),
            Some(CHECK_AGENT)
        );
        let mut agent = pinned;
        agent["available"] = json!(v);
        agent["checked_track"] = json!("prerelease");
        assert_eq!(
            source_issue(&agent, Track::Installed, v),
            Some(DIFFERENT_PIN)
        );
        agent["checked_track"] = json!("installed");
        assert_eq!(source_issue(&agent, Track::Installed, v), None);
        agent["pinned_version"] = json!("0.11.0-rc.1");
        assert_eq!(
            source_issue(&agent, Track::Installed, v),
            Some(DIFFERENT_PIN)
        );
        agent["pinned_version"] = json!(v);
        assert_eq!(source_issue(&agent, Track::Installed, v), None);
        agent["pinned"] = json!(false);
        assert_eq!(
            source_issue(&agent, Track::Installed, v),
            Some(DIFFERENT_PIN)
        );
        assert_eq!(source_issue(&agent, Track::Prerelease, v), None);
        agent["official"] = json!(false);
        assert_eq!(
            source_issue(&agent, Track::Prerelease, v),
            Some(CHECK_AGENT)
        );
        agent["prerelease_supported"] = json!(false);
        assert_eq!(
            source_issue(&agent, Track::Prerelease, v),
            Some(PRIVATE_AGENT)
        );
        agent["prerelease_supported"] = json!(true);
        assert_eq!(source_issue(&agent, Track::Prerelease, v), None);
    }

    #[tokio::test]
    async fn legacy_agents_require_the_installer_for_preview_pins_but_keep_their_own_stable_and_private_source()
    -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = crate::store::Store::open(&tmp.path().join("db"))?;
        let hub = Node::new(db.clone(), tmp.path().into(), None);
        let rollout = Rollout::new(hub, Fleet::new(db));
        let mut agent = json!({"id":"edge","online":true,"control":true,"updates":true,"version":"0.10.0-rc.1"});
        let preview = "0.16.0-rc.1";
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Installed, true, preview)
                .await,
            Some(NEEDS_INSTALLER)
        );
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Installed, false, "0.16.0")
                .await,
            None
        );
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Installed, false, preview)
                .await,
            None
        );
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Prerelease, false, preview)
                .await,
            Some(NEEDS_INSTALLER)
        );
        agent["version"] = json!("0.11.0-rc.1");
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Prerelease, false, preview)
                .await,
            Some(CHECK_AGENT)
        );
        for key in ["control", "updates", "online"] {
            agent[key] = json!(false);
            assert_eq!(
                rollout
                    .agent_issue(&agent, Track::Prerelease, false, preview)
                    .await,
                None
            );
            agent[key] = json!(true);
        }
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Installed, true, preview)
                .await,
            Some(CHECK_AGENT)
        );
        agent["local"] = json!(true);
        assert_eq!(
            rollout
                .agent_issue(&agent, Track::Installed, true, preview)
                .await,
            None
        );
        Ok(())
    }

    #[test]
    fn hub_precedes_agents_and_observers_cannot_be_upgraded() {
        let mut nodes = vec![
            json!({"id":"edge","name":"edge","version":"0.1.0","online":true,"updates":true}),
            json!({"id":"local","version":"0.1.0","online":true,"updates":true}),
        ];
        assert!(order(&nodes, &["edge".into()], "0.2.0").is_err());
        let keys = ["edge".into(), "local".into()];
        assert!(order(&nodes, &["local".into(), "missing".into()], "0.2.0").is_err());
        let mut p = order(&nodes, &keys, "0.2.0").unwrap();
        assert!(p.active());
        p.steps[0].state = "done".into();
        assert!(p.active());
        p.steps[1].state = "reverted".into();
        assert!(!p.active());
        assert_eq!(p.steps[0].id, "local");
        nodes[0]["updates"] = json!(false);
        assert!(order(&nodes, &keys, "0.2.0").is_err());
        nodes[0]["updates"] = json!(true);
        nodes[1]["version"] = json!("0.2.0");
        assert_eq!(order(&nodes, &keys, "0.2.0").unwrap().steps.len(), 1);
    }
}
