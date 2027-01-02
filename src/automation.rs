//! Hub-only orchestration. Persist the issuing account and its generation,
//! never a bearer, password, session, or a copy of effective permissions.
use super::{Web, command, target};
use crate::{
    keys::Key,
    now,
    permission::{self, Mode, Policy},
    trace::Trace,
    util::{digest, field, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

#[path = "care.rs"]
mod care;
#[path = "profiles.rs"]
mod profiles;
#[path = "triggers.rs"]
mod triggers;

pub(in crate::api) use triggers::{Proposal, check_proposal, decision_result, verify_restart};

#[derive(Serialize, Deserialize, Clone)]
pub(in crate::api) struct Origin {
    member: Option<Uuid>,
    // Re-check the complete assignment that authorized the operation. In
    // particular, a group must not borrow targets from the personal grant.
    #[serde(default)]
    source: Option<Uuid>,
    generation: u64,
    key: bool,
    owner: bool,
    name: String,
}
impl Origin {
    pub(in crate::api) fn delegated(
        id: Uuid,
        generation: u64,
        key: bool,
        name: String,
        source: Option<Uuid>,
    ) -> Self {
        Self {
            member: Some(id),
            source,
            generation,
            key,
            owner: false,
            name,
        }
    }
    async fn policy(&self, s: &Web) -> Result<Option<Policy>> {
        let Some(id) = self.member else {
            ensure!(
                self.owner && !self.key,
                crate::language::Msg("server.automation.owner")
            );
            return Ok(None);
        };
        let (version, owner, policy) = if self.key {
            let k = Key::active(&s.node.db, id).await?;
            (k.version, false, k.policy)
        } else {
            let m = s.auth.member(id).await?;
            (
                m.version,
                m.role == "owner",
                m.assignment(self.source)?.clone(),
            )
        };
        ensure!(
            version == self.generation && owner == self.owner,
            crate::language::Msg("server.automation.author_changed")
        );
        Ok((!owner).then_some(policy))
    }
    fn manages(&self, other: &Self) -> bool {
        self.owner
            || (self.member == other.member
                && self.key == other.key
                && self.generation == other.generation)
    }
}

fn check(
    policy: Option<&Policy>,
    scope: &str,
    name: &str,
    node: &str,
    data: &Value,
) -> Result<Mode> {
    let Some(policy) = policy else {
        return Ok(Mode::Allow);
    };
    let op =
        permission::lookup(scope, name).ok_or(crate::language::Msg("server.automation.right"))?;
    let resource = permission::resource(op, data)?;
    ensure!(
        policy.permits(node, ""),
        crate::language::Msg("server.automation.access")
    );
    let mode = policy.check(op, node, &resource, data)?;
    ensure!(
        op.right != "read" || mode == Mode::Allow,
        crate::language::Msg("server.automation.read_confirm")
    );
    Ok(mode)
}
// The normal project list applies resource-specific rules after loading
// inventory. Internal commands bypass that view, so enforce them here too.
fn project_visible(policy: &Policy, node: &str, id: &str) -> bool {
    policy.permits(node, id)
        && permission::lookup("node", "projects")
            .is_some_and(|op| policy.mode_for(op, node, id) == Mode::Allow)
}

fn host_name(host: &Value) -> String {
    [
        field(host, "name"),
        field(&host["snapshot"]["host"], "name"),
        field(host, "id"),
    ]
    .into_iter()
    .find(|name| !name.trim().is_empty())
    .unwrap_or("—")
    .chars()
    .take(80)
    .collect()
}
fn named(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.chars().count() <= 80
            && !name.chars().any(|c| c.is_control()),
        crate::language::Msg("server.automation.name")
    );
    Ok(())
}
fn instance(id: &str) -> bool {
    id.split_once(':').is_some_and(|(project, instance)| {
        crate::deploy::slug(project) && crate::deploy::slug(instance)
    })
}
fn uuid(data: &Value) -> Result<Uuid> {
    Uuid::parse_str(text(data, "id")?)
        .map_err(|e| crate::language::Msg("server.automation.record").because(e))
}
fn unique<T: Ord>(list: &[T], max: usize) -> bool {
    list.len() <= max && list.iter().collect::<BTreeSet<_>>().len() == list.len()
}
pub(in crate::api) fn handles(action: &str) -> bool {
    action.starts_with("profile-") || action.starts_with("trigger-") || action.starts_with("care-")
}
pub(in crate::api) async fn owner(
    s: &Web,
    grant: &super::super::Grant,
    action: &str,
    data: Value,
) -> Result<Value> {
    let generation = if let Some(id) = grant.member {
        let m = s.auth.member(id).await?;
        ensure!(m.role == "owner", crate::language::Msg("server.team.owner"));
        m.version
    } else {
        0
    };
    let who = Origin {
        member: grant.member,
        source: None,
        generation,
        key: false,
        owner: true,
        name: grant.owner.clone(),
    };
    call(s, who, action, data).await
}
pub(in crate::api) async fn authorize(
    s: &Web,
    p: &Policy,
    origin: &Origin,
    action: &str,
    data: &Value,
) -> Result<()> {
    if action.starts_with("profile-") {
        profiles::authorize(s, p, origin, action, data).await
    } else if action.starts_with("trigger-") {
        triggers::authorize(s, p, origin, action, data).await
    } else {
        care::authorize(s, p, origin, action, data).await
    }
}
pub(in crate::api) async fn decision(
    s: &Web,
    action: &str,
    data: &Value,
    details: &mut Value,
    labels: &mut crate::review_text::ReviewText,
) -> Result<()> {
    if action.starts_with("profile-") {
        profiles::describe(s, action, data, details, labels).await
    } else if action.starts_with("trigger-") {
        triggers::describe(s, action, data, details, labels).await
    } else {
        care::describe(s, action, data, details, labels).await
    }
}
pub(in crate::api) async fn call(
    s: &Web,
    source: Origin,
    action: &str,
    data: Value,
) -> Result<Value> {
    if action.starts_with("profile-") {
        profiles::call(s, source, action, data).await
    } else if action.starts_with("trigger-") {
        triggers::call(s, source, action, data).await
    } else {
        care::call(s, source, action, data).await
    }
}
pub(super) async fn schedules(s: &Web) -> Result<Vec<Value>> {
    care::schedules(s).await
}

pub(super) fn tick(s: &Web) {
    care::kick(s);
    let s = s.clone();
    tokio::spawn(Trace::current().scope(async move {
        if let Err(e) = triggers::evaluate(&s).await {
            let _ = s
                .node
                .db
                .record_text(
                    "error",
                    None,
                    crate::language::Text {
                        key: "server.node_event.triggers",
                        args: json!({"message":crate::problem::short_detail(&e,240)}),
                    },
                )
                .await;
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        metrics::{Host, Snapshot, Usage},
        node::Node,
        software::{Component, Inventory},
        store::Store,
    };
    use tokio::time::{Duration, sleep};

    #[tokio::test]
    async fn private_receipts_match_the_whole_command_and_redact_result_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("receipts.sqlite"))?;
        let node = Node::new(db.clone(), dir.path().to_owned(), None);
        assert!(permission::lookup("node", "care-receipt").is_none());
        let snapshot = "b".repeat(64);
        for (action, expected) in [
            ("deploy", json!({"runtime":{"release":"next"}})),
            ("template-apply", json!({"release":"next"})),
            (
                "backup-create",
                json!({"id":"shop:prod","release":"next","snapshot":snapshot}),
            ),
            (
                "backup-verify",
                json!({"item":{"id":"shop:prod","snapshot":snapshot,"checked":12},"result":{"data_verified":true}}),
            ),
        ] {
            let key = Uuid::new_v4().to_string();
            let mut payload = json!({"request_id":key,"id":"shop:prod"});
            if action == "backup-verify" {
                payload["snapshot"] = json!(snapshot);
            }
            let hash = digest(serde_json::to_vec(&(action, &payload))?);
            let record = json!({"ok":{"id":"shop:prod","release":"next","snapshot":snapshot,
                "env":{"PASSWORD":"never-return"},"runtime":{"release":"next","private":"never-return"},
                "result":{"data_verified":true,"private":"never-return"},
                "item":{"id":"shop:prod","snapshot":snapshot,"checked":12,"password":"never-return"}}});
            db.run(move |c| {
                c.execute(
                    "INSERT INTO operations(id,ts,fingerprint,result) VALUES(?,?,?,?)",
                    rusqlite::params![key, now(), hash, record.to_string()],
                )?;
                Ok(())
            })
            .await?;
            let mut query = json!({"action":action,"payload":payload});
            let receipt = node.care_receipt(&query).await?;
            assert_eq!(receipt, json!({"state":"done","result":expected}));
            if matches!(action, "backup-create" | "backup-verify") {
                let id = field(&query["payload"], "request_id").to_owned();
                let path = if action == "backup-create" {
                    "$.ok.snapshot"
                } else {
                    "$.ok.item.checked"
                };
                db.run(move |db| {
                    db.execute(
                        "UPDATE operations SET result=json_remove(result, ?) WHERE id=?",
                        rusqlite::params![path, id],
                    )?;
                    Ok(())
                })
                .await?;
                assert_eq!(node.care_receipt(&query).await?, json!({"state":"unknown"}));
            }
            query["payload"]["id"] = json!("other:prod");
            assert_eq!(node.care_receipt(&query).await?, json!({"state":"unknown"}));
            query["action"] = json!("settings");
            assert!(node.care_receipt(&query).await.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn scheduler_evaluates_fresh_disk_and_update_signals_without_any_installer() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("panel.sqlite"))?;
        let node = Node::new(db.clone(), dir.path().to_owned(), None);
        let fleet = crate::fleet::Fleet::new(db.clone());
        let listen = "127.0.0.1:0".parse()?;
        let s = Web {
            listen,
            access: crate::access::Access::new(&node, listen, None, false, None, None).await?,
            rollout: crate::rollout::Rollout::new(node.clone(), fleet.clone()),
            auth: crate::auth::Auth::new(db.clone()),
            node,
            fleet,
            placements: Default::default(),
            notify: Default::default(),
            connections: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            assets: Default::default(),
            dashboards: Default::default(),
            streams: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            transition: tokio::sync::watch::channel(None).0,
            control: Default::default(),
            maintenance: Default::default(),
        };
        s.node
            .metrics
            .latest
            .send_replace(std::sync::Arc::new(Snapshot {
                host: Host {
                    name: "fixture".into(),
                    capacity: 1_000_000_000,
                    ..Default::default()
                },
                ts: now(),
                free: 150_000_000,
                usage: Usage {
                    disk: Some(850_000_000),
                    ..Default::default()
                },
                ..Default::default()
            }));
        let owner = Origin {
            member: None,
            source: None,
            generation: 0,
            key: false,
            owner: true,
            name: "fixture".into(),
        };
        let mut package = Component::new("package", "tree", "1", "fixture");
        package.candidate("2");
        db.save(
            "versions:local",
            &Inventory {
                checked: now(),
                rows: vec![package],
                ..Default::default()
            },
        )
        .await?;
        for signal in ["disk", "updates"] {
            let spec = json!({"name":signal,"signal":signal,"action":"notify","delay":0,"threshold":85,"dry_run":false});
            call(
                &s,
                owner.clone(),
                "trigger-save",
                json!({"node":"local","rule":spec}),
            )
            .await?;
        }
        let spec = json!({"servers":[{"node":"local"}],"min_free_mib":10,"start":now()+60});
        let draft = call(&s, owner.clone(), "care-plan", spec).await?;
        let mut args = draft["spec"].clone();
        args["confirm"] = json!(true);
        args["id"] = draft["id"].clone();
        call(&s, owner.clone(), "care-start", args).await?;
        assert_eq!(schedules(&s).await?.len(), 1);
        // Advance the scheduled slot in this temporary database only.
        let mut queued = db.load::<Value>("care-plan").await?.unwrap();
        queued["spec"]["start"] = json!(now() - 1);
        db.save("care-plan", &queued).await?;
        for _ in 0..2 {
            super::super::jobs::tick(&s, now() / 60).await?;
            sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..50 {
            let state = call(&s, owner.clone(), "care-status", json!({})).await?;
            if state["plan"]["state"] == "done"
                && db.events(Some("alert".into()), 20).await?.len() == 2
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            call(&s, owner, "care-status", json!({})).await?["plan"]["state"],
            "done"
        );
        assert!(schedules(&s).await?.is_empty());
        assert_eq!(db.events(Some("alert".into()), 20).await?.len(), 2);
        Ok(())
    }
}
