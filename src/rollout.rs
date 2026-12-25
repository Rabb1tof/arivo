//! Persistent, sequential upgrades. A hub restart resumes by checking the
//! observed version. Ambiguous results never trigger a blind second update.
use crate::{
    broker::Task,
    fleet::Fleet,
    node::Node,
    now,
    update::Op,
    util::{field, text},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;
#[derive(Clone, Serialize, Deserialize)]
struct Step {
    id: String,
    name: String,
    state: String,
    since: i64,
    message: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    version: String,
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
            message: String::new(),
        });
    }
    ensure!(!steps.is_empty(), "Нет доступных обновлений");
    steps.sort_by_key(|s| s.id != "local");
    Ok(Plan {
        version: version.into(),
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
                    expected: None,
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
        if op == "check-release" {
            self.node
                .broker
                .run(Task::Update {
                    action: Op::Check,
                    expected: None,
                })
                .await?;
        }
        let mut status = self.status().await?;
        status["history"] = json!(crate::update::history(include_str!("../CHANGELOG.md")));
        let mut nodes = self.fleet.nodes(&self.node).await?;
        let target = semver::Version::parse(field(&status, "available")).ok();
        for row in nodes.as_array_mut().context("Нет списка узлов")? {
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
            plan = Some(order(nodes.as_array().unwrap(), &ids, version)?);
            db.save("rollout", &plan).await?;
            self.wake.notify_one();
        }
        if op == "retry-release" {
            let p = plan.as_mut().context("Нет задания")?;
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
                let target = &mut p.steps[index];
                target.state = "applying".into();
                target.since = now();
                db.save("rollout", &p).await?;
                let resp=self.request(&step.id,"system-update",json!({"action":"apply","version":p.version,"request_id":uuid::Uuid::new_v4().to_string()})).await;
                if let Err(e) = resp {
                    p.steps[index].state = "failed".into();
                    p.steps[index].message = e.to_string();
                }
            }
            "applying" => {
                let (state, detail) = match self.request(&step.id, "update-status", json!({})).await
                {
                    Ok(status)
                        if status["current"] == p.version && status["last"]["state"] == "done" =>
                    {
                        ("done", "Служба в сети")
                    }
                    Ok(status)
                        if status["last"]["time"].as_i64().unwrap_or(0) >= step.since
                            && matches!(
                                status["last"]["state"].as_str(),
                                Some("reverted" | "rolled_back")
                            ) =>
                    {
                        ("reverted", "Выполнен откат")
                    }
                    Ok(status)
                        if status["last"]["time"].as_i64().unwrap_or(0) >= step.since
                            && status["last"]["state"] == "failed" =>
                    {
                        ("failed", "Обновление остановлено")
                    }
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
