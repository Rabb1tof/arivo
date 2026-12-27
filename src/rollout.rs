//! Persistent, sequential upgrades. A hub restart resumes by checking the
//! observed version. Ambiguous results never trigger a blind second update.
use crate::{
    broker::Task,
    fleet::Fleet,
    node::Node,
    now,
    update::{Op, Track, preview},
    util::{field, text},
};
use anyhow::{Context, Result, ensure};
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
}
impl Step {
    fn outcome<'a>(&self, status: &'a Value, version: &str) -> Option<(&'static str, &'a str)> {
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
            "done" if status["current"] == version => Some(("done", "Служба в сети")),
            "reverted" | "rolled_back" => Some(("reverted", "Выполнен откат")),
            "failed" => Some((
                "failed",
                last["message"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Обновление остановлено"),
            )),
            _ => None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Plan {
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
        "Узел отсутствует в списке"
    );
    let mut steps = vec![];
    for v in nodes {
        let id = text(v, "id")?;
        let older = eligible(field(v, "version"), &target);
        let selected = ids.iter().any(|key| key == id);
        if id == "local" && older {
            ensure!(selected, "Сначала обновите панель")
        }
        if !selected {
            continue;
        }
        ensure!(
            v["online"] == true && v["updates"] == true,
            "Узел недоступен или обновление не разрешено"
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
        });
    }
    ensure!(!steps.is_empty(), "Нет доступных обновлений");
    steps.sort_by_key(|s| s.id != "local");
    Ok(Plan {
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
    async fn status(&self) -> Result<Value> {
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
    pub async fn call(&self, op: &str, data: Value) -> Result<Value> {
        let _guard = self.gate.lock().await;
        let db = &self.node.db;
        let mut plan: Option<Plan> = db.load("rollout").await?;
        let mut track: Track = db.load("release-track").await?.unwrap_or_default();
        if op == "release-track" {
            ensure!(
                plan.as_ref().is_none_or(|p| !p.active()),
                "Дождитесь окончания обновления"
            );
            let requested: Track = serde_json::from_value(data["track"].clone())
                .context("Выберите канал обновлений")?;
            let current = self.status().await?;
            ensure!(current["configured"] == true, "Канал установки не настроен");
            ensure!(
                match requested {
                    Track::Stable => current["official"] == true,
                    Track::Prerelease => current["prerelease_supported"] == true,
                    Track::Installed => true,
                },
                "Канал недоступен для этой установки"
            );
            if requested != track {
                db.save("release-track", &requested).await?;
                track = requested;
                let label = match track {
                    Track::Stable => "Стабильные выпуски",
                    Track::Installed => "Канал установщика",
                    Track::Prerelease => "Предрелизы",
                };
                db.audit("update", format!("Канал обновлений Arivo · {label}"))
                    .await?;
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
        status["history"] = json!(crate::update::history(include_str!("../CHANGELOG.md")));
        let mut nodes = self.fleet.nodes(&self.node).await?;
        let target = semver::Version::parse(field(&status, "available")).ok();
        for row in nodes.as_array_mut().context("Нет списка узлов")? {
            let needs_new_agent = row["local"] != true
                && track != Track::Installed
                && !crate::fleet::Fleet::at_least(field(row, "version"), (0, 11, 0));
            if needs_new_agent {
                row["track_unsupported"] = json!(true);
            }
            row["update_available"] = json!(
                target
                    .as_ref()
                    .is_some_and(|v| eligible(field(row, "version"), v))
            );
        }
        if op == "start-release" {
            ensure!(
                plan.as_ref().is_none_or(|p| !p.active()),
                "Обновление в процессе"
            );
            let ids = serde_json::from_value::<Vec<String>>(data["ids"].clone())?;
            let version = text(&data, "version")?;
            ensure!(
                field(&status, "available") == version,
                "Версия изменилась. Обновите список"
            );
            ensure!(
                data.get("track")
                    .is_none_or(|_| Track::parse(&data).ok() == Some(track)),
                "Канал изменился. Проверьте релиз заново"
            );
            ensure!(
                !preview(version) || data["accept_prerelease"] == true,
                "Подтвердите установку предрелиза"
            );
            ensure!(
                !nodes.as_array().unwrap().iter().any(
                    |r| r["track_unsupported"] == true && ids.iter().any(|key| r["id"] == *key)
                ),
                "Обновите старый агент до 0.11.0 через подписанный установщик"
            );
            let mut selected = order(nodes.as_array().unwrap(), &ids, version)?;
            selected.track = track;
            plan = Some(selected);
            db.save("rollout", &plan).await?;
            self.wake.notify_one();
        }
        if op == "retry-release" {
            let p = plan.as_mut().context("Нет задания")?;
            ensure!(p.track == track, "Канал изменился. Сформируйте новый план");
            ensure!(
                !preview(&p.version) || data["accept_prerelease"] == true,
                "Подтвердите повтор установки предрелиза"
            );
            let step = p
                .steps
                .iter_mut()
                .find(|s| matches!(s.state.as_str(), "failed" | "reverted" | "unknown"))
                .context("Нечего повторять")?;
            let device = nodes
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["id"] == step.id)
                .context("Узел удалён")?;
            ensure!(device["online"] == true, "Нет связи с сервером");
            step.state = if device["version"] == p.version {
                "done"
            } else {
                "waiting"
            }
            .into();
            step.message.clear();
            step.request_id = None;
            step.legacy_queued = false;
            step.legacy_pending = false;
            db.save("rollout", &plan).await?;
            self.wake.notify_one();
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
                target.legacy_pending = false;
                match response {
                    Ok(ack) => {
                        target.legacy_queued =
                            ack["state"] == "queued" && ack.get("request_id").is_none();
                    }
                    Err(e) => {
                        target.state = "failed".into();
                        target.message = e.to_string();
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
                        _ if now() - step.since > 300 => ("unknown", "Проверьте состояние узла"),
                        _ => return Ok(true),
                    };
                p.steps[index].state = state.into();
                p.steps[index].message = detail.into();
                db.audit("update", format!("{} · {detail}", step.name))
                    .await?;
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
        assert_eq!(
            step.outcome(&status, "2.0.0"),
            Some(("failed", "disk full"))
        );
        let id = Uuid::new_v4();
        step.request_id = Some(id);
        assert!(step.outcome(&status, "2.0.0").is_none());
        status["last"]["time"] = json!(85);
        step.legacy_queued = true;
        assert_eq!(
            step.outcome(&status, "2.0.0"),
            Some(("failed", "disk full"))
        );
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
