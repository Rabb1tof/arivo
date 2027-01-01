//! Private per-agent stream. Each transfer keeps one executor process on each
//! side for its lifetime. Chunk traffic uses the existing authenticated mTLS
//! channel and never passes through the HTTP operations table.
use super::{Fleet, Node};
use crate::{
    broker::{self, Task},
    util::text,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    net::UnixStream,
    sync::{Mutex, OwnedSemaphorePermit},
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Session {
    job: Uuid,
    stream: UnixStream,
    last: Instant,
    dirty: Arc<AtomicBool>,
    _permit: OwnedSemaphorePermit,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.dirty.store(true, Ordering::Release);
    }
}
#[derive(Default, Clone)]
pub(crate) struct Tunnel(Arc<Mutex<Option<Session>>>);

impl Tunnel {
    pub(crate) const TRANSFER_UPGRADE: crate::language::Msg =
        crate::language::Msg("server.backup.transfer_upgrade");

    pub(crate) async fn check_transfer(fleet: &Fleet, server: &str) -> Result<()> {
        if server != "local" {
            ensure!(
                fleet.device(server).await?.control,
                crate::language::Msg("server.agent.observe")
            );
            let link = fleet.link(server).await?;
            Self::require_version(&link.version)?;
            ensure!(link.operation_protocol >= 2, Self::TRANSFER_UPGRADE);
        }
        Ok(())
    }

    pub(crate) fn require_version(version: &str) -> Result<()> {
        ensure!(
            Fleet::at_least(version, (0, 18, 0)),
            crate::language::Msg("server.backup.agent_version")
        );
        Ok(())
    }

    pub(crate) async fn request(
        &self,
        node: &Node,
        fleet: &Fleet,
        server: &str,
        job: &str,
        op: &str,
        data: Value,
    ) -> Result<Value> {
        let mut frame = json!({"job":job,"op":op,"data":data});
        if server == "local" {
            return self.dispatch(node, frame).await;
        }
        ensure!(
            fleet.device(server).await?.control,
            crate::language::Msg("server.agent.observe")
        );
        let link = fleet.link(server).await?;
        // Check the actual connection used for this frame, including after
        // a reconnect during preflight. This path does not use Fleet::call.
        Self::require_version(&link.version)?;
        let source = if op == "import" {
            &frame["data"]["source"]
        } else {
            &frame["data"]
        };
        if source["long_exports"] == true || source.get("registry_manifests").is_some() {
            ensure!(link.operation_protocol >= 2, Self::TRANSFER_UPGRADE);
        }
        if frame["data"]["custom_logging"] == true
            || frame["data"]["source"]["custom_logging"] == true
        {
            ensure!(
                crate::containers::logs::supported(&link.version),
                crate::language::Msg("server.backup.log_rotation")
            );
        }
        frame["_arivo_request"] = json!(crate::trace::Trace::current());
        link.request("transfer-data", &frame).await
    }

    pub(super) async fn dispatch(&self, node: &Node, mut frame: Value) -> Result<Value> {
        let job = Uuid::parse_str(text(&frame, "job")?)
            .map_err(|e| crate::language::Msg("server.backup.migration_id").because(e))?;
        let data = frame["data"].take();
        let op = text(&frame, "op")?;
        if op == "ping" {
            return Ok(json!(crate::util::digest(text(&data, "sample")?)));
        }
        let mut session = self.0.lock().await;
        if matches!(op, "source" | "destination" | "warm" | "export" | "import") {
            ensure!(
                session.is_none(),
                crate::language::Msg("server.backup.in_progress")
            );
            let permit = {
                let _sync = node.background_sync.lock().await;
                node.jobs
                    .clone()
                    .try_acquire_owned()
                    .map_err(|e| crate::language::Msg("server.backup.node_busy").because(e))?
            };
            let task = Task::Migration {
                operation: op.into(),
                data,
            };
            if !matches!(op, "export" | "import") {
                return node.broker.run(task).await;
            }
            node.sync_instances.store(true, Ordering::Release);
            let (response, stream) = node.broker.open(task).await?;
            *session = Some(Session {
                job,
                stream,
                last: Instant::now(),
                dirty: node.sync_instances.clone(),
                _permit: permit,
            });
            let weak = Arc::downgrade(&self.0);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    let Some(state) = weak.upgrade() else { break };
                    let mut guard = state.lock().await;
                    let Some(live) = guard.as_ref() else { break };
                    if live.job != job {
                        break;
                    }
                    if live.last.elapsed() > Duration::from_secs(135) {
                        *guard = None;
                        break;
                    }
                }
            });
            return Ok(response);
        }
        ensure!(
            session.as_ref().is_some_and(|s| s.job == job),
            crate::language::Msg("server.backup.active")
        );
        // A cancelled or failed RPC drops the socket. The source executor
        // then resumes the instance unless cutover had already been armed.
        let mut live = session
            .take()
            .ok_or(crate::language::Msg("server.backup.job_missing"))?;
        let msg = serde_json::to_vec(&json!({"op":op,"data":data}))?;
        broker::write_packet(&mut live.stream, &msg).await?;
        let mut answer = broker::read_reply(&mut live.stream, Duration::from_secs(7400)).await?;
        if let Some(error) = answer["error"].as_str() {
            bail!("{error}")
        }
        if !matches!(op, "commit" | "cancel" | "finish") {
            live.last = Instant::now();
            *session = Some(live);
        } else {
            // End the executor session first. This releases the write permit
            // and marks the manifests dirty. Project views also consult the
            // service inventory, which may still reflect the opposite state
            // on both nodes until periodic discovery runs.
            drop(live);
            drop(session);
            if let Err(error) = node.refresh_services().await {
                // A failed refresh cannot undo an acknowledged cutover.
                crate::trace::Trace::failure("migration-inventory", &error);
            }
        }
        Ok(answer["data"].take())
    }
}
