//! Hub side of a data placement. Review receipts contain metadata only.
//! The encrypted repository flows directly between the selected endpoints
//! in bounded packets. No transfer key, deployment or payload is serialized
//! into the panel's operations, event log or stored placement receipts.
use super::*;
use crate::{
    backups::migration::{Request, Source, Target, check_target},
    fleet::Tunnel,
};
use tokio::time::{Duration, Instant};
const RECEIPTS: &str = "migration-history-v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    mode: Mode,
    source: String,
    node: String,
    instance: String,
    #[serde(default)]
    as_instance: String,
    #[serde(default)]
    bind: u16,
}

#[derive(Clone, Serialize)]
pub(super) struct Details {
    #[serde(skip)]
    source: Source,
    #[serde(skip)]
    target: Target,
    #[serde(flatten)]
    public: Value,
}

// Resolve the same pair on review and on acceptance. A server may have
// reconnected with a different agent while the plan was open.
fn migration_server(nodes: &Value, id: &str) -> Result<String> {
    let name = server_name(nodes, id)?;
    let server = nodes
        .as_array()
        .and_then(|list| list.iter().find(|row| row["id"] == id))
        .ok_or(crate::language::Msg("server.backup.servers"))?;
    Tunnel::require_version(field(server, "version")).map_err(|e| {
        Text {
            key: "server.transfer.version",
            args: json!({"name":name}),
        }
        .because(e)
    })?;
    Ok(name)
}

pub(super) fn match_servers(plan: &Value, input: &Value) -> Result<()> {
    ensure!(
        plan["migration"].is_object()
            && plan["source"] == text(input, "source")?
            && plan["targets"][0]["node"] == text(input, "node")?,
        crate::language::Msg("server.backup.plan_servers")
    );
    Ok(())
}

fn confirm(plan: &Plan, data: &Value) -> Result<()> {
    let m = plan
        .migration
        .as_ref()
        .ok_or(crate::language::Msg("server.backup.transfer_plan"))?;
    ensure!(
        data["confirm_data"] == true,
        crate::language::Msg("server.backup.confirm_variables")
    );
    ensure!(
        !m.source.running || data["confirm_pause"] == true,
        crate::language::Msg("server.backup.confirm_pause")
    );
    if m.source.running {
        match plan.mode {
            Mode::Copy => ensure!(
                data["confirm_parallel"] == true,
                crate::language::Msg("server.backup.parallel")
            ),
            Mode::Move => ensure!(
                data["confirm_stop"] == true,
                crate::language::Msg("server.backup.confirm_stopped")
            ),
            Mode::Deploy => bail!(crate::language::Msg("server.backup.move_copy")),
        }
    }
    Ok(())
}

// Keep a small, public history across panel restarts. A lost session never
// becomes a retry instruction or an assertion that either server is active.
async fn receipt(node: &Node, mut plan: Value) -> Result<()> {
    if plan["state"] == "running" {
        plan["state"] = json!("unknown");
        plan["targets"][0]["state"] = json!("unknown");
        let message = Msg("server.transfer.interrupted");
        plan["targets"][0]["message"] = json!(message.english());
        plan["targets"][0]["presentation"] = json!(message.presentation());
        plan["migration"]["source_running"] = Value::Null;
    }
    node.db
        .run(move |c| {
            let tx = c.transaction()?;
            let mut rows: Vec<Value> = crate::store::get(&tx, RECEIPTS)?.unwrap_or_default();
            rows.retain(|v| v["id"] != plan["id"]);
            rows.insert(0, plan);
            rows.truncate(20);
            crate::store::put(&tx, RECEIPTS, &rows)?;
            tx.commit()?;
            Ok(())
        })
        .await
}

fn destination_id(source: &str, alias: &str) -> Result<String> {
    let (project, instance) = source
        .split_once(':')
        .ok_or(crate::language::Msg("server.deploy.specify_instance"))?;
    let destination = if alias.is_empty() { instance } else { alias };
    ensure!(
        [project, instance, destination]
            .iter()
            .all(|v| crate::deploy::slug(v)),
        crate::language::Msg("server.backup.instance_name")
    );
    Ok(format!("{project}:{destination}"))
}

impl Placements {
    /// For an existing transfer the plan, never the caller, owns both resource IDs.
    pub(crate) async fn migration_instances(
        &self,
        node: &Node,
        action: &str,
        data: &Value,
    ) -> Result<(String, String)> {
        if action == "migration-review" {
            let from = text(data, "instance")?;
            return Ok((
                from.into(),
                destination_id(from, field(data, "as_instance"))?,
            ));
        }
        let plan = self.status(node, text(data, "id")?).await?;
        match_servers(&plan, data)?;
        Ok((
            text(&plan["migration"], "source_instance")?.into(),
            text(&plan, "instance")?.into(),
        ))
    }
    pub(super) async fn status(&self, node: &Node, id: &str) -> Result<Value> {
        if let Ok(plan) = self.get(id) {
            return Ok(serde_json::to_value(plan)?);
        }
        node.db
            .load::<Vec<Value>>(RECEIPTS)
            .await?
            .unwrap_or_default()
            .into_iter()
            .find(|row| row["id"] == id)
            .ok_or_else(|| crate::language::Msg("server.backup.check_instances").into())
    }
    pub(super) async fn history(&self, node: &Node) -> Result<Value> {
        let mut rows = {
            let list = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.backup.plans")))?;
            list.iter()
                .filter(|p| p.state != "review")
                .take(20)
                .map(serde_json::to_value)
                .collect::<serde_json::Result<Vec<_>>>()?
        };
        for saved in node
            .db
            .load::<Vec<Value>>(RECEIPTS)
            .await?
            .unwrap_or_default()
        {
            if !rows.iter().any(|r| r["id"] == saved["id"]) {
                rows.push(saved);
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r["created"].as_i64()));
        rows.truncate(20);
        Ok(Value::Array(rows))
    }
    pub(super) async fn migration_review(
        &self,
        node: &Node,
        fleet: &Fleet,
        data: Value,
    ) -> Result<Value> {
        let q: Input = serde_json::from_value(data)
            .map_err(|e| crate::language::Msg("server.backup.migration_type").because(e))?;
        ensure!(
            q.mode != Mode::Deploy && q.source != q.node,
            crate::language::Msg("server.backup.other_server")
        );
        let destination = destination_id(&q.instance, &q.as_instance)?;
        let nodes = fleet.nodes(node).await?;
        let from = migration_server(&nodes, &q.source)?;
        let name = migration_server(&nodes, &q.node)?;
        let link = Tunnel::default();
        let id = Uuid::new_v4().to_string();
        let request = Request {
            id: q.instance.clone(),
            target: destination,
            bind: q.bind,
            moving: q.mode == Mode::Move,
            protected: true,
        };
        let source: Source = serde_json::from_value(
            link.request(node, fleet, &q.source, &id, "source", json!(request))
                .await?,
        )
        .map_err(|e| crate::language::Msg("server.backup.source_update").because(e))?;
        source.validate()?;
        ensure!(
            source.request.id == request.id
                && source.request.target == request.target
                && source.request.moving == request.moving
                && source.request.bind == q.bind,
            crate::language::Msg("server.backup.source_target")
        );
        let link = Tunnel::for_source(&source);
        if source.requires_v2() {
            link.check_transfer(fleet, &q.source).await?;
        }
        let target: Target = serde_json::from_value(
            link.request(
                node,
                fleet,
                &q.node,
                &id,
                "destination",
                source.destination_payload()?,
            )
            .await?,
        )
        .map_err(|e| crate::language::Msg("server.backup.target_update").because(e))?;
        if source.image_tag.is_some() {
            ensure!(target.transfer_v3, crate::fleet::IMAGE_TAG_UPGRADE);
        }
        if source.builtin_revision.is_some() {
            ensure!(
                target.transfer_v3,
                crate::language::Msg("server.backup.template")
            );
        }
        if source.requires_v2() {
            ensure!(target.transfer_v2, Tunnel::TRANSFER_UPGRADE);
        }
        ensure!(
            target.protected,
            crate::language::Msg("server.backup.target_version")
        );
        ensure!(
            source.arch == target.arch,
            crate::language::Msg("server.backup.arch")
        );
        let sample = crate::util::random_token(192 * 1024);
        let started = Instant::now();
        for server in [&q.source, &q.node] {
            let reply = link
                .request(node, fleet, server, &id, "ping", json!({"sample":sample}))
                .await?;
            ensure!(
                reply == digest(&sample),
                crate::language::Msg("server.backup.test_packet")
            );
        }
        let speed = (sample.len() as f64 / started.elapsed().as_secs_f64().max(0.001)) as u64;
        let public = json!({"source_instance":source.request.id,"from":from,"source_running":source.running,
            "volume_bytes":source.bytes,"volumes":source.volumes,"databases":source.databases,
            "variables":source.vars,"git":source.git,"registries":source.registries,
            "version":source.version,"template":source.template,
            "source_free":source.free,"source_profile":{"arch":source.arch,"docker":source.docker,"compose":source.compose,"restic":source.restic},
            "target_profile":target,"target_key":crate::runtime::workload_id(&source.request.target),"sample_speed":speed,"phase":"review","sent":0,"total":0});
        let plan = Plan {
            id,
            instance: source.request.target.clone(),
            mode: q.mode,
            method: Method::Compose,
            source: Some(q.source),
            source_running: source.running,
            created: now(),
            targets: vec![Step {
                node: q.node,
                name,
                request_id: Uuid::new_v4().to_string(),
                state: "ready",
                message: String::new(),
                presentation: None,
                changes: 0,
                template_pins: Vec::new(),
                review: Value::Null,
                builds: None,
                preview: None,
                receipt: None,
                release: String::new(),
            }],
            state: "review",
            variables: source.vars.len(),
            publish: source.publish,
            ports: source.original_ports.clone(),
            domains: source.domains.clone(),
            health: source.health.clone(),
            revision: String::new(),
            fingerprint: source.identity.clone(),
            parallel_required: source.running && !source.request.moving,
            migration: Some(Details {
                source,
                target,
                public,
            }),
        };
        self.remember(plan)
    }

    pub(crate) fn migration_summary(
        &self,
        data: &Value,
        labels: &mut crate::review_text::ReviewText,
    ) -> Result<Value> {
        let plan = self.get(text(data, "id")?)?;
        confirm(&plan, data)?;
        let value = serde_json::to_value(&plan)?;
        match_servers(&value, data)?;
        ensure!(
            plan.state == "review" && plan.created + 600 > now(),
            crate::language::Msg("server.backup.recheck")
        );
        labels.set(
            "Действие",
            Msg(if plan.mode == Mode::Copy {
                "server.placement.cloned"
            } else {
                "server.placement.migrated"
            }),
        );
        labels.set("Данные и ключи", Msg("server.placement.credentials"));
        Ok(json!({
            "Исходник":format!("{} · {}",value["migration"]["from"].as_str().unwrap_or_default(),field(&value["migration"],"source_instance")),
            "Назначение":format!("{} · {}",plan.targets[0].name,plan.instance),
            "Действие":match plan.mode{
                Mode::Copy=>"Создать вторую активную копию",
                _=>"Перенести и оставить исходник остановленным",
            },
            "Томов":value["migration"]["volumes"].as_object().map_or(0,serde_json::Map::len),
            "Переменных":plan.variables,
            "Данные и ключи":"Будут переданы новому серверу. Возможен простой.",
        }))
    }

    pub(super) async fn migration_start(
        &self,
        node: &Node,
        fleet: &Fleet,
        plan: Plan,
        data: Value,
    ) -> Result<Value> {
        let response = serde_json::to_value(&plan)?;
        match_servers(&response, &data)?;
        if plan.state != "review" {
            return Ok(response);
        }
        confirm(&plan, &data)?;
        let nodes = fleet.nodes(node).await?;
        let from = plan
            .source
            .as_ref()
            .ok_or(crate::language::Msg("server.backup.source"))?;
        migration_server(&nodes, from)?;
        migration_server(&nodes, &plan.targets[0].node)?;
        let info = plan
            .migration
            .ok_or(crate::language::Msg("server.backup.plan_missing"))?;
        let link = Tunnel::for_source(&info.source);
        if info.source.requires_v2() {
            link.check_transfer(fleet, from).await?;
            link.check_transfer(fleet, &plan.targets[0].node).await?;
        }
        let job = Job {
            link,
            node: node.clone(),
            fleet: fleet.clone(),
            plans: self.clone(),
            id: plan.id.clone(),
            source: from.clone(),
            destination: plan.targets[0].node.clone(),
            info,
            uncertain: false,
        };
        let response = {
            let mut list = self
                .0
                .lock()
                .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.backup.plans")))?;
            let saved = list
                .iter_mut()
                .find(|p| p.id == job.id)
                .ok_or(crate::language::Msg("server.backup.plan"))?;
            if saved.state != "review" {
                return Ok(serde_json::to_value(&*saved)?);
            }
            ensure!(
                saved.created + 600 > now(),
                crate::language::Msg("server.backup.plan_expired")
            );
            saved.state = "running";
            if let Some(details) = saved.migration.as_mut() {
                details.public["source_running"] = Value::Null;
            }
            saved.targets[0].state = "running";
            saved.targets[0].explain(Msg("server.transfer.recheck"));
            serde_json::to_value(&*saved)?
        };
        let initial = response.clone();
        tokio::spawn(Trace::current().scope(async move { job.run(initial).await }));
        Ok(response)
    }
}

struct Job {
    link: Tunnel,
    node: Node,
    fleet: Fleet,
    plans: Placements,
    id: String,
    source: String,
    destination: String,
    info: Details,
    uncertain: bool,
}
impl Job {
    async fn send(&self, server: &str, op: &str, data: Value) -> Result<Value> {
        self.link
            .request(&self.node, &self.fleet, server, &self.id, op, data)
            .await
    }
    async fn receiving(&self, op: &str, data: Value) -> Result<Value> {
        let receive = self.send(&self.destination, op, data);
        tokio::pin!(receive);
        loop {
            tokio::select! {
                result=&mut receive=>return result,
                _=tokio::time::sleep(Duration::from_secs(20))=>{
                    let pulse=self.send(&self.source,"pulse",Value::Null).await;
                    if op!="commit"{pulse?;}
                }
            }
        }
    }
    fn progress(&self, phase: &str, message: Msg, sent: u64, total: u64) -> Result<()> {
        let mut list = self
            .plans
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.backup.plans")))?;
        let plan = list
            .iter_mut()
            .find(|p| p.id == self.id)
            .ok_or(crate::language::Msg("server.backup.interrupted"))?;
        plan.targets[0].explain(message);
        let meta = &mut plan
            .migration
            .as_mut()
            .ok_or(crate::language::Msg("server.backup.copy_settings"))?
            .public;
        meta["phase"] = json!(phase);
        meta["sent"] = json!(sent);
        meta["total"] = json!(total);
        Ok(())
    }
    async fn execute(&mut self, initial: Value) -> Result<Value> {
        receipt(&self.node, initial).await?;
        let source = &self.info.source;
        let current: Source = serde_json::from_value(
            self.send(&self.source, "source", json!(source.request))
                .await?,
        )?;
        current.validate()?;
        source.unchanged(&current)?;
        let destination = current.destination_payload()?;
        let target: Target = serde_json::from_value(
            self.send(&self.destination, "destination", destination.clone())
                .await?,
        )?;
        check_target(&self.info.target, &target)?;
        self.progress("prepare", Msg("server.transfer.prepare"), 0, 0)?;
        let warmed: Target = serde_json::from_value(
            self.send(&self.destination, "warm", destination.clone())
                .await?,
        )?;
        check_target(&self.info.target, &warmed)?;
        if current.requires_v2() {
            self.link
                .check_transfer(&self.fleet, &self.destination)
                .await?;
        }
        self.progress("pause", Msg("server.transfer.pause"), 0, 0)?;
        let ticket = self.send(&self.source, "export", json!(current)).await?;
        let total = ticket["total"]
            .as_u64()
            .ok_or(crate::language::Msg("server.backup.size_missing"))?;
        ensure!(
            total > 0 && total <= source.limit(),
            crate::language::Msg("server.backup.size_changed")
        );
        self.progress("copy", Msg("server.transfer.copy"), 0, total)?;
        self.receiving(
            "import",
            json!({"source":destination,"ticket":ticket,"target":self.info.target}),
        )
        .await?;
        let started = Instant::now();
        let mut sent = 0;
        while sent < total {
            let block = self.send(&self.source, "pull", Value::Null).await?;
            let next = self
                .send(&self.destination, "block", block)
                .await?
                .as_u64()
                .ok_or(crate::language::Msg("server.backup.recipient"))?;
            ensure!(
                next > sent && next <= total,
                crate::language::Msg("server.backup.size_invalid")
            );
            sent = next;
            self.progress("copy", Msg("server.transfer.copy"), sent, total)?;
        }
        let elapsed = started.elapsed().as_secs_f64().max(0.001);
        let checksum = self.send(&self.source, "seal", Value::Null).await?;
        self.progress("rehearsal", Msg("server.transfer.rehearsal"), sent, total)?;
        let ready = self.receiving("restore", checksum).await?;
        ensure!(
            ready["ready"] == true && ready["checks"]["isolated"] == true,
            crate::language::Msg("server.backup.trial")
        );
        self.progress("start", Msg("server.transfer.start"), sent, total)?;
        ensure!(
            self.send(&self.source, "arm", Value::Null).await? == true,
            crate::language::Msg("server.backup.source_write")
        );
        // Once the request has left this process, a transport error is NOT
        // evidence of failure. Never blindly re-enable a second writer.
        self.uncertain = true;
        let mut result = self.receiving("commit", Value::Null).await?;
        if result["committed"] == false {
            ensure!(
                result["before_start"] == true && result["requires_review"] != true,
                crate::language::Msg("server.backup.verify_volumes")
            );
            self.uncertain = false;
            if result["clean"] != true {
                bail!(crate::language::Msg("server.backup.main_launch"))
            }
            bail!(crate::language::Msg("server.backup.launch"))
        }
        ensure!(
            result["committed"] == true
                && result["id"] == source.request.target
                && result["release"]
                    .as_str()
                    .is_some_and(|s| s.len() == 32 && s.bytes().all(|v| v.is_ascii_hexdigit())),
            crate::language::Msg("server.backup.launch_ack")
        );
        let final_state = self.send(&self.source, "finish", Value::Null).await?;
        ensure!(
            final_state["finished"] == true,
            crate::language::Msg("server.backup.source_state")
        );
        self.uncertain = false;
        result["source_running"] = final_state["source_running"].clone();
        result["rate"] = json!((total as f64 / elapsed) as u64);
        Ok(result)
    }

    async fn run(mut self, initial: Value) {
        let outcome = self.execute(initial).await;
        if self.uncertain {
            // Release the source lock but keep the application stopped while
            // the outcome of activation is uncertain.
            let _ = self.send(&self.source, "finish", Value::Null).await;
        }
        let src = &self.info.source;
        let (state, message, src_running) = match &outcome {
            Ok(result) => (
                "done",
                Msg("server.transfer.done").presentation(),
                result["source_running"].clone(),
            ),
            Err(_) if self.uncertain => (
                "unknown",
                Msg("server.transfer.unknown").presentation(),
                Value::Null,
            ),
            Err(_) => {
                let _ = self.send(&self.destination, "cancel", Value::Null).await;
                let resumed = self.send(&self.source, "cancel", Value::Null).await;
                // The review may be stale. An earlier "stopped" snapshot cannot
                // prove the source is still stopped after a rejected plan.
                let mut confirmed = resumed.ok().and_then(|v| v["source_running"].as_bool());
                if confirmed.is_none()
                    && command(
                        &self.node,
                        &self.fleet,
                        &self.source,
                        "verify-instance",
                        json!({"id":src.request.id,"release":src.release}),
                    )
                    .await
                    .is_ok_and(|v| v == true)
                {
                    confirmed = Some(true)
                }
                let status = match confirmed {
                    Some(true) => Msg("server.transfer.running"),
                    Some(false) => Msg("server.transfer.stopped"),
                    None => Msg("server.transfer.check_source"),
                };
                // A remote interpreter can include private details in its
                // errors. Keep only the local stage and recovery result.
                let current = self.plans.get(&self.id).ok().and_then(|p| p.migration);
                let reason = match current.as_ref().map(|d| field(&d.public, "phase")) {
                    Some("prepare") => Msg("server.transfer.prepare_failed"),
                    Some("pause") => Msg("server.transfer.pause_failed"),
                    Some("copy") => Msg("server.transfer.copy_failed"),
                    Some("rehearsal") => Msg("server.transfer.rehearsal_failed"),
                    Some("start") => Msg("server.transfer.start_failed"),
                    _ => Msg("server.transfer.changed"),
                };
                (
                    "failed",
                    Text {
                        key: "server.detail.also",
                        args: json!({"first":reason.presentation(),"second":status.presentation()}),
                    },
                    json!(confirmed),
                )
            }
        };
        let final_plan = {
            let Ok(mut list) = self.plans.0.lock() else {
                return;
            };
            let Some(plan) = list.iter_mut().find(|p| p.id == self.id) else {
                return;
            };
            plan.state = state;
            plan.targets[0].state = state;
            plan.targets[0].explain(message.clone());
            if let Some(detail) = &mut plan.migration {
                detail.public["phase"] = json!(state);
                detail.public["source_checked"] = json!(src_running.is_boolean());
                detail.public["source_running"] = src_running;
                if let Ok(result) = outcome {
                    detail.public["checks"] = result["checks"].clone();
                    detail.public["speed"] = result["rate"].clone();
                    plan.targets[0].release = field(&result, "release").into();
                }
            }
            serde_json::to_value(&*plan)
        };
        if let Ok(plan) = final_plan {
            let _ = receipt(&self.node, plan).await;
        }
        // Preserve the alert category for existing clients. The plan state
        // and message distinguish an unconfirmed start from a known failure.
        let outcome = if state == "done" { "done" } else { "failed" };
        let text = Text {
            key: "server.transfer.record",
            args: json!({"instance":src.request.id,"origin":self.source,
                "destination":self.destination,"message":message}),
        };
        let _ = self
            .node
            .db
            .record_text("migration", Some((&src.request.id, "owner", outcome)), text)
            .await;
    }
}
