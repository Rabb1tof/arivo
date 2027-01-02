use crate::{
    metrics::Metrics,
    now,
    store::Store,
    util::{field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::{Semaphore, broadcast};

const UNKNOWN_RESULT: crate::language::Msg = crate::language::Msg("server.operation.pending");

#[derive(Clone)]
enum WriteError {
    Unknown,
    Rejected(Value),
}
struct Pending {
    fingerprint: String,
    reply: broadcast::Sender<Result<Value, WriteError>>,
}

// Keep only live operations. If a worker unwinds, subscribers see a closed
// channel and later requests must consult the durable reservation.
struct Operation {
    active: Arc<Mutex<HashMap<String, Pending>>>,
    id: String,
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.active.lock().unwrap().remove(&self.id);
    }
}

#[derive(Clone)]
pub struct Node {
    pub db: Store,
    pub home: Arc<PathBuf>,
    pub broker: crate::broker::Client,
    pub services: crate::services::Inventory,
    pub logs: crate::logs::Logs,
    operations: Arc<Mutex<HashMap<String, Pending>>>,
    exports: Arc<tokio::sync::Mutex<()>>,
    pub metrics: Metrics,
    pub jobs: Arc<Semaphore>,
    pub(crate) cleanup_gate: Arc<tokio::sync::Mutex<()>>,
    pub(crate) background_sync: Arc<tokio::sync::Mutex<()>>,
    pub(crate) sync_instances: Arc<std::sync::atomic::AtomicBool>,
    pub checks: Arc<Semaphore>,
    pub tasks: crate::tasks::Tasks,
    pub requests: crate::requests::Journal,
    pub terminals: crate::ssh_terminal::Pool,
}
impl Node {
    pub fn new(db: Store, home: PathBuf, broker: Option<PathBuf>) -> Self {
        let mut metrics = Metrics::new(db.clone());
        metrics.executor = crate::broker::Client(broker.clone());
        let services = crate::services::Inventory::default();
        let requests = crate::requests::Journal::with_inventory(services.all.clone());
        Self {
            sync_instances: Arc::new(std::sync::atomic::AtomicBool::new(broker.is_some())),
            metrics,
            db,
            home: Arc::new(home),
            broker: crate::broker::Client(broker),
            services,
            logs: Default::default(),
            operations: Default::default(),
            exports: Default::default(),
            jobs: Arc::new(Semaphore::new(1)),
            cleanup_gate: Default::default(),
            background_sync: Default::default(),
            checks: Arc::new(Semaphore::new(1)),
            tasks: Default::default(),
            requests,
            terminals: Default::default(),
        }
    }
    // Let an in-flight metadata sync finish before checking for competing
    // commands. The guard is dropped before executing the command itself.
    pub(crate) async fn write_slot(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        let _sync = self.background_sync.lock().await;
        self.jobs.try_acquire().map_err(|_| self.tasks.busy())
    }

    pub async fn maintenance_loop(self) {
        // A slow package transaction or SSH sync must not hide a cleanup slot.
        tokio::join!(self.cleanup_scheduler(), self.background_maintenance());
    }
    async fn background_maintenance(&self) {
        loop {
            if self.resume_pushes().await.is_err() {
                eprintln!("Arivo: automatic deployment queue temporarily unavailable");
            }
            if self.sync_rollbacks().await.is_err() {
                eprintln!("Arivo: network rollback audit entry deferred");
            }
            tokio::time::sleep(std::time::Duration::from_secs(
                (60 - now().rem_euclid(60)) as u64,
            ))
            .await;
            if self.broker.enabled() {
                let _ = self
                    .broker
                    .run(crate::broker::Task::SourceAccess {
                        action: "expire".into(),
                        data: Value::Null,
                    })
                    .await;
            }
            if let Err(e) = crate::packages::tick(self).await {
                let _ = self
                    .db
                    .record_text(
                        "error",
                        None,
                        crate::language::Text {
                            key: "server.node_event.packages",
                            args: json!({"message":crate::problem::short_detail(&e,240)}),
                        },
                    )
                    .await;
            }
        }
    }
    async fn sync_rollbacks(&self) -> Result<()> {
        if !self.broker.enabled() {
            return Ok(());
        }
        let task = |data| crate::broker::Task::Network {
            action: "network-rollback-log".into(),
            data,
        };
        // This is a read. Older executors reject the metadata selector
        // before touching any receipt. The acknowledgement remains unchanged.
        let result = match self.broker.run(task(json!({"labels":true}))).await {
            Ok(value) => value,
            Err(_) => self.broker.run(task(Value::Null)).await?,
        };
        let rows: Vec<crate::netchange::Rollback> = serde_json::from_value(result)?;
        if !rows.is_empty() {
            let ids = self.db.import_rollbacks(rows).await?;
            self.broker.run(task(json!(ids))).await?;
        }
        Ok(())
    }
    pub(crate) fn operation_active(&self, id: &str) -> bool {
        self.operations.lock().unwrap().contains_key(id)
    }

    pub(crate) fn operation_hash(action: &str, data: &Value) -> Result<String> {
        if action == "traefik-apply" {
            // The plan already binds the exact domain at review. This extra
            // field is supplied by the hub, independently of the caller.
            // Changing the panel's primary name must not hide a prior receipt.
            let mut input = data.clone();
            if let Some(context) = input.get_mut("context").and_then(Value::as_object_mut) {
                context.remove("domain");
            }
            return Ok(crate::util::digest(serde_json::to_vec(&(action, input))?));
        }
        if action == "ssh-password-apply" {
            // The idempotency database must never hold a guessable password
            // digest. These request IDs are single-use, including on failure.
            return Ok(crate::util::digest(serde_json::to_vec(&(
                action,
                field(data, "user"),
                field(data, "plan"),
                field(data, "request_id"),
            ))?));
        }
        Ok(crate::util::digest(serde_json::to_vec(&(action, data))?))
    }
    pub(crate) async fn require_feature(
        &self,
        feature: crate::local_policy::Feature,
    ) -> Result<()> {
        if self.broker.enabled() {
            let permissions = self.broker.run(crate::broker::Task::Permissions).await?;
            crate::local_policy::check(&permissions, feature)?;
        }
        Ok(())
    }
    pub fn read_only(op: &str) -> bool {
        matches!(
            op,
            "overview"
                | "server-permissions"
                | "compose-links"
                | "compose-review"
                | "compose-plan"
                | "ports"
                | "dns-options"
                | "proxy"
                | "traefik-routes"
                | "traefik-result"
                | "traefik-plan"
                | "traefik-dashboard"
                | "proxy-ca"
                | "history"
                | "cpu-interval"
                | "traffic"
                | "events"
                | "timeline"
                | "health"
                | "services"
                | "docker-logs"
                | "security"
                | "security-summary"
                | "logs"
                | "service-log-export"
                | "service-log-read"
                | "projects"
                | "templates"
                | "code-profiles"
                | "catalog-status"
                | "backup-status"
                | "system-boot"
                | "unit-info"
                | "monitor-infrastructure"
                | "linux-accounts"
                | "linux-account-plan"
                | "ssh-users"
                | "ssh-access"
                | "ssh-plan"
                | "ssh-admin-access"
                | "ssh-key-plan"
                | "ssh-session-plan"
                | "ssh-config"
                | "ssh-config-plan"
                | "ssh-mfa-plan"
                | "ssh-password-plan"
                | "ssh-diagnose"
                | "ssh-protection"
                | "ssh-protection-plan"
                | "ssh-protection-sample"
                | "disk-overview"
                | "disk-history"
                | "package-list"
                | "package-requirements"
                | "package-install-plan"
                | "package-upgrade-plan"
                | "package-configure-plan"
                | "installed-recipe"
                | "personal-preview"
                | "dependencies"
                | "dependency-plan"
                | "advisories"
                | "client-list"
                | "client-plan"
                | "template-plan"
                | "deployment-tasks"
                | "git-rule"
                | "cleanup-policy"
                | "cleanup-preview"
                | "domains"
                | "domain-dns"
                | "usage"
                | "update-status"
                | "storage"
        )
    }
    pub async fn call(&self, action: &str, data: Value) -> Result<Value> {
        ensure!(
            !matches!(action, "removal-pending" | "finish-removal"),
            crate::language::Msg("server.ops.resume_remove")
        );
        // Interactive input, including a login prompt, must stay outside
        // both the operation receipts and the database entirely.
        if action.starts_with("ssh-terminal-") {
            return self.terminals.call(self, action, data).await;
        }
        if action == "server-permissions" {
            return self.broker.run(crate::broker::Task::Permissions).await;
        }
        if action == "traefik-result" {
            return self.route_result(&data).await;
        }
        use crate::local_policy::Feature;
        if action.starts_with("compose-") {
            ensure!(
                self.broker.enabled(),
                crate::language::Msg("server.ops.compose_executor")
            );
            self.require_feature(Feature::ComposeLink).await?;
        }
        match action {
            "access-log-save" if data["settings"]["enabled"] == true => {
                self.require_feature(Feature::Requests).await?
            }
            "save-rule" if data["rule"]["mode"] != "off" => {
                self.require_feature(Feature::AutoDeploy).await?
            }
            "catalog-apply" => self.require_feature(Feature::AppDeploy).await?,
            _ => {}
        }
        if matches!(
            action,
            "access-log"
                | "access-log-full"
                | "access-log-settings"
                | "access-log-save"
                | "access-log-clear"
        ) {
            // Neither raw IPs nor individual access records belong in the
            // general durable operations table.
            return self
                .requests
                .call(&self.db, &self.broker, action, data)
                .await;
        }
        if action == "domain-dns" {
            let _slot = self
                .checks
                .try_acquire()
                .map_err(|error| crate::language::Msg("server.ops.wait").because(error))?;
            let domain = crate::util::hostname(text(&data, "domain")?)?;
            let item = self.deployment(text(&data, "id")?).await?;
            ensure!(
                item.config.domains.iter().any(|d| d == domain)
                    && data
                        .get("release")
                        .is_none_or(|v| v == &item.runtime.release),
                crate::language::Msg("server.ops.domain_changed")
            );
            let routes = if self.broker.enabled() {
                self.broker.run(crate::broker::Task::Routes).await.ok()
            } else {
                None
            };
            return crate::routes::dns_observation(&item, domain, routes.as_ref()).await;
        }
        if action == "monitor-infrastructure" {
            return crate::topology::local(self).await;
        }
        if action == "monitor-sites" {
            if !self.broker.enabled() {
                return Ok(json!([]));
            }
            return self.broker.run(crate::broker::Task::MonitorSites).await;
        }
        if action == "monitor-observe" {
            let site: crate::observation::Site = serde_json::from_value(data["site"].clone())
                .map_err(|error| crate::language::Msg("server.ops.published").because(error))?;
            return Ok(json!(crate::observation::measure(&site).await?));
        }
        if action == "monitor-diagnosis" {
            return crate::diagnosis::diagnose(self, &data).await;
        }
        if action == "app-update-check" {
            let _slot = self
                .checks
                .try_acquire()
                .map_err(|error| crate::language::Msg("server.ops.checking").because(error))?;
            return self
                .broker
                .run(crate::broker::Task::ApplicationUpdate {
                    id: text(&data, "id")?.into(),
                    refresh: data["refresh"] == true,
                    planned_copy: data["planned_copy"] == true,
                })
                .await;
        }
        if action == "software-snapshot" {
            let scheduled = data["defer_if_busy"] == true;
            let _slot = match self.checks.try_acquire() {
                Err(tokio::sync::TryAcquireError::NoPermits) if scheduled => {
                    return Ok(json!({"deferred":"checks"}));
                }
                slot => {
                    slot.map_err(|e| crate::language::Msg("server.ops.disk_busy").because(e))?
                }
            };
            let scan = crate::software::collect(self).await?;
            // Only a refusal before collect may be retried by the scheduler.
            // Keep the executor's payload separate from that signal.
            return Ok(if scheduled {
                json!({"snapshot":scan})
            } else {
                scan
            });
        }
        if action == "dependency-branch-plan" {
            let _slot = self
                .checks
                .try_acquire()
                .map_err(|error| crate::language::Msg("server.ops.project_check").because(error))?;
            return crate::dependency_edit::call(self, false, data).await;
        }
        if action == "source-access" {
            let operation = text(&data, "action")?.to_owned();
            let _slot = self
                .checks
                .try_acquire()
                .map_err(|error| crate::language::Msg("server.ops.project_check").because(error))?;
            let usage = operation == "usage";
            let mut answer = self
                .broker
                .run(crate::broker::Task::SourceAccess {
                    action: operation,
                    data,
                })
                .await?;
            if usage && answer["found"] == true {
                let mut hooks = std::collections::BTreeSet::new();
                for id in answer["instances"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some((project, instance)) = id.split_once(':')
                        && let Some(hook) = self
                            .db
                            .load::<crate::deploy::Hook>(&format!("hook:{project}"))
                            .await?
                        && hook.rule.mode != "off"
                        && let Some(app) = self
                            .db
                            .load::<crate::deploy::Deployment>(&format!("instance:{id}"))
                            .await?
                        && !app.config.repo.is_empty()
                        && (hook.rule.mode != "selected"
                            || hook.rule.branches.contains(&app.config.branch))
                        && (hook.rule.watch.iter().any(|name| name == instance)
                            || (hook.rule.mode != "existing" && app.config.automatic))
                    {
                        hooks.insert(id.to_owned());
                    }
                }
                answer["autodeploy"] = json!(hooks);
            }
            return Ok(answer);
        }
        // A newly generated QR code contains a secret. Do not cache it in operations.
        if action == "template-telegram" {
            return crate::templates::telegram_link(&data);
        }
        // Log downloads must never enter the idempotency table. Generic exports
        // require controller rights on both sides of the agent connection.
        if matches!(action, "log-export" | "service-log-export") {
            let _slot = self
                .exports
                .try_lock()
                .map_err(|error| crate::language::Msg("server.ops.log_busy").because(error))?;
            let target = text(&data, "target")?;
            let mut reader = target.to_owned();
            if action == "service-log-export" {
                ensure!(
                    target.starts_with("docker:") || target.starts_with("systemd:"),
                    crate::language::Msg("server.ops.service_target")
                );
                let selected = if let Some(hash) = data["container"].as_str() {
                    ensure!(
                        target.starts_with("docker:") && crate::docker_inventory::valid_id(hash),
                        crate::language::Msg("server.gateway.container_id")
                    );
                    format!("{target}@{hash}")
                } else {
                    target.into()
                };
                reader = self.log_target(&selected).await?;
            } else {
                ensure!(
                    matches!(target, "server:journal" | "panel:arivo")
                        || target.starts_with("build:"),
                    crate::language::Msg("server.ops.system_log")
                );
            }
            let lines = serde_json::from_value(data["lines"].clone())
                .map_err(|error| crate::language::Msg("server.ops.line_count").because(error))?;
            return self
                .broker
                .run(crate::broker::Task::ExportLogs {
                    target: reader,
                    lines,
                    language: data
                        .get("_arivo_language")
                        .and_then(Value::as_str)
                        .map(|tag| crate::language::resolve("panel", tag))
                        .unwrap_or_else(crate::language::current)
                        .tag()
                        .into(),
                })
                .await;
        }
        if action == "git-push" {
            return self.forwarded_push(&data).await;
        }
        if Self::read_only(action) {
            return self.dispatch(action, data).await;
        }
        self.write_operation(action, data, false).await
    }

    // The local proxy may restart while changing a published port. Give the
    // browser a durable receipt and let it poll without replaying the mutation.
    // Only the explicit project actions admitted by the API can be read here.
    pub(crate) async fn project_result(&self, data: &Value) -> Result<Value> {
        use rusqlite::OptionalExtension;
        let id = text(data, "id")?.to_owned();
        ensure!(
            uuid::Uuid::try_parse(&id).is_ok(),
            crate::language::Msg("server.operation.id")
        );
        let active = self.operations.lock().unwrap().contains_key(&id);
        let row: Option<Option<String>> = self
            .db
            .run(move |c| {
                Ok(c.query_row(
                    "SELECT result FROM operations WHERE id=? AND fingerprint GLOB 'ui:*'",
                    [id],
                    |r| r.get(0),
                )
                .optional()?)
            })
            .await?;
        let Some(value) = row else {
            return Ok(json!({"state":"missing"}));
        };
        Self::public_receipt(value, active)
    }

    // A caller can reconcile only an exact previous routing request. The
    // ordinary project polling endpoint does not accept these fingerprints.
    async fn route_result(&self, query: &Value) -> Result<Value> {
        use rusqlite::OptionalExtension;
        let action = if query["dashboard"] == true {
            "traefik-dashboard-set"
        } else {
            "traefik-apply"
        };
        let payload = &query["payload"];
        let id = text(payload, "request_id")?.to_owned();
        ensure!(
            uuid::Uuid::try_parse(&id).is_ok(),
            crate::language::Msg("server.operation.id")
        );
        let hash = Self::operation_hash(action, payload)?;
        let active = self
            .operations
            .lock()
            .unwrap()
            .get(&id)
            .is_some_and(|p| p.fingerprint == hash);
        let row: Option<Option<String>> = self
            .db
            .run(move |db| {
                Ok(db
                    .query_row(
                        "SELECT result FROM operations WHERE id=? AND fingerprint=?",
                        rusqlite::params![id, hash],
                        |r| r.get(0),
                    )
                    .optional()?)
            })
            .await?;
        Self::public_receipt(row.flatten(), active)
    }

    fn public_receipt(value: Option<String>, active: bool) -> Result<Value> {
        let Some(value) = value else {
            return Ok(json!({"state":if active {"running"}else{"unknown"}}));
        };
        let result: Value = serde_json::from_str(&value)?;
        Ok(if result["unknown"] == true {
            json!({"state":"unknown"})
        } else if let Some(error) = result.get("error") {
            // Re-render the public explanation only. Never return the whole
            // operation record, a recovery hint or a new command on a read.
            if let Some(message) = crate::language::Text::from_server(&result["presentation"]) {
                json!({"state":"failed","error":message.to_string(),"presentation":message})
            } else {
                json!({"state":"failed","error":error})
            }
        } else {
            json!({"state":"done","result":result["ok"]})
        })
    }

    // Internal hub-only lookup. A missing row is not evidence that a
    // mutation never ran. Never disclose a deployment or backup document.
    pub(crate) async fn care_receipt(&self, query: &Value) -> Result<Value> {
        use rusqlite::OptionalExtension;
        let action = text(query, "action")?;
        let data = &query["payload"];
        let key = text(data, "request_id")?.to_owned();
        ensure!(
            matches!(
                action,
                "backup-create"
                    | "backup-verify"
                    | "package-upgrade"
                    | "template-apply"
                    | "deploy"
                    | "placement-deploy"
            ) && uuid::Uuid::try_parse(&key).is_ok(),
            crate::language::Msg("server.ops.maintenance_result")
        );
        // The hub does not keep a copy of the launch configuration. This
        // internal mTLS request can recover only public confirmation fields
        // for the original operation and exact deployment fingerprint.
        let hash = if action == "placement-deploy" {
            let hash = text(data, "fingerprint")?;
            ensure!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                crate::language::Msg("server.ops.placement_receipt")
            );
            hash.to_owned()
        } else {
            Self::operation_hash(action, data)?
        };
        let raw: Option<String> = self
            .db
            .run(move |db| {
                let query = "SELECT result FROM operations
                WHERE id=? AND fingerprint=? AND result IS NOT NULL";
                Ok(db
                    .query_row(query, rusqlite::params![key, hash], |row| row.get(0))
                    .optional()?)
            })
            .await?;
        let Some(raw) = raw else {
            return Ok(json!({"state":"unknown"}));
        };
        let record: Value = serde_json::from_str(&raw)?;
        if record.get("error").is_some() {
            return Ok(
                json!({"state":if record["before_send"]==true{"not_started"}else{"unknown"}}),
            );
        }
        let v = &record["ok"];
        let result = match action {
            "backup-create" => {
                if !crate::backups::confirms_archive(v, field(data, "id")) {
                    return Ok(json!({"state":"unknown"}));
                }
                let mut out = json!({"id":v["id"],"release":v["release"],"snapshot":v["snapshot"]});
                if v["index_pending"] == true {
                    out["index_pending"] = json!(true);
                }
                if v["retention_pending"] == true {
                    out["retention_pending"] = json!(true);
                }
                out
            }
            "backup-verify" => {
                // A stored transport success may lack a data verification
                // receipt. Never promote it to a completed maintenance step.
                if !crate::backups::confirms_restore(
                    v,
                    field(data, "id"),
                    field(data, "snapshot"),
                    None,
                ) {
                    return Ok(json!({"state":"unknown"}));
                }
                let mut out = json!({"item":{"id":v["item"]["id"],"snapshot":v["item"]["snapshot"],
                    "checked":v["item"]["checked"]},"result":{"data_verified":true}});
                if v["item"]["retention_pending"] == true {
                    out["item"]["retention_pending"] = json!(true);
                }
                out
            }
            "package-upgrade" => {
                json!({"scheduled":v["scheduled"],"applied":v["applied"],"unchanged":v["unchanged"],
                "system":{"boot":v["system"]["boot"],"reboot_required":v["system"]["reboot_required"]}})
            }
            "template-apply" => json!({"release":v["release"]}),
            "placement-deploy" => {
                ensure!(
                    v["id"] == text(data, "id")?,
                    crate::language::Msg("server.ops.wrong_receipt")
                );
                let runtime = &v["runtime"];
                json!({"id":v["id"], "runtime":{"release":runtime["release"], "revision":runtime["revision"], "running":runtime["running"]}})
            }
            _ => json!({"runtime":{"release":v["runtime"]["release"]}}),
        };
        Ok(json!({"state":"done","result":result}))
    }

    pub(crate) async fn write_operation(
        &self,
        action: &str,
        data: Value,
        background: bool,
    ) -> Result<Value> {
        let key = text(&data, "request_id")?.to_owned();
        ensure!(
            uuid::Uuid::try_parse(&key).is_ok(),
            crate::language::Msg("server.operation.id")
        );
        // Fleet extracts the authenticated trace before calling us. Compare
        // every remaining field, including nested configuration and the action.
        let hash = Self::operation_hash(action, &data)?;
        let hash = if background {
            format!("ui:{hash}")
        } else {
            hash
        };
        let (reply, _) = broadcast::channel(1);
        let duplicate = {
            let mut active = self.operations.lock().unwrap();
            if let Some(pending) = active.get(&key) {
                ensure!(
                    pending.fingerprint == hash,
                    crate::language::Msg("server.operation.conflict")
                );
                ensure!(
                    action != "ssh-password-apply",
                    crate::language::Msg("server.ops.password_started")
                );
                // The first response can contain a newly issued credential.
                // A concurrent retry must not subscribe to that private reply.
                ensure!(
                    action != "client-issue",
                    crate::language::Msg("server.ops.issuing")
                );
                Some(pending.reply.subscribe())
            } else {
                active.insert(
                    key.clone(),
                    Pending {
                        fingerprint: hash.clone(),
                        reply: reply.clone(),
                    },
                );
                None
            }
        };
        if let Some(mut pending) = duplicate {
            return match pending.recv().await {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(WriteError::Rejected(body))) => Err(crate::problem::from_reply(&body)
                    .unwrap_or_else(|| crate::broker::MissingMutationReply.into())),
                Ok(Err(WriteError::Unknown)) | Err(_) => {
                    Err(crate::broker::MissingMutationReply.into())
                }
            };
        }
        let operation = Operation {
            active: self.operations.clone(),
            id: key.clone(),
        };
        let node = self.clone();
        let action = action.to_owned();
        let (admit, ready) = background.then(tokio::sync::oneshot::channel).unzip();
        let request_id = key.clone();
        // Spawn before the first database await. A lost HTTP response cannot
        // leave a committed reservation without a worker to complete it.
        let worker = tokio::spawn(crate::trace::Trace::current().scope(async move {
            let result = node.execute_once(action, data, key, hash, admit).await;
            // Unregister before sending so a late subscriber cannot miss the
            // only reply. New calls now read the completed record from SQLite.
            drop(operation);
            if reply.receiver_count() > 0 {
                let _ = reply.send(result.as_ref().cloned().map_err(|error| {
                    if error.is::<crate::broker::MissingMutationReply>() {
                        WriteError::Unknown
                    } else {
                        WriteError::Rejected(crate::problem::payload(error, usize::MAX))
                    }
                }));
            }
            result
        }));
        if let Some(ready) = ready
            && ready.await.is_ok()
        {
            return Ok(json!({"accepted":true,"request_id":request_id}));
        }
        worker.await.context(crate::broker::MissingMutationReply)?
    }

    async fn execute_once(
        &self,
        action: String,
        data: Value,
        key: String,
        hash: String,
        admit: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> Result<Value> {
        let id = key.clone();
        let fingerprint = hash.clone();
        let subject = crate::tasks::subject(&action, &data).map(|target| (action.clone(), target));
        let summary = crate::tasks::service_summary(&action, &data);
        let container = data["container"]
            .as_str()
            .filter(|v| crate::docker_inventory::valid_id(v))
            .map(str::to_owned);
        let cached = self
            .db
            .run(move |c| {
                let tx = c.transaction()?;
                if tx.execute(
                    "INSERT OR IGNORE INTO operations(id,ts,fingerprint) VALUES(?,?,?)",
                    rusqlite::params![id, now(), hash],
                )? == 1
                {
                    if let Some((action, target)) = subject {
                        crate::tasks::reserve(&tx, &id, &action, target, container, summary)?;
                    }
                    tx.commit()?;
                    return Ok(None);
                }
                let (prior, result): (String, Option<String>) = tx.query_row(
                    "SELECT fingerprint,result FROM operations WHERE id=?",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                ensure!(
                    prior == hash,
                    crate::language::Msg("server.operation.conflict")
                );
                Ok(Some(serde_json::from_str::<Value>(
                    &result
                        .context(crate::broker::MissingMutationReply)
                        .context(
                            crate::problem::TASK_PENDING.describe(UNKNOWN_RESULT.to_string()),
                        )?,
                )?))
            })
            .await?;
        if let Some(record) = cached {
            ensure!(
                action != "ssh-password-apply",
                crate::language::Msg("server.ops.password_handled")
            );
            ensure!(
                record["unknown"] != true,
                crate::broker::MissingMutationReply
            );
            if let Some(error) = crate::problem::from_reply(&record) {
                return Err(error);
            }
            return Ok(record["ok"].clone());
        }
        if let Some(admit) = admit {
            let _ = admit.send(());
        }
        // Only persist validated identifiers, never request bodies, passwords or Git URLs.
        let target = match action.as_str() {
            "unit-plan" | "unit-apply" => crate::broker::unit(field(&data, "id"))
                .ok()
                .filter(|(k, _)| *k == "systemd")
                .map(|_| field(&data, "id").to_owned()),
            "domain-check" | "retry-https" => crate::util::hostname(field(&data, "domain"))
                .ok()
                .map(str::to_owned),
            "service-control" | "service-config" | "service-restart"
                if field(&data, "id").starts_with("docker:") =>
            {
                crate::broker::unit(field(&data, "id"))
                    .ok()
                    .map(|_| field(&data, "id").to_owned())
            }
            "service-control" | "service-config" | "service-restart" | "bind-domains"
            | "lifecycle" | "remove-instance" | "project-version" | "template-apply"
            | "dependency-apply" => {
                let id = field(&data, "id");
                (id.len() <= 150
                    && id.split(':').count() <= 2
                    && id.split(':').all(|part| crate::util::ident(part).is_ok()))
                .then(|| id.to_owned())
            }
            _ => None,
        };
        // Only these operations perform their entire system mutation via
        // an awaited broker call. No error text or timeout implies non-start.
        let (result, before_send) = if matches!(
            action.as_str(),
            "backup-create" | "backup-verify" | "package-upgrade" | "deploy" | "template-apply"
        ) {
            crate::broker::SENT
                .scope(std::cell::Cell::new(false), async {
                    let result = self.dispatch(&action, data).await;
                    (result, !crate::broker::SENT.with(std::cell::Cell::get))
                })
                .await
        } else {
            (self.dispatch(&action, data).await, false)
        };
        let mut record = match &result {
            Ok(_) if action == "client-issue" => {
                json!({"ok":{"ok":true,"applied":true,"repeat":true}})
            }
            Ok(v) => json!({"ok":v}),
            Err(e) if e.is::<crate::broker::MissingMutationReply>() => {
                if !action.starts_with("backup-")
                    && !matches!(action.as_str(), "deploy" | "lifecycle" | "service-control")
                {
                    let _ = self
                        .db
                        .record_text(
                            "error",
                            Some((target.as_deref().unwrap_or(&action), "owner", "unknown")),
                            crate::language::Msg("server.node_event.missing"),
                        )
                        .await;
                }
                json!({"unknown":true,"error":crate::broker::MissingMutationReply.to_string()})
            }
            Err(e) => {
                // Deploy and lifecycle errors already have an instance-specific entry.
                if crate::trace::Trace::current().reason.is_none() {
                    crate::trace::Trace::failure(&action, e);
                    let label = match action.as_str() {
                        "deploy" => "server.node_event.deploy",
                        "dependency-apply" => "server.node_event.dependency",
                        "preview" => "server.node_event.preview",
                        "lifecycle" => "server.node_event.lifecycle",
                        "remove-instance" => "server.node_event.remove",
                        "service-config" => "server.node_event.service_config",
                        "service-restart" => "server.node_event.service_restart",
                        "service-control" => "server.node_event.service_control",
                        "project-version" => "server.node_event.version",
                        "detect" => "server.node_event.detect",
                        "cleanup-run" => "server.node_event.cleanup",
                        "package-refresh" => "server.node_event.lists",
                        "package-install" => "server.node_event.install",
                        "package-upgrade" => "server.node_event.upgrade",
                        "package-configure" => "server.node_event.configure",
                        "client-issue" | "client-user" | "client-revoke" => {
                            "server.node_event.clients"
                        }
                        "unit-plan" | "unit-apply" => "server.node_event.unit",
                        "linux-account-apply" | "linux-account-delete" => "server.node_event.linux",
                        "ssh-apply" => "server.node_event.temp",
                        "ssh-password-apply" => "server.node_event.password",
                        op if crate::ssh_admin::is_extended(op) => "server.node_event.ssh",
                        "disk-mount" | "disk-mount-plan" => "server.node_event.mount",
                        "disk-scan" | "disk-devices" => "server.node_event.disks",
                        "bind-domains" => "server.node_event.domains",
                        "route-firewall" => "server.node_event.ufw",
                        "ports-apply" | "ports-confirm" | "ports-cancel" | "ports-preview" => {
                            "server.node_event.ports"
                        }
                        "proxy-apply" | "proxy-confirm" | "proxy-cancel" | "proxy-preview" => {
                            "server.node_event.proxy"
                        }
                        "route-save" | "route-delete" | "route-check" | "traefik-apply" => {
                            "server.node_event.route"
                        }
                        "traefik-dashboard-set" => "server.node_event.proxy",
                        "domain-check" => "server.node_event.https",
                        "retry-https" => "server.node_event.retry",
                        "update" => "server.node_event.arivo",
                        "save-storage" => "server.node_event.metrics",
                        "save-cleanup" => "server.node_event.schedule",
                        "save-rule" => "server.node_event.rule",
                        _ => "server.node_event.operation",
                    };
                    let label = crate::language::Msg(label).presentation();
                    let message = match target {
                        Some(id) => crate::language::Text {
                            key: "server.node_event.with_id",
                            args: json!({"label":label,"target":id}),
                        },
                        None => crate::language::Text {
                            key: "server.node_event.failed",
                            args: json!({"label":label}),
                        },
                    };
                    let _ = self.db.record_text("error", None, message).await;
                }
                let mut failure = crate::problem::payload(e, usize::MAX);
                if before_send {
                    failure["before_send"] = json!(true);
                }
                failure
            }
        };
        record["finished"] = json!(now());
        let finished = self.db.finish_operation(key, fingerprint, record).await;
        if result.is_ok()
            || result
                .as_ref()
                .is_err_and(|e| e.is::<crate::broker::MissingMutationReply>())
        {
            finished.context(crate::broker::MissingMutationReply)?;
        } else {
            finished?;
        }
        result
    }
    async fn dispatch(&self, action: &str, data: Value) -> Result<Value> {
        match action {
            "finish-removal" => crate::uninstall::recovery::owner(self, &data).await,
            "compose-links" | "compose-review" | "compose-link" | "compose-draft"
            | "compose-plan" | "compose-unlink" => {
                crate::compose_link::call(self, action, &data).await
            }
            "proxy" if !self.broker.enabled() => Ok(
                json!({"managed":false,"engine":"none","running":false,"routes":[],"sites":[],"conflicts":[]}),
            ),
            "dns-options" => {
                self.broker
                    .run(crate::broker::Task::DnsOptions {
                        id: field(&data, "id").to_owned(),
                    })
                    .await
            }
            "ports" if !self.broker.enabled() => {
                let reason = crate::language::Msg("server.port.executor");
                Ok(
                    json!({"active":false,"listeners":[],"apps":{},"rules":[],"unknown":[],"warnings":[],"reason":reason,"labels":{"reason":reason.presentation()}}),
                )
            }
            "ports"
            | "ports-apply"
            | "ports-preview"
            | "ports-confirm"
            | "ports-cancel"
            | "proxy"
            | "proxy-ca"
            | "proxy-preview"
            | "proxy-apply"
            | "proxy-confirm"
            | "proxy-cancel"
            | "route-save"
            | "route-delete"
            | "route-check"
            | "traefik-routes"
            | "traefik-plan"
            | "traefik-apply"
            | "traefik-dashboard"
            | "traefik-dashboard-set" => {
                // Refresh the private set of external systemd targets after
                // a route edit, including when its reply is lost.
                let _routes = matches!(action, "route-save" | "route-delete" | "traefik-apply")
                    .then(|| self.services.changing());
                if matches!(
                    action,
                    "route-save" | "traefik-apply" | "traefik-dashboard-set"
                ) {
                    // Discovery must run even if a proxy change interrupted
                    // the executor before its first reply.
                    self.db.save("custom-routes", &true).await?;
                }
                let result = self
                    .broker
                    .run(crate::broker::Task::Network {
                        action: action.to_owned(),
                        data,
                    })
                    .await?;
                if matches!(action, "ports-cancel" | "proxy-cancel")
                    || result["outcome"]["confirmed"] == false
                {
                    // The durable outbox is retried by maintenance after any
                    // broker/SQLite interruption; never repeat the mutation.
                    let _ = self.sync_rollbacks().await;
                }
                if matches!(
                    action,
                    "ports-apply"
                        | "ports-confirm"
                        | "proxy-apply"
                        | "proxy-confirm"
                        | "route-save"
                        | "route-delete"
                        | "traefik-apply"
                        | "traefik-dashboard-set"
                ) {
                    self.db
                        .record_text("network", None, crate::netchange::summary(&result))
                        .await?;
                }
                Ok(result)
            }
            "services" | "service-config" | "service-restart" | "service-control"
            | "service-log-read" | "docker-logs" => self.service_call(action, data).await,
            "security" => self.security().await,
            "security-summary" => self.db.security_summary().await,
            "deployment-tasks" if data["recent"] == true => {
                let active = self.operations.lock().unwrap().keys().cloned().collect();
                crate::tasks::recent(&self.db, active, self.tasks.list()).await
            }
            "deployment-tasks" => Ok(json!(self.tasks.list())),
            "disk-overview" | "disk-history" | "disk-scan" | "disk-devices" | "disk-mount-plan"
            | "disk-mount" => crate::disks::call(self, action, data).await,
            "cleanup-policy" | "cleanup-preview" | "save-cleanup" | "cleanup-run" => {
                self.maintenance(action, data).await
            }
            "update-status" => {
                self.broker
                    .run(crate::broker::Task::Update {
                        action: crate::update::Op::Status,
                        track: crate::update::Track::Installed,
                        expected: None,
                        request_id: None,
                    })
                    .await
            }
            "system-update" => {
                let action = serde_json::from_value(data["action"].clone())?;
                let track = crate::update::Track::parse(&data)?;
                if action == crate::update::Op::Apply {
                    let requested = text(&data, "version")?;
                    ensure!(
                        !crate::update::preview(requested) || data["accept_prerelease"] == true,
                        crate::language::Msg("server.ops.prerelease")
                    );
                }
                let result = self
                    .broker
                    .run(crate::broker::Task::Update {
                        action,
                        track,
                        expected: data["version"].as_str().map(str::to_owned),
                        request_id: Some(text(&data, "request_id")?.parse()?),
                    })
                    .await?;
                let write = crate::store::Store::announcement_writer(
                    crate::store::UpdatePage::Panel,
                    None,
                    &crate::language::Text {
                        key: "server.node_event.update",
                        args: json!({"action":field(&data,"action")}),
                    },
                );
                self.db
                    .run(move |db| write(db))
                    .await
                    .context(crate::broker::MissingMutationReply)?;
                Ok(result)
            }
            "domains" => {
                if self.broker.enabled() {
                    self.broker.run(crate::broker::Task::Routes).await
                } else {
                    Ok(json!([]))
                }
            }
            "route-firewall" => {
                let target = text(&data, "target")?;
                let confirmation = data["confirmation"].as_str().map(str::to_owned);
                let result = self
                    .broker
                    .run(crate::broker::Task::RouteFirewall {
                        target: target.into(),
                        confirmation,
                    })
                    .await?;
                if result["applied"] == true {
                    self.db
                        .record_text("network",None,crate::language::Text{
                            key:"server.node_event.allowed",
                            args:json!({"target":target,"ports":result["ports"].to_string(),"ip":field(&result,"ip")})
                        })
                        .await?;
                }
                Ok(result)
            }
            "retry-https" => {
                let domain = crate::util::hostname(text(&data, "domain")?)?;
                ensure!(
                    data["confirm"] == true,
                    crate::language::Msg("server.ops.https")
                );
                let result = self
                    .broker
                    .run(crate::broker::Task::RetryHttps {
                        domain: domain.into(),
                    })
                    .await?;
                if result["ready"] == false {
                    self.db
                        .record_text(
                            "network",
                            None,
                            crate::language::Text {
                                key: "server.node_event.retried",
                                args: json!({"domain":domain}),
                            },
                        )
                        .await?;
                }
                Ok(result)
            }
            "domain-check" => {
                let domain = crate::util::hostname(text(&data, "domain")?)?;
                if data["report"] == true {
                    let item = self.deployment(text(&data, "id")?).await?;
                    ensure!(
                        item.config.domains.iter().any(|d| d == domain)
                            && data["release"] == item.runtime.release,
                        crate::language::Msg("server.ops.binding")
                    );
                }
                if domain.ends_with(".test") {
                    self.broker
                        .run(crate::broker::Task::CheckLocalDomain {
                            domain: domain.into(),
                        })
                        .await
                } else {
                    crate::routes::https_report(domain, false, data["report"] == true).await
                }
            }
            "verify-instance" => {
                let id = text(&data, "id")?.to_owned();
                let release = text(&data, "release")?.to_owned();
                let _lock = self.write_slot().await?;
                let item = self.deployment(&id).await?;
                ensure!(
                    item.runtime.release == release && item.runtime.running,
                    crate::language::Msg("server.ops.new_instance")
                );
                ensure!(
                    !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
                    crate::language::Msg("server.ops.destination")
                );
                if let Some(expected) = data.get("expected_publication") {
                    ensure!(
                        expected
                            == &json!([
                                item.config.domains,
                                item.config.publish,
                                item.config.ports
                            ]),
                        crate::language::Msg("server.ops.addresses_changed")
                    );
                }
                let result = self
                    .broker
                    .run(crate::broker::Task::CheckInstance {
                        id,
                        release,
                        expected_config: item.config_version(),
                    })
                    .await?;
                // Preserve the public boolean contract. Only an internal
                // placement review needs the external-route proof.
                if data["review_external"] == true && data.get("expected_publication").is_some() {
                    return Ok(result);
                }
                Ok(json!(result == true || result["verified"] == true))
            }
            "package-requirements" => crate::deploy_tools::call(self, &data).await,
            "package-list"
            | "package-install-plan"
            | "package-upgrade-plan"
            | "package-configure-plan"
            | "package-refresh"
            | "package-install"
            | "package-upgrade"
            | "package-configure"
            | "package-cancel"
            | "system-boot"
            | "server-reboot" => crate::packages::call(self, action, data).await,
            "backup-status" | "backup-save" | "backup-refresh" | "backup-create"
            | "backup-verify" | "backup-discard" | "backup-trim" => {
                crate::backups::call(self, action, data).await
            }
            "advisories" | "advisory-check" | "advisory-defer" => {
                crate::advisories::call(self, action, &data).await
            }
            "dependency-branch" => crate::dependency_edit::call(self, true, data).await,
            "dependencies" | "dependency-attach" | "dependency-requests" => {
                crate::dependencies::call(self, action, &data).await
            }
            "personal-preview" => crate::personal::source(self, &data).await,
            "code-profiles" => Ok(crate::code_profiles::samples()),
            "templates" | "catalog-status" | "catalog-check" | "catalog-apply"
            | "installed-recipe" => crate::recipes::call(self, action, &data).await,
            "client-list" | "client-plan" | "client-user" | "client-issue" | "client-revoke" => {
                crate::client_access::call(self, action, data).await
            }
            "dependency-plan" | "dependency-apply" | "template-plan" | "template-apply"
            | "source-files" | "port-status" | "project-version" | "bind-domains" | "projects"
            | "preview" | "deploy" | "detect" | "lifecycle" | "remove-instance" | "git-rule"
            | "save-rule" => Box::pin(self.project_call(action, data)).await,
            "storage" => Ok(json!({"minutes":self.db.load::<u32>("flush").await?.unwrap_or(1)})),
            "save-storage" => {
                let minutes = data["minutes"].as_u64().unwrap_or_default();
                ensure!(
                    matches!(minutes, 1 | 5),
                    crate::language::Msg("server.ops.interval_choice")
                );
                self.db.save("flush", &minutes).await?;
                self.db
                    .record_text(
                        "service",
                        None,
                        crate::language::Text {
                            key: "server.node_event.flush",
                            args: json!({"minutes":minutes}),
                        },
                    )
                    .await?;
                Ok(json!(true))
            }
            "overview" => Ok(serde_json::to_value(self.metrics.latest.borrow().as_ref())?),
            "cpu-interval" => self.metrics.interval(&data).await,
            "history" => Ok(serde_json::to_value(
                self.metrics
                    .history(
                        data["series"].as_str().unwrap_or("host"),
                        data["range"].as_i64().unwrap_or(3600),
                    )
                    .await?,
            )?),
            "traffic" => {
                let iface = data["iface"]
                    .as_str()
                    .map(str::to_owned)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| self.metrics.latest.borrow().host.interface.clone());
                if let Some(period) = data["period"].as_str() {
                    self.metrics.traffic_report(iface, period).await
                } else {
                    self.metrics
                        .traffic(iface, data["days"].as_i64().unwrap_or(30))
                        .await
                }
            }
            "linux-accounts"
            | "linux-account-plan"
            | "linux-account-apply"
            | "linux-account-delete" => crate::linux_accounts::call(self, action, data).await,
            op if op.starts_with("ssh-") => crate::ssh_admin::call(self, op, data).await,
            "unit-info" | "unit-plan" | "unit-apply" => {
                crate::systemd::call(self, action, data).await
            }
            "timeline" => crate::timeline::query(self, data).await,
            "events" => {
                let target = data["target"].as_str().map(str::to_owned);
                let kind = data["kind"].as_str().map(str::to_owned);
                if kind.as_deref() == Some("network") {
                    let _ = self.sync_rollbacks().await;
                }
                let events = self
                    .db
                    .event_list(kind, target, 100, data["after"].as_i64())
                    .await?;
                Ok(Value::Array(events))
            }
            "usage" => {
                let size =
                    |name: &str| std::fs::metadata(self.home.join(name)).map_or(0, |m| m.len());
                let fd = std::fs::read_dir("/proc/self/fd")?
                    .count()
                    .saturating_sub(1);
                let status = self.metrics.latest.borrow().clone();
                Ok(
                    json!({"rss":status.rss,"peak":status.peak,"cpu":status.overhead,"overhead":status.overhead,
                        "interval":status.interval,"logical_cpus":status.logical_cpus,"cpu_limit":status.cpu_limit,
                        "fd":fd,"db":size("arivo.sqlite"),"wal":size("arivo.sqlite-wal"),
                        "subscribers":self.metrics.latest.receiver_count(),"version":env!("CARGO_PKG_VERSION"),
                        "sampled":status.ts,"ts":now(),"broker":self.broker.enabled()}),
                )
            }
            _ => bail!(
                crate::problem::UNKNOWN_OPERATION
                    .localized(crate::language::Msg("server.account.operation"))
            ),
        }
    }
}

#[cfg(test)]
#[path = "../tests/cases/node_operations.rs"]
mod node_operations;
