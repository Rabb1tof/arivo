//! A signed push is accepted durably before any background work. The queue
//! contains the routing identifiers and revision only, never provider secrets,
//! headers, request bodies, build commands or environment variables.
use super::*;
use crate::{store, trace::Trace};
use rusqlite::OptionalExtension;
use std::time::Duration;

// An SSH clone endpoint can be on a different port or even a different
// host from the web UI. Only use the pair from an authenticated event.
// Never infer a private installation's SSH prefix or drop a non-default port.
fn canonical(repo: &str) -> Result<url::Url> {
    let expanded;
    let repo = if let Some(path) = repo.strip_prefix("git@") {
        let (host, rest) = path
            .split_once(':')
            .ok_or(crate::language::Msg("server.deploy.ssh_url"))?;
        ensure!(
            !host.is_empty() && !host.contains(['/', '@']) && !rest.starts_with('/'),
            crate::language::Msg("server.deploy.ssh_url")
        );
        expanded = format!("ssh://git@{host}/{rest}");
        &expanded
    } else {
        repo
    };
    check_repo(repo)?;
    let mut address = url::Url::parse(repo)?;
    if address.scheme() == "ssh" && address.port() == Some(22) {
        address
            .set_port(None)
            .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.deploy.ssh_port")))?;
    }
    let path = address.path().strip_suffix('/').unwrap_or(address.path());
    let path = path.strip_suffix(".git").unwrap_or(path).to_owned();
    ensure!(
        path.len() > 1 && !path.contains("//"),
        crate::language::Msg("server.deploy.git_path")
    );
    address.set_path(&path);
    Ok(address)
}

pub(super) fn fingerprint(repo: &str) -> Result<String> {
    Ok(digest(canonical(repo)?.as_str()))
}

pub(super) fn ssh_alias(https: &str, ssh: Option<&str>, namespace: Option<&str>) -> Option<String> {
    let web = canonical(https).ok()?;
    if web.scheme() != "https" {
        return None;
    }
    let address = match ssh.filter(|s| !s.is_empty()) {
        Some(raw) => canonical(raw).ok()?,
        None if matches!(web.host_str(), Some("github.com" | "gitlab.com"))
            && web.port().is_none() =>
        {
            url::Url::parse(&format!("ssh://git@{}{}", web.host_str()?, web.path())).ok()?
        }
        None => return None,
    };
    if address.scheme() != "ssh" {
        return None;
    }
    if web.path() != address.path() {
        let suffix =
            namespace.filter(|s| s.contains('/') && !s.starts_with('/') && !s.ends_with('/'))?;
        let suffix = format!("/{suffix}");
        if !web.path().ends_with(&suffix) || !address.path().ends_with(&suffix) {
            return None;
        }
    }
    Some(digest(address.as_str()))
}

#[derive(Serialize, Deserialize)]
struct Pending {
    id: String,
    #[serde(default)]
    receipt: String,
    project: String,
    hook: String,
    rule: String,
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh_source: Option<String>,
    branch: String,
    revision: String,
    created: i64,
}

impl Pending {
    fn new(
        hook: &Hook,
        branch: String,
        repo: &str,
        revision: String,
        ssh_source: Option<String>,
        headers: &axum::http::HeaderMap,
    ) -> Result<Self> {
        let source = fingerprint(repo)?;
        let delivery = if headers.get("x-github-event").is_some_and(|v| v == "push") {
            [
                "x-github-delivery",
                "x-gitea-delivery",
                "x-forgejo-delivery",
            ]
            .into_iter()
            .find_map(|k| headers.get(k))
        } else {
            ["x-gitlab-event-uuid", "x-gitlab-webhook-uuid"]
                .into_iter()
                .find_map(|k| headers.get(k))
        };
        // A provider delivery is stable across retries, even when the branch
        // has moved since then. Without that ID remember only the most recent
        // target of this branch: A→B, B→C and C→B are three distinct events.
        let receipt = if let Some(value) = delivery {
            let code = value.to_str()?;
            ensure!(
                !code.is_empty()
                    && code.len() <= 128
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
                crate::language::Msg("server.deploy.delivery_id")
            );
            format!("push-event:{}", digest(format!("{}\n{code}", hook.id)))
        } else {
            format!(
                "push-branch:{}",
                digest(format!("{}\n{source}\n{branch}", hook.id))
            )
        };
        Ok(Self {
            id: digest(format!("{receipt}\n{source}\n{branch}\n{revision}")),
            receipt,
            project: hook.project.clone(),
            hook: hook.id.clone(),
            rule: digest(serde_json::to_vec(&hook.rule)?),
            source,
            ssh_source,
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
        let lineage = item.runtime.lineage().to_owned();
        self.db.run(move |c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM kv WHERE k=?", [format!("instance:{id}")])?;
            crate::backups::detach_jobs(&tx, "local", &id, &lineage)?;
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
            .context(crate::language::Msg("server.deploy.webhook"))?;
        let (branch, repo, revision, ssh_source) = verify_push(&hook, h, bytes)?;
        check_repo(&repo)?;
        // A proposed dependency update must never turn into a deployment,
        // even for another project with an "all branches" webhook.
        if crate::dependency_edit::reserved(&branch) {
            return Ok(json!({"updated":0,"ignored":true}));
        }
        let job = Pending::new(&hook, branch, &repo, revision, ssh_source, h)?;
        let key = job.key();
        let duplicate = self
            .db
            .run(move |c| {
                let tx = c.transaction()?;
                let previous = tx
                    .query_row(
                        "SELECT fingerprint FROM operations WHERE id=?",
                        [&job.receipt],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?;
                let pending = store::get::<Pending>(&tx, &job.key())?.is_some();
                if previous.as_ref() == Some(&job.id) || pending {
                    return Ok(Some(json!({"updated":0,"duplicate":true,"queued":pending})));
                }
                ensure!(
                    previous.is_none() || job.receipt.starts_with("push-branch:"),
                    crate::language::Msg("server.deploy.delivery_conflict")
                );
                tx.execute(
                    "INSERT INTO operations(id,ts,fingerprint) VALUES(?,?,?)
                     ON CONFLICT(id) DO UPDATE SET ts=excluded.ts,fingerprint=excluded.fingerprint",
                    rusqlite::params![job.receipt, job.created, job.id],
                )?;
                let count: i64 = tx.query_row(
                    "SELECT count(*) FROM kv WHERE k GLOB 'pending-push:*'",
                    [],
                    |row| row.get(0),
                )?;
                ensure!(count < 32, crate::language::Msg("server.deploy.queue"));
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
            let hook = hook.context(crate::language::Msg("server.deploy.connection_gone"))?;
            ensure!(
                hook.id == job.hook && digest(serde_json::to_vec(&hook.rule)?) == job.rule,
                crate::language::Msg("server.deploy.rule")
            );
            ensure!(
                now() - job.created < 7 * 86400,
                crate::language::Msg("server.deploy.event")
            );
            self.push_locked(
                &hook,
                &job.branch,
                &job.source,
                job.ssh_source.as_deref(),
                &job.revision,
            )
            .await
        }
        .await;
        let failed = result.is_err();
        self.db
            .run(move |c| {
                let tx = c.transaction()?;
                tx.execute("DELETE FROM kv WHERE k=?", [job.key()])?;
                if failed {
                    let key = if job.receipt.is_empty() {
                        format!("push:{}", job.id)
                    } else {
                        job.receipt
                    };
                    // A failed older delivery cannot clear the nonce of a
                    // newer target already queued for the same branch.
                    tx.execute(
                        "DELETE FROM operations WHERE id=? AND fingerprint=?",
                        rusqlite::params![key, job.id],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        if failed {
            let _ = self
                .db
                .record_text("error", None, crate::language::Msg("server.node_event.git"))
                .await;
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
                    eprintln!("Arivo: could not finish deferred automatic deployment");
                }
            }
        });
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test]
async fn removing_instance_detaches_only_its_backup_history_in_the_same_transaction() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let db = store::Store::open(std::path::Path::new(":memory:"))?;
    let node = Node::new(db.clone(), temp.path().to_owned(), None);
    let item: Deployment = serde_json::from_value(json!({
        "config":{"project":"demo","instance":"prod","service":"web","method":"compose","source":"compose.yaml"},
        "runtime":{"release":"b".repeat(32),"lineage":"a".repeat(32),"running":true,"targets":["docker:web"],"revision":"","changed":42}
    }))?;
    let app_key = "instance:demo:prod";
    db.save(app_key, &item).await?;
    let current = json!({"action":"backup","targets":["local"],"instance":"demo:prod","revision":4,
        "paused":false,"backup":{"lineage":"a".repeat(32),"release":"a".repeat(32),"destination":"d".repeat(64),"running":true}});
    db.save("job:current", &current).await?;
    for (name, key, value) in [
        ("sibling", "instance", json!("demo:test")),
        ("remote", "targets", json!(["agent"])),
        ("other", "action", json!("inventory")),
    ] {
        let mut other = current.clone();
        other[key] = value;
        db.save(&format!("job:{name}"), &other).await?;
    }
    db.run(|c| {
        c.execute_batch("CREATE TRIGGER reject_pause BEFORE UPDATE ON kv WHEN OLD.k='job:current' BEGIN SELECT RAISE(FAIL,'fixture'); END;")?;
        Ok(())
    }).await?;
    assert!(node.forget_instance(&item).await.is_err());
    assert!(db.load::<Deployment>(app_key).await?.is_some());
    assert_eq!(db.load::<Value>("job:current").await?.unwrap(), current);
    db.run(|c| {
        c.execute_batch("DROP TRIGGER reject_pause")?;
        Ok(())
    })
    .await?;
    node.forget_instance(&item).await?;
    assert!(db.load::<Deployment>(app_key).await?.is_none());
    let paused = db.load::<Value>("job:current").await?.unwrap();
    assert!(paused["paused"] == true && paused["revision"] == 5 && paused["backup"].is_null());
    for name in ["sibling", "remote", "other"] {
        assert_eq!(
            db.load::<Value>(&format!("job:{name}")).await?.unwrap()["paused"],
            false
        );
    }
    let mut replacement = current.clone();
    replacement["backup"]["lineage"] = json!("f".repeat(32));
    db.save("job:current", &replacement).await?;
    db.run(|c| {
        crate::backups::detach_jobs(c, "local", "demo:prod", &"a".repeat(32))?;
        crate::backups::detach_jobs(c, "agent", "demo:prod", &"a".repeat(32))
    })
    .await?;
    assert_eq!(db.load::<Value>("job:current").await?.unwrap(), replacement);
    assert_eq!(
        db.load::<Value>("job:remote").await?.unwrap()["paused"],
        true
    );
    Ok(())
}
