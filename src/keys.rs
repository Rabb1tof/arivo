//! Only the issuing response contains the bearer value. Rotation changes the
//! secret and generation in one write and invalidates outstanding proposals.
use crate::{
    now,
    permission::{Mode, OPS, Op, Policy, Target},
    store::Store,
    util::{digest, field, random_token, secure_eq, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

const DEFAULT_LIFETIME: i64 = 90 * 86400;
fn has_writes(policy: &Policy) -> bool {
    policy.rights.iter().any(|right| right != "read")
}
fn expiry(data: &Value, old: Option<i64>, writes: bool, unlimited: bool, at: i64) -> Result<i64> {
    let time = match data.get("expires") {
        Some(v) => v
            .as_i64()
            .ok_or(crate::language::Msg("server.key.expires"))?,
        None => old
            .filter(|time| *time != 0 || !writes || unlimited)
            .unwrap_or(at + DEFAULT_LIFETIME),
    };
    ensure!(
        time == 0 || time > at,
        crate::language::Msg("server.key.future")
    );
    ensure!(
        time > 0 || !writes || unlimited,
        crate::language::Msg("server.key.expiry_required")
    );
    Ok(time)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Key {
    pub id: Uuid,
    pub name: String,
    hash: String,
    pub version: u64,
    pub expires: i64,
    pub created: i64,
    pub policy: Policy,
    #[serde(default)]
    pub diagnostic: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Diagnostic {
    targets: Vec<Target>,
    #[serde(default)]
    logs: bool,
    #[serde(default)]
    full_spec: bool,
}

// Keep the same policy, scope and catalogue snapshot as custom grants.
// The preset narrows the snapshot, including when a zone gains new actions.
fn diagnostic_policy(data: &Value, nodes: &Value) -> Result<Policy> {
    let choice: Diagnostic = serde_json::from_value(data["diagnostic"].clone())
        .map_err(|error| crate::language::Msg("server.key.targets").because(error))?;
    ensure!(
        data.get("policy").is_none() && data.get("add_operations").is_none(),
        crate::language::Msg("server.key.profile")
    );
    ensure!(
        choice.targets.iter().all(|t| !t.project.is_empty()),
        crate::language::Msg("server.key.diagnose")
    );
    let mut policy = Policy {
        targets: choice.targets,
        zones: vec![
            "servers".into(),
            "applications".into(),
            "diagnostics".into(),
        ],
        rights: vec!["read".into()],
        full_spec: choice.full_spec,
        ..Default::default()
    };
    if choice.logs {
        policy.zones.push("logs".into());
    }
    policy.prepare(nodes)?;
    policy.operations.retain(|op| {
        matches!(
            op.as_str(),
            "panel.nodes"
                | "node.projects"
                | "panel.diagnose"
                | "node.history"
                | "node.service-log-read"
        )
    });
    Ok(policy)
}

pub(crate) fn diagnostic_available(node: &Value, op: &Op) -> bool {
    node["online"] == true
        && crate::local_policy::advertised(node, op)
        && (op.name != "service-log-read"
            || crate::local_policy::allowed(
                &node["snapshot"]["privileges"],
                // The preset is project-scoped. The broker still verifies
                // the source and ownership for every requested log.
                crate::local_policy::Feature::AppLogs,
            ))
}

fn diagnostic_examples(policy: &Policy, nodes: &Value) -> Result<Value> {
    let mut rows = Vec::new();
    for target in &policy.targets {
        let node = nodes
            .as_array()
            .and_then(|list| list.iter().find(|r| r["id"] == target.node))
            .ok_or(crate::language::Msg("server.key.unavailable"))?;
        let instance = if target.instance.is_empty() {
            "example"
        } else {
            &target.instance
        };
        let id = format!("{}:{instance}", target.project);
        let allowed = |scope, name| {
            crate::permission::lookup(scope, name).is_some_and(|op| {
                diagnostic_available(node, op)
                    && matches!(
                        policy.check(op, &target.node, &id, &json!({"action":"restart"})),
                        Ok(Mode::Allow)
                    )
            })
        };
        rows.push(
            json!({"target":target,"online":node["online"],"status":allowed("node","projects"),
            "metrics":allowed("node","history"),"logs":allowed("node","service-log-read"),
            "restart":allowed("node","lifecycle"),"diagnosis":allowed("panel","diagnose")}),
        );
    }
    Ok(Value::Array(rows))
}

impl Key {
    fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"version":self.version,"created":self.created,"expires":self.expires,
            "expired":self.expires>0&&self.expires<=now(),"diagnostic":self.diagnostic,"policy":self.policy,"writes":has_writes(&self.policy)})
    }
    fn issue(&mut self) -> String {
        let token = format!("arivo_k_{}.{}", self.id.simple(), random_token(32));
        self.hash = digest(&token);
        token
    }

    fn update_policy(&mut self, data: &Value, nodes: &Value, create: bool) -> Result<()> {
        if data.get("diagnostic").is_some() {
            let policy = diagnostic_policy(data, nodes)?;
            let examples = diagnostic_examples(&policy, nodes)?;
            ensure!(
                examples
                    .as_array()
                    .is_some_and(|list| list.iter().all(|r| r["status"] == true
                        && r["metrics"] == true
                        && r["diagnosis"] == true
                        && (data["diagnostic"]["logs"] != true || r["logs"] == true))),
                crate::language::Msg("server.key.unverified")
            );
            self.policy = policy;
            self.diagnostic = true;
            return Ok(());
        }
        if self.diagnostic && (data.get("policy").is_some() || data.get("add_operations").is_some())
        {
            ensure!(
                data["advanced"] == true && data.get("policy").is_some(),
                crate::language::Msg("server.key.advanced")
            );
            self.diagnostic = false;
        }
        let mut policy: Policy = match data.get("policy") {
            Some(raw) => serde_json::from_value(raw.clone())
                .map_err(|error| crate::language::Msg("server.key.policy").because(error))?,
            None if create => bail!(crate::language::Msg("server.key.rights")),
            None if data.get("add_operations").is_none() => return Ok(()),
            None => self.policy.clone(),
        };
        // A metadata-only edit from an older form can still repeat the
        // original policy. Never use a caller-supplied operations list.
        policy.operations.clone_from(&self.policy.operations);
        if !create
            && data.get("add_operations").is_none()
            && serde_json::to_value(&policy)? == serde_json::to_value(&self.policy)?
        {
            return Ok(());
        }
        policy.prepare(nodes)?;
        if !create {
            let mut add: Vec<String> = match data.get("add_operations") {
                Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                    crate::language::Msg("server.key.new_actions").because(error)
                })?,
                None => Vec::new(),
            };
            // Grant the reviewed catalogue for new zone/right pairs. Keep
            // existing pairs at their issued snapshot unless the owner
            // explicitly names the extra actions in this versioned edit.
            for op in OPS {
                if self.policy.zones.iter().any(|zone| zone == op.zone)
                    && self.policy.rights.iter().any(|right| right == op.right)
                {
                    let id = op.id();
                    if !self.policy.operations.contains(&id) && policy.operations.contains(&id) {
                        if let Some(index) = add.iter().position(|item| item == &id) {
                            add.remove(index);
                        } else {
                            policy.operations.retain(|item| item != &id);
                        }
                    }
                }
            }
            ensure!(
                add.is_empty(),
                crate::language::Msg("server.key.action_list")
            );
            ensure!(
                !policy.operations.is_empty(),
                crate::language::Msg("server.key.empty")
            );
            ensure!(
                policy
                    .rules
                    .iter()
                    .all(|rule| policy.operations.contains(&rule.operation)),
                crate::language::Msg("server.key.outside")
            );
        }
        self.policy = policy;
        Ok(())
    }
    pub async fn active(db: &Store, id: Uuid) -> Result<Self> {
        db.load::<Self>(&format!("api-key:{id}"))
            .await?
            .filter(|k| k.id == id && (k.expires == 0 || k.expires > now()))
            .ok_or_else(|| anyhow::Error::from(crate::language::Msg("server.key.revoked")))
    }
    pub async fn authenticate(db: &Store, token: &str) -> Option<Self> {
        let (prefix, secret) = token.strip_prefix("arivo_k_")?.split_once('.')?;
        if prefix.len() != 32 || secret.len() != 43 {
            return None;
        }
        let key = Self::active(db, Uuid::parse_str(prefix).ok()?).await.ok()?;
        secure_eq(&key.hash, &digest(token)).then_some(key)
    }
}

pub async fn manage(node: &crate::node::Node, data: &Value, nodes: &Value) -> Result<Value> {
    let db = &node.db;
    let action = text(data, "action")?;
    if action == "preview-diagnostic" {
        let policy = diagnostic_policy(data, nodes)?;
        let expires = expiry(data, None, false, false, now())?;
        ensure!(expires != 0, crate::language::Msg("server.key.duration"));
        return Ok(
            json!({"items":diagnostic_examples(&policy,nodes)?,"expires":expires,"operations":policy.operations}),
        );
    }
    if action == "list" {
        let mut keys = db.list::<Key>("api-key:").await?;
        keys.sort_by_key(|k| std::cmp::Reverse(k.created));
        return Ok(
            json!({"diagnostic_available":true,"keys":keys.iter().map(Key::public).collect::<Vec<_>>(),"operations":OPS,"components":crate::packages::COMPONENTS,
                "default_expires":now()+DEFAULT_LIFETIME,
                "unlimited_writes":crate::local_policy::allowed(&nodes[0]["snapshot"]["privileges"],crate::local_policy::Feature::UnlimitedWrites)}),
        );
    }
    let mut key = if action == "create" {
        ensure!(
            db.list::<Key>("api-key:").await?.len() < 128,
            crate::language::Msg("server.key.too_many")
        );
        Key {
            id: Uuid::new_v4(),
            name: String::new(),
            hash: String::new(),
            version: 0,
            expires: 0,
            created: now(),
            policy: Policy::default(),
            diagnostic: false,
        }
    } else {
        let id = Uuid::parse_str(text(data, "id")?)?;
        let key = db
            .load::<Key>(&format!("api-key:{id}"))
            .await?
            .filter(|key| key.id == id)
            .ok_or(crate::language::Msg("server.key.missing"))?;
        // All management calls hold Control::administration through save.
        // Legacy direct rotations and revocations may omit the version.
        if action == "edit" || data.get("version").is_some() {
            ensure!(
                data["version"].as_u64() == Some(key.version),
                crate::language::Msg("server.key.stale")
            );
        }
        key
    };
    let slot = format!("api-key:{}", key.id);
    let mut secret = None;
    let label = match action {
        "create" | "edit" => {
            let name = if action == "edit" && data.get("name").is_none() {
                key.name.as_str()
            } else {
                field(data, "name").trim()
            };
            ensure!(
                !name.is_empty() && name.len() <= 64 && !name.chars().any(|c| c.is_control()),
                crate::language::Msg("server.key.name")
            );
            key.name = name.to_owned();
            key.update_policy(data, nodes, action == "create")?;
            let writes = has_writes(&key.policy);
            let old = (action == "edit").then_some(key.expires);
            let unlimited = if writes
                && (data["expires"] == 0 || (data.get("expires").is_none() && old == Some(0)))
                && node.broker.enabled()
            {
                node.require_feature(crate::local_policy::Feature::UnlimitedWrites)
                    .await
                    .is_ok()
            } else {
                false
            };
            key.expires = expiry(data, old, writes, unlimited, now())?;
            ensure!(
                !key.diagnostic || key.expires > 0,
                crate::language::Msg("server.key.duration")
            );
            if action == "create" {
                secret = Some(key.issue());
                "server.audit.issue"
            } else {
                "server.audit.edit"
            }
        }
        "rotate" => {
            ensure!(
                key.expires == 0 || key.expires > now(),
                crate::language::Msg("server.key.expired")
            );
            if key.expires == 0
                && has_writes(&key.policy)
                && (!node.broker.enabled()
                    || node
                        .require_feature(crate::local_policy::Feature::UnlimitedWrites)
                        .await
                        .is_err())
            {
                key.expires = now() + DEFAULT_LIFETIME;
            }
            secret = Some(key.issue());
            "server.audit.rotate"
        }
        "revoke" => "server.audit.revoke",
        _ => bail!(crate::language::Msg("server.key.unknown")),
    };
    let expected = (action != "create").then_some((key.id, key.version));
    key.version = key
        .version
        .checked_add(1)
        .ok_or(crate::language::Msg("server.key.overflow"))?;
    let public = key.public();
    let revoke = action == "revoke";
    let event = Store::text_writer(
        "security",
        None,
        crate::language::Text {
            key: label,
            args: json!({"name":key.name}),
        },
        Value::Null,
    );
    // A failed audit must never invalidate a key without issuing its replacement.
    // The single-use secret stays out of the database closure and receipts.
    db.run(move |db| {
        let tx = db.transaction()?;
        // A cancelled HTTP task can release the administration guard while
        // its blocking SQLite closure still waits for the connection.
        let current = crate::store::get::<Key>(&tx, &slot)?;
        ensure!(
            current.map(|k| (k.id, k.version)) == expected,
            crate::language::Msg("server.key.changed")
        );
        if revoke {
            tx.execute("DELETE FROM kv WHERE k=?1", [slot])?;
        } else {
            crate::store::put(&tx, &slot, &key)?;
        }
        event(&tx)?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(json!({"key":public,"token":secret}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_and_explicit_key_deadlines_preserve_read_only_and_limit_writes() -> Result<()> {
        let at = 1730000000;
        let none = json!({});
        let forever = json!({"expires":0});
        for enabled in [false, true] {
            assert_eq!(expiry(&none, None, true, enabled, at)?, at + 90 * 86400);
            assert_eq!(expiry(&forever, None, false, enabled, at)?, 0);
            assert_eq!(
                expiry(&none, Some(at + 3600), true, enabled, at)?,
                at + 3600
            );
        }
        assert_eq!(expiry(&forever, None, true, true, at)?, 0);
        assert!(expiry(&forever, None, true, false, at).is_err());
        assert_eq!(expiry(&none, Some(0), true, false, at)?, at + 90 * 86400);
        for bad in [
            json!({"expires":"0"}),
            json!({"expires":at}),
            json!({"expires":-1}),
        ] {
            assert!(expiry(&bad, None, false, true, at).is_err());
        }
        Ok(())
    }
}
