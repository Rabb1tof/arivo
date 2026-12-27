//! A signed push is accepted durably before any background work. The queue
//! contains the routing identifiers and revision only, never provider secrets,
//! headers, request bodies, build commands or environment variables.
use super::*;
use crate::{store, trace::Trace};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
struct Pending {
    id: String,
    project: String,
    hook: String,
    rule: String,
    source: String,
    branch: String,
    revision: String,
    created: i64,
}

impl Pending {
    fn new(hook: &Hook, branch: String, repo: &str, revision: String) -> Result<Self> {
        Ok(Self {
            id: digest(format!("{}\n{repo}\n{branch}\n{revision}", hook.id)),
            project: hook.project.clone(),
            hook: hook.id.clone(),
            rule: digest(serde_json::to_vec(&hook.rule)?),
            source: digest(repo.trim_end_matches(".git")),
            branch,
            revision,
            created: now(),
        })
    }

    fn key(&self) -> String {
        format!("pending-push:{}", self.id)
    }
}

impl Node {
    // Drop automation in the same transaction as the cached instance, also on
    // recovery from the executor's tombstone. A later project with the same
    // name must never inherit the old webhook or its queued pushes.
    pub(super) async fn forget_instance(&self, item: &Deployment) -> Result<()> {
        let project = item.config.project.clone();
        let instance = item.config.instance.clone();
        let id = item.config.id();
        self.db.run(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM kv WHERE k=?", [format!("instance:{id}")])?;
            let hook_key = format!("hook:{project}");
            let git_remains: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM kv WHERE k GLOB 'instance:*'
                 AND json_extract(v,'$.config.project')=? AND json_extract(v,'$.config.repo') <> '')",
                [&project], |row| row.get(0),
            )?;
            if !git_remains {
                tx.execute("DELETE FROM kv WHERE k=?", [hook_key])?;
                tx.execute("DELETE FROM kv WHERE k GLOB 'pending-push:*' AND json_extract(v,'$.project')=?", [&project])?;
            } else if let Some(mut hook) = store::get::<Hook>(&tx, &hook_key)? {
                hook.rule.watch.retain(|name| name != &instance);
                if hook.rule.mode == "existing" && hook.rule.watch.is_empty() {
                    hook.rule.mode = "off".into();
                }
                store::put(&tx, &hook_key, &hook)?;
            }
            tx.commit()?;
            Ok(())
        }).await
    }

    pub async fn webhook(
        &self,
        key: &str,
        h: &axum::http::HeaderMap,
        bytes: &[u8],
    ) -> Result<Value> {
        let hook = self
            .db
            .list::<Hook>("hook:")
            .await?
            .into_iter()
            .find(|h| h.id == key)
            .context("Неизвестный webhook")?;
        let (branch, repo, revision) = verify_push(&hook, h, bytes)?;
        check_repo(&repo)?;
        // A proposed dependency update must never turn into a deployment,
        // even for another project with an "all branches" webhook.
        if crate::dependency_edit::reserved(&branch) {
            return Ok(json!({"updated":0,"ignored":true}));
        }
        let job = Pending::new(&hook, branch, &repo, revision)?;
        let key = job.key();
        let duplicate = self
            .db
            .run(move |c| {
                let tx = c.transaction()?;
                if tx.execute(
                    "INSERT OR IGNORE INTO operations(id,ts,fingerprint) VALUES(?,?,?)",
                    rusqlite::params![format!("push:{}", job.id), job.created, job.id],
                )? == 0
                {
                    let pending = store::get::<Pending>(&tx, &job.key())?.is_some();
                    return Ok(Some(json!({"updated":0,"duplicate":true,"queued":pending})));
                }
                let count: i64 = tx.query_row(
                    "SELECT count(*) FROM kv WHERE k GLOB 'pending-push:*'",
                    [],
                    |row| row.get(0),
                )?;
                ensure!(count < 32, "Очередь автодеплоя заполнена");
                store::put(&tx, &job.key(), &job)?;
                tx.commit()?;
                Ok(None)
            })
            .await?;
        if let Some(reply) = duplicate {
            return Ok(reply);
        }
        let node = self.clone();
        let worker = tokio::spawn(Trace::current().scope(async move {
            match node.process_push(&key).await {
                Ok(reply) => reply,
                Err(_) if matches!(node.db.load::<Pending>(&key).await, Ok(None)) => {
                    json!({"failed":true})
                }
                Err(_) => json!({"queued":true}),
            }
        }));
        // Preserve the immediate result for short operations. Dropping the
        // handle on timeout or HTTP disconnect does not cancel the deployment.
        match tokio::time::timeout(Duration::from_secs(5), worker).await {
            Ok(Ok(reply)) => Ok(reply),
            _ => Ok(json!({"queued":true})),
        }
    }

    async fn process_push(&self, key: &str) -> Result<Value> {
        let _slot = self.jobs.acquire().await?;
        let Some(job) = self.db.load::<Pending>(key).await? else {
            return Ok(json!({"updated":0,"duplicate":true}));
        };
        // An executor operation from before a restart may still be finishing.
        // Leave the job pending if the authoritative snapshot is unavailable.
        self.sync_instances_locked().await?;
        let hook = self
            .db
            .load::<Hook>(&format!("hook:{}", job.project))
            .await?;
        let result = async {
            let hook = hook.context("Подключение Git удалено")?;
            ensure!(
                hook.id == job.hook && digest(serde_json::to_vec(&hook.rule)?) == job.rule,
                "Правило автодеплоя изменилось"
            );
            ensure!(now() - job.created < 7 * 86400, "Событие Git устарело");
            self.push_locked(&hook, &job.branch, &job.source, &job.revision)
                .await
        }
        .await;
        let failed = result.is_err();
        self.db
            .run(move |c| {
                let tx = c.transaction()?;
                tx.execute("DELETE FROM kv WHERE k=?", [job.key()])?;
                if failed {
                    tx.execute(
                        "DELETE FROM operations WHERE id=?",
                        [format!("push:{}", job.id)],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        if failed {
            let _ = self.db.audit("error", "Автодеплой Git не завершён").await;
        }
        result
    }

    pub(crate) async fn resume_pushes(&self) -> Result<()> {
        if self.jobs.available_permits() == 0 {
            return Ok(());
        }
        let mut pending = self.db.list::<Pending>("pending-push:").await?;
        if pending.is_empty() {
            return Ok(());
        }
        pending.sort_by_key(|job| job.created);
        let node = self.clone();
        tokio::spawn(async move {
            for job in pending {
                if node.process_push(&job.key()).await.is_err() {
                    eprintln!("Arivo: не удалось завершить отложенный автодеплой");
                }
            }
        });
        Ok(())
    }
}
