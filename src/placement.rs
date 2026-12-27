//! Hub coordination for a new deployment, a copy, or an explicitly confirmed move.
//! Review receipts are bounded and non-secret. Configurations (including variables)
//! are re-read when confirmed, never sent back to the browser or written to a hub job.
use crate::{
    deploy::{Config, Deployment, Method},
    fleet::Fleet,
    node::Node,
    now,
    trace::Trace,
    util::{digest, field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[path = "migration.rs"]
mod migration;

#[derive(Default, Clone)]
pub struct Placements(Arc<Mutex<VecDeque<Plan>>>);

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Deploy,
    Copy,
    Move,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    mode: Mode,
    targets: Vec<String>,
    config: Option<Config>,
    source: Option<String>,
    instance: Option<String>,
    #[serde(default)]
    data_ready: bool,
}

#[derive(Serialize, Clone)]
struct Step {
    node: String,
    name: String,
    request_id: String,
    state: &'static str,
    message: String,
    changes: usize,
    #[serde(skip)]
    preview: Option<String>,
    #[serde(skip)]
    release: String,
}

#[derive(Serialize, Clone)]
struct Plan {
    id: String,
    instance: String,
    mode: Mode,
    method: Method,
    source: Option<String>,
    created: i64,
    targets: Vec<Step>,
    state: &'static str,
    variables: usize,
    publish: u16,
    ports: Vec<crate::deploy::ContainerPort>,
    domains: Vec<String>,
    health: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    revision: String,
    #[serde(skip)]
    fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    migration: Option<migration::Details>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    parallel_required: bool,
}

pub(crate) fn identity(item: &Deployment) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        &item.config,
        &item.runtime.release,
        item.runtime.changed,
        item.runtime.running,
        &item.runtime.revision,
    ))?))
}

async fn command(
    node: &Node,
    fleet: &Fleet,
    server: &str,
    op: &str,
    mut data: Value,
) -> Result<Value> {
    if data["request_id"].is_null() {
        data["request_id"] = json!(Uuid::new_v4().to_string());
    }
    if server == "local" {
        node.call(op, data).await
    } else {
        fleet.call(server, op, &data).await
    }
}

fn validate_placement(cfg: &Config) -> Result<()> {
    cfg.validate()?;
    ensure!(
        cfg.dns.is_none(),
        "Для DNS укажите интерфейс и клиентов отдельно на целевом сервере"
    );
    ensure!(
        cfg.template != "headscale",
        "Для Headscale создайте отдельный экземпляр через каталог и выберите новый домен"
    );
    Ok(())
}

async fn config_for(
    node: &Node,
    fleet: &Fleet,
    source: Option<&str>,
    id: Option<&str>,
    draft: Option<Config>,
) -> Result<(Config, String, String, bool)> {
    if let Some(server) = source {
        ensure!(
            draft.is_none(),
            "Параметры переноса берутся с исходного сервера"
        );
        let instance = id.context("Выберите исходный инстанс")?;
        let item = if server == "local" {
            node.deployment(instance).await?
        } else {
            fleet.transfer_source(server, instance).await?
        };
        let mark = identity(&item)?;
        let mut cfg = item.config;
        cfg.automatic = false;
        validate_placement(&cfg)?;
        ensure!(cfg.id() == instance, "Исходный инстанс изменился");
        Ok((cfg, mark, item.runtime.revision, item.runtime.running))
    } else {
        let mut cfg = draft.context("Проверьте параметры проекта")?;
        cfg.automatic = false;
        validate_placement(&cfg)?;
        let mark = digest(serde_json::to_vec(&cfg)?);
        Ok((cfg, mark, String::new(), false))
    }
}

fn server_name(nodes: &Value, id: &str) -> Result<String> {
    let s = nodes
        .as_array()
        .and_then(|list| list.iter().find(|n| n["id"] == id))
        .context("Сервер не подключён")?;
    let name = s["name"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| field(&s["snapshot"]["host"], "name"));
    ensure!(s["online"] == true, "Нет связи · {name}");
    ensure!(s["control"] == true, "Разрешено только наблюдение · {name}");
    ensure!(
        semver::Version::parse(field(s, "version"))
            .is_ok_and(|v| v >= semver::Version::new(0, 2, 0)),
        "Обновите агент {name} до 0.2.0 или новее"
    );
    Ok(name.to_owned())
}

fn display_error(e: &anyhow::Error, cfg: &Config) -> String {
    let mut msg = e.to_string();
    for value in cfg.env.values().filter(|s| !s.is_empty()) {
        msg = msg.replace(value, "•••");
    }
    msg.chars().take(360).collect()
}

impl Placements {
    async fn review(&self, node: &Node, fleet: &Fleet, input: Review) -> Result<Value> {
        ensure!(
            (1..=16).contains(&input.targets.len()),
            "Выберите от 1 до 16 серверов"
        );
        ensure!(
            input.targets.iter().collect::<BTreeSet<_>>().len() == input.targets.len(),
            "Серверы повторяются"
        );
        if input.mode == Mode::Deploy {
            ensure!(
                input.source.is_none() && input.instance.is_none(),
                "Проверьте источник запуска"
            );
        } else {
            ensure!(
                input.data_ready,
                "Подтвердите готовность томов и БД на новом сервере"
            );
            ensure!(
                input.mode != Mode::Move || input.targets.len() == 1,
                "Для переноса выберите один сервер"
            );
            let source = input.source.as_ref().context("Выберите исходный сервер")?;
            ensure!(!input.targets.contains(source), "Выберите другой сервер");
        }
        let nodes = fleet.nodes(node).await?;
        if let Some(src) = &input.source {
            server_name(&nodes, src)?;
        }
        let mut steps = Vec::new();
        // Validate every grant before sending anything to any destination.
        for id in input.targets {
            let name = server_name(&nodes, &id)?;
            steps.push(Step {
                node: id,
                name,
                request_id: Uuid::new_v4().to_string(),
                state: "ready",
                message: String::new(),
                changes: 0,
                preview: None,
                release: String::new(),
            });
        }
        let (config, fingerprint, mut revision, running) = config_for(
            node,
            fleet,
            input.source.as_deref(),
            input.instance.as_deref(),
            input.config,
        )
        .await?;
        let mut failures = Vec::new();
        let mut ready = Vec::new();
        for step in &mut steps {
            let review = command(
                node,
                fleet,
                &step.node,
                "preview",
                json!({"config":config,"placement":true}),
            )
            .await;
            let review = match review {
                Ok(review) => review,
                Err(e) => {
                    failures.push(format!("{} · {}", step.name, display_error(&e, &config)));
                    continue;
                }
            };
            ensure!(
                review["choose_service"] != true,
                "{} · Выберите основной сервис Compose",
                step.name
            );
            ensure!(
                !review["missing"].as_array().is_some_and(|v| !v.is_empty()),
                "{} · Заполните обязательные переменные Compose",
                step.name
            );
            if config.method == Method::Compose {
                let hash = text(&review, "hash")?;
                ensure!(
                    hash.len() == 64,
                    "{} · Не удалось проверить файл Compose",
                    step.name
                );
                step.preview = Some(hash.into());
            }
            if !config.repo.is_empty() {
                let sha = field(&review, "revision");
                // Older agents can still honor a revision supplied by a
                // transfer source. A new group needs at least one pinned SHA.
                if !sha.is_empty() {
                    ensure!(
                        matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                        "{} · Неверная ревизия Git",
                        step.name
                    );
                    ensure!(
                        revision.is_empty() || revision == sha,
                        "{} · Ветка Git изменилась. Проверьте размещение заново",
                        step.name
                    );
                    revision = sha.to_owned();
                }
            }
            step.changes = review["changes"].as_array().map_or(0, Vec::len);
            ready.push(step.name.as_str());
        }
        if !failures.is_empty() {
            if !ready.is_empty() {
                failures.push(format!("Проверены · {}", ready.join(", ")));
            }
            anyhow::bail!("Запуск не начат. {}", failures.join(" / "));
        }
        ensure!(
            config.repo.is_empty() || !revision.is_empty(),
            "Агенты не подтвердили ревизию Git. Обновите агент перед размещением"
        );
        let parallel_required = config.port == 0 && (running || steps.len() > 1);
        let plan = Plan {
            id: Uuid::new_v4().to_string(),
            instance: config.id(),
            source: input.source,
            mode: input.mode,
            method: config.method,
            created: now(),
            targets: steps,
            state: "review",
            variables: config.env.len(),
            publish: config.publish,
            ports: config.ports,
            domains: config.domains,
            health: config.health,
            revision,
            fingerprint,
            migration: None,
            parallel_required,
        };
        self.remember(plan)
    }

    fn remember(&self, plan: Plan) -> Result<Value> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Планы размещений недоступны"))?;
        state.retain(|p| p.state != "review" || p.created + 600 > now());
        if state.len() >= 64 {
            let i = state
                .iter()
                .rposition(|p| !matches!(p.state, "running" | "stopping"))
                .context("Дождитесь завершения активных заданий")?;
            state.remove(i);
        }
        let response = serde_json::to_value(&plan)?;
        state.push_front(plan);
        Ok(response)
    }

    fn get(&self, id: &str) -> Result<Plan> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .context("План недоступен. Проверьте инстансы на серверах")
    }

    async fn start(
        &self,
        node: &Node,
        fleet: &Fleet,
        mut plan: Plan,
        draft: Option<Config>,
    ) -> Result<Value> {
        if plan.state != "review" {
            return Ok(serde_json::to_value(plan)?);
        }
        ensure!(
            plan.created + 600 > now(),
            "Проверка устарела. Проверьте серверы заново"
        );
        let nodes = fleet.nodes(node).await?;
        for dest in &plan.targets {
            server_name(&nodes, &dest.node)?;
        }
        if let Some(src) = &plan.source {
            server_name(&nodes, src)?;
        }
        let (cfg, signature, _, _) = config_for(
            node,
            fleet,
            plan.source.as_deref(),
            Some(&plan.instance),
            draft,
        )
        .await?;
        ensure!(
            plan.fingerprint == signature,
            "Настройки изменились. Проверьте серверы заново"
        );
        {
            let mut list = self.0.lock().unwrap();
            let saved = list
                .iter_mut()
                .find(|p| p.id == plan.id)
                .context("Проверьте серверы заново")?;
            if saved.state != "review" {
                return Ok(serde_json::to_value(saved)?);
            }
            plan.state = "running";
            for t in &mut plan.targets {
                t.state = "running";
            }
            *saved = plan.clone();
        }
        // Independent node jobs survive a closed editor. A failure on one node
        // does not undo a successful deployment or re-submit another job.
        let config = Arc::new(cfg);
        for (index, target) in plan.targets.iter().cloned().enumerate() {
            let (store, node, fleet, job) =
                (self.clone(), node.clone(), fleet.clone(), plan.id.clone());
            let revision = plan.revision.clone();
            let cfg = config.clone();
            tokio::spawn(Trace::current().scope(async move {
                let data = json!({
                    "request_id": target.request_id,
                    "config": cfg.as_ref(),
                    "preview": target.preview,
                    "placement_revision": revision,
                });
                let result = command(&node, &fleet, &target.node, "deploy", data)
                    .await
                    .and_then(|out| {
                        ensure!(
                            out["id"] == cfg.id() && out["runtime"]["running"] == true,
                            "Сервер не подтвердил запуск"
                        );
                        ensure!(
                            revision.is_empty() || out["runtime"]["revision"] == revision,
                            "Сервер не подтвердил ожидаемую ревизию Git"
                        );
                        Ok(text(&out["runtime"], "release")?.to_owned())
                    });
                let mut list = store.0.lock().unwrap();
                if let Some(saved) = list.iter_mut().find(|p| p.id == job) {
                    let step = &mut saved.targets[index];
                    match result {
                        Ok(release) => {
                            step.state = "done";
                            step.release = release;
                            step.message = "Запуск проверен".into();
                        }
                        Err(error) => {
                            step.state = "failed";
                            step.message = display_error(&error, &cfg);
                        }
                    }
                    if saved.targets.iter().all(|t| t.state != "running") {
                        saved.state = if saved.targets.iter().all(|t| t.state == "done") {
                            "done"
                        } else if saved.targets.iter().all(|t| t.state == "failed") {
                            "failed"
                        } else {
                            "partial"
                        };
                    }
                }
            }));
        }
        Ok(serde_json::to_value(plan)?)
    }

    async fn stop(&self, node: &Node, fleet: &Fleet, plan: Plan) -> Result<Value> {
        ensure!(
            plan.mode == Mode::Move && plan.state == "done" && plan.targets.len() == 1,
            "Сначала дождитесь успешного переноса"
        );
        let src = plan.source.as_deref().context("Нет исходного сервера")?;
        let dst = &plan.targets[0];
        let nodes = fleet.nodes(node).await?;
        server_name(&nodes, src)?;
        server_name(&nodes, &dst.node)?;
        // Re-check the actual processes, optional HTTP health check and the exact
        // new release, not a stale snapshot. The source also checks its identity
        // inside its job lock before stopping.
        let ok = command(
            node,
            fleet,
            &dst.node,
            "verify-instance",
            json!({"id":plan.instance,"release":dst.release}),
        )
        .await?;
        ensure!(ok == true, "Новый инстанс не подтвердил готовность");
        {
            let mut list = self.0.lock().unwrap();
            let saved = list
                .iter_mut()
                .find(|p| p.id == plan.id)
                .context("План недоступен")?;
            ensure!(
                saved.state == "done",
                "Проверьте состояние исходного инстанса"
            );
            saved.state = "stopping";
        }
        let src = src.to_owned();
        let (store, node, fleet) = (self.clone(), node.clone(), fleet.clone());
        tokio::spawn(Trace::current().scope(async move {
            let result = command(
                &node,
                &fleet,
                &src,
                "lifecycle",
                json!({"id":plan.instance,"action":"stop","expected_source":plan.fingerprint}),
            )
            .await;
            let mut list = store.0.lock().unwrap();
            let saved = list
                .iter_mut()
                .find(|p| p.id == plan.id)
                .context("Проверьте исходный инстанс")?;
            saved.state = if result.is_ok() { "stopped" } else { "done" };
            result?;
            Ok::<_, anyhow::Error>(serde_json::to_value(saved)?)
        }))
        .await?
    }

    pub async fn call(&self, node: &Node, fleet: &Fleet, op: &str, data: Value) -> Result<Value> {
        if op == "placement-review" {
            return self
                .review(
                    node,
                    fleet,
                    serde_json::from_value(data).context("Проверьте параметры размещения")?,
                )
                .await;
        }
        if op == "migration-review" {
            return self.migration_review(node, fleet, data).await;
        }
        if op == "placements" && data.get("id").is_none() {
            return self.history(node).await;
        }
        let id = text(&data, "id")?;
        if matches!(op, "placements" | "migration-status") {
            let result = self.status(node, id).await?;
            if op == "migration-status" {
                migration::match_servers(&result, &data)?;
            }
            return Ok(result);
        }
        let plan = self.get(id)?;
        if op == "migration-start" {
            return self.migration_start(node, fleet, plan, data).await;
        }
        ensure!(
            plan.migration.is_none(),
            "Подтвердите перенос данных через его собственный план"
        );
        match op {
            "placement-start" => {
                ensure!(
                    !plan.parallel_required || data["confirm_parallel"] == true,
                    "Подтвердите второй запуск фонового процесса"
                );
                let draft = serde_json::from_value(data["config"].clone())
                    .context("Проверьте настройки проекта")?;
                self.start(node, fleet, plan, draft).await
            }
            "placement-stop" => {
                ensure!(
                    data["confirm_stop"] == true,
                    "Подтвердите остановку исходного инстанса"
                );
                self.stop(node, fleet, plan).await
            }
            _ => bail!("Неизвестная операция"),
        }
    }
}
