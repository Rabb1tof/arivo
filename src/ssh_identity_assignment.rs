//! A profile grants no access on its own. Reserve an immutable, key-free
//! receipt before dispatch. Only confirmed executor state creates a binding.
use super::*;
use std::collections::BTreeSet;
use std::sync::Mutex;

#[path = "ssh_identity_review.rs"]
mod verification;
pub(crate) use verification::review;

const NEEDS_REVIEW: crate::language::Msg = crate::language::Msg("server.ssh.check_issued");
const CROSS_PROFILE: crate::language::Msg = crate::language::Msg("server.ssh.same_profile");
const MISMATCH: crate::language::Msg = crate::language::Msg("server.ssh.key_mismatch");

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Binding {
    node: String,
    user: String,
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uid: Option<u32>,
    assignment: Uuid,
    member: Option<Uuid>,
    login: String,
    invited: bool,
    name: String,
    expires: i64,
    fingerprint: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Pending {
    entry: Binding,
    previous: Option<Uuid>,
    action: String,
    request: Uuid,
    created: i64,
}

// A live caller still owns its result. Do not let a second tab dismiss it
// mid-dispatch. After a restart the durable receipt survives without a lease.
static ACTIVE: Mutex<BTreeSet<Uuid>> = Mutex::new(BTreeSet::new());

pub(crate) struct Assignment {
    pending: Pending,
    actor: String,
}

impl Drop for Assignment {
    fn drop(&mut self) {
        ACTIVE.lock().unwrap().remove(&self.pending.request);
    }
}

fn index(node: &str, user: &str, id: Uuid) -> String {
    format!("ssh-binding:{node}:{user}:{id}")
}

fn receipt(request: Uuid) -> String {
    format!("ssh-pending:{request}")
}
fn completed(node: &str, request: Uuid) -> String {
    format!("ssh-bound:{node}:{request}")
}

impl Binding {
    fn event_text(&self, key: &'static str) -> Text {
        let owner = if self.invited {
            Msg("server.ssh_event.invited").into()
        } else {
            Text::literal(&self.login)
        };
        Text {
            key,
            args: json!({"user":self.user,"owner":owner,"fingerprint":self.fingerprint}),
        }
    }
    fn public(mut self, db: &Connection, actor: Option<&Grant>) -> Result<Option<Value>> {
        if actor.is_some_and(|g| self.member != g.member || self.invited) {
            return Ok(None);
        }
        let missing = !refresh_login(db, self.member, &mut self.login)?;
        let mut item = json!(self);
        item["expired"] = json!(self.expires > 0 && self.expires <= now());
        item["member_missing"] = json!(missing);
        item["node_missing"] = json!(!node_available(db, &self.node)?);
        Ok(Some(item))
    }

    fn accepts(&self, identity: &Identity) -> bool {
        !self.invited && identity.invitation.is_none() && self.member == identity.member
    }
}

pub(super) fn list(db: &Connection, actor: Option<&Grant>) -> Result<Value> {
    let mut assignments = Vec::new();
    for row in rows::<Binding>(db, "ssh-binding:*")? {
        if let Some(item) = row.public(db, actor)? {
            assignments.push(item);
        }
    }
    Ok(json!({"assignments":assignments,"pending":pending_rows(db, actor, false)?}))
}

pub(super) fn pending_rows(
    db: &Connection,
    actor: Option<&Grant>,
    invited_only: bool,
) -> Result<Vec<Value>> {
    let mut pending = Vec::new();
    for attempt in rows::<Pending>(db, "ssh-pending:*")? {
        if invited_only && !attempt.entry.invited {
            continue;
        }
        if let Some(mut item) = attempt.entry.public(db, actor)? {
            item["state"] = json!("unconfirmed");
            item["request_id"] = json!(attempt.request);
            item["action"] = json!(attempt.action);
            item["created"] = json!(attempt.created);
            item["busy"] = json!(ACTIVE.lock().unwrap().contains(&attempt.request));
            if attempt.action != "revoke" {
                item["id"] = Value::Null;
            }
            pending.push(item);
        }
    }
    Ok(pending)
}

pub(super) fn options(
    db: &Connection,
    node: &str,
    user: &str,
    previous: Option<Uuid>,
    entries: Vec<Identity>,
) -> Result<Value> {
    check_user(user)?;
    let old = previous
        .map(|id| get::<Binding>(db, &index(node, user, id)))
        .transpose()?
        .flatten();
    let mut keys = Vec::new();
    for mut entry in entries {
        if (previous.is_none() || old.as_ref().is_some_and(|r| r.accepts(&entry)))
            && entry.usable(db, node, user)?
        {
            keys.push(entry.public());
        }
    }
    Ok(json!({"keys":keys}))
}

fn resolve(
    db: &Connection,
    node: &str,
    user: &str,
    action: &str,
    previous: Option<Uuid>,
    request: &mut Value,
) -> Result<Option<(Binding, Option<String>)>> {
    let old = previous
        .map(|id| get::<Binding>(db, &index(node, user, id)))
        .transpose()?
        .flatten();
    if let Some(sent) = request.get("assignment") {
        ensure!(
            old.as_ref()
                .is_some_and(|row| json!(row.assignment) == *sent),
            MISSING
        );
    }
    if request.get("identity_id").is_none() {
        ensure!(request.get("identity_fingerprint").is_none(), MISSING);
        let Some(mut existing) = old else {
            return Ok(None);
        };
        if action == "rotate" {
            existing.fingerprint = public_key(text(request, "key")?)?.1;
        }
        return Ok(Some((existing, None)));
    }
    ensure!(
        action != "revoke" && request.get("key").is_none() && request.get("assignment").is_none(),
        MISSING
    );
    let id = Uuid::parse_str(text(request, "identity_id")?)?;
    let key = format!("ssh-identity:{id}");
    let mut entry = get::<Identity>(db, &key)?.ok_or(MISSING)?;
    ensure!(
        entry.usable(db, node, user)? && node_available(db, node)?,
        MISSING
    );
    if action == "rotate" {
        ensure!(
            old.as_ref().is_some_and(|r| r.accepts(&entry)),
            CROSS_PROFILE
        );
    }
    let params = request.as_object_mut().ok_or(MISSING)?;
    params.remove("identity_id");
    if let Some(expected) = params.remove("identity_fingerprint") {
        ensure!(expected == entry.fingerprint, MISSING);
    }
    params.insert("key".into(), json!(entry.key));
    let invitation = entry.invitation.is_some();
    let binding = Binding {
        node: node.into(),
        user: user.into(),
        id: Uuid::nil(),
        uid: old.as_ref().and_then(|row| row.uid),
        assignment: old.as_ref().map_or(id, |row| row.assignment),
        member: entry.member,
        login: entry.login,
        invited: invitation,
        name: String::new(),
        expires: 0,
        fingerprint: entry.fingerprint,
    };
    Ok(Some((binding, invitation.then_some(key))))
}

fn reserve(db: &Connection, operation: &Pending) -> Result<()> {
    let row = &operation.entry;
    let pending = rows::<Pending>(db, "ssh-pending:*")?;
    // Keep room for revocations even when many grants await manual review.
    let limit = if operation.action == "revoke" {
        256
    } else {
        128
    };
    ensure!(
        pending.len() < limit,
        crate::language::Msg("server.ssh.pending_assignments")
    );
    ensure!(
        !operation.request.is_nil()
            && get::<bool>(db, &completed(&row.node, operation.request))?.is_none(),
        crate::language::Msg("server.ssh.assignment_done")
    );
    ensure!(
        !pending
            .iter()
            .any(|other| other.request == operation.request
                || (other.entry.node == row.node
                    && other.entry.user == row.user
                    && (other.entry.fingerprint == row.fingerprint
                        || (operation.previous.is_some()
                            && other.previous == operation.previous)))),
        NEEDS_REVIEW
    );
    put(db, &receipt(operation.request), operation)
}

pub(crate) async fn prepare(
    store: &Store,
    node: &str,
    operation: &str,
    data: &mut Value,
) -> Result<Option<Assignment>> {
    let apply = operation == "ssh-key-apply";
    if !apply && operation != "ssh-key-plan" {
        return Ok(None);
    }
    let uses_identity = data.get("identity_id").is_some();
    let action = text(data, "action")?.to_owned();
    ensure!(
        matches!(action.as_str(), "grant" | "rotate" | "revoke"),
        crate::language::Msg("server.ssh.key_action")
    );
    if !uses_identity && action == "grant" {
        ensure!(
            data.get("assignment").is_none() && data.get("identity_fingerprint").is_none(),
            MISSING
        );
        return Ok(None);
    }
    let previous = if action == "grant" {
        None
    } else {
        Some(Uuid::parse_str(text(data, "id")?)?)
    };
    let node = node.to_owned();
    let user = text(data, "user")?.to_owned();
    check_user(&user)?;
    let actor = crate::trace::Trace::current()
        .login
        .unwrap_or_else(|| Msg("server.ssh_event.owner").english());
    let mut request = data.clone();
    let (body, attempt) = store
        .run(move |db| {
            let tx = db.transaction()?;
            let Some((mut binding, consumed)) =
                resolve(&tx, &node, &user, &action, previous, &mut request)?
            else {
                return Ok((request, None));
            };
            request["assignment"] = json!(binding.assignment);
            if !apply {
                return Ok((request, None));
            }
            let number = Uuid::parse_str(text(&request, "request_id")?)?;
            ensure!(
                request["verified_access"] == true
                    && request["confirm"] == true
                    && request["prepared"].is_i64()
                    && !field(&request, "plan").is_empty(),
                crate::language::Msg("server.ssh.access_first")
            );
            if action != "revoke" {
                binding.name = label(text(&request, "name")?)?;
                binding.expires = request["expires"]
                    .as_i64()
                    .ok_or(crate::language::Msg("server.ssh.deadline"))?;
                ensure!(
                    binding.expires > now()
                        || binding.expires == 0 && request["confirm_permanent"] == true,
                    crate::language::Msg("server.ssh.confirm_duration")
                );
            }
            let pending = Pending {
                entry: binding,
                previous,
                action,
                request: number,
                created: now(),
            };
            reserve(&tx, &pending)?;
            if let Some(key) = consumed {
                // Both proposing the public key and authorizing its use are
                // single-use. Roll back consumption if the receipt cannot commit.
                ensure!(
                    tx.execute("DELETE FROM kv WHERE k=?1", [key])? == 1,
                    MISSING
                );
            }
            event(
                &tx,
                "security",
                &node,
                &actor,
                pending.entry.event_text("server.ssh_event.approved"),
            )?;
            let mut active = ACTIVE.lock().unwrap();
            ensure!(!active.contains(&number), NEEDS_REVIEW);
            tx.commit()?;
            active.insert(number);
            Ok((request, Some(Assignment { pending, actor })))
        })
        .await?;
    *data = body;
    Ok(attempt)
}

pub(crate) async fn finish(
    store: &Store,
    attempt: Option<Assignment>,
    result: Option<&Value>,
) -> Result<()> {
    let Some(attempt) = attempt else {
        return Ok(());
    };
    let pending = &attempt.pending;
    let Some(reply) = result else {
        return store.record_text("security",None,Text {
            key:"server.ssh_event.unknown",
            args:json!({"user":pending.entry.user,"fingerprint":pending.entry.fingerprint}),
        }).await;
    };
    let (id, uid) = pending.confirmed(reply)?;
    store
        .finish_write(move |db| {
            let tx = db.transaction()?;
            attempt
                .pending
                .commit(&tx, Some((id, uid)), &attempt.actor)?;
            tx.commit()?;
            Ok(())
        })
        .await
        .map_err(|error| NEEDS_REVIEW.because(error))
}
