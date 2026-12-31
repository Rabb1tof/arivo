//! Invited people use their own passwords and session revocation channels.
//! The installation owner is never converted into a removable member.
use super::{Auth, Grant, INVALID, Owner, State, password};
use crate::{
    now,
    permission::{Mode, Policy},
    store::{get, put},
    trace::Trace,
    util::{digest, field, ident, random_token, secure_eq, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "team_change.rs"]
mod change;

#[derive(Clone, Serialize, Deserialize)]
pub struct Member {
    pub id: Uuid,
    pub name: String,
    pub role: String,
    pub policy: Policy,
    invite_hash: String,
    invite_until: i64,
    password: Option<String>,
    #[serde(default)]
    pub version: u64,
    // Legacy records contain only the direct assignment. Never rewrite their
    // policy or rebuild the snapshot of operations when changing membership.
    #[serde(default)]
    groups: Vec<Uuid>,
    #[serde(skip)]
    pub inherited: Vec<Group>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: Uuid,
    pub name: String,
    role: String,
    pub policy: Policy,
    version: u64,
}

impl Member {
    fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"role":self.role,"policy":self.policy,
            "pending":self.password.is_none(),"invite_until":self.invite_until,
            "version":self.version,"groups":self.groups})
    }

    pub fn assignment(&self, source: Option<Uuid>) -> Result<&Policy> {
        match source {
            Some(id) => self
                .inherited
                .iter()
                .find(|g| g.id == id)
                .map(|g| &g.policy)
                .ok_or_else(|| anyhow::Error::from(crate::language::Msg("server.team.group_gone"))),
            None => Ok(&self.policy),
        }
    }

    pub fn assignments(&self) -> impl Iterator<Item = (Option<Uuid>, &Policy)> {
        std::iter::once((None, &self.policy))
            .chain(self.inherited.iter().map(|g| (Some(g.id), &g.policy)))
    }

    pub fn visible<'a>(nodes: &Value, assignments: impl Iterator<Item = &'a Policy>) -> Value {
        // Merge already redacted node descriptions, never rights and targets.
        let mut visible: Vec<Value> = Vec::new();
        for p in assignments {
            if let Value::Array(rows) = p.visible(nodes) {
                for row in rows {
                    if let Some(old) = visible.iter_mut().find(|v| v["id"] == row["id"]) {
                        if row.get("snapshot").is_some() {
                            *old = row;
                        }
                    } else {
                        visible.push(row)
                    }
                }
            }
        }
        Value::Array(visible)
    }

    pub(crate) fn visible_for_ui(&self, nodes: &Value) -> Value {
        let grants = self
            .assignments()
            .map(|(_, grant)| grant)
            .collect::<Vec<_>>();
        let mut visible = Self::visible(nodes, grants.iter().copied());
        for row in visible.as_array_mut().into_iter().flatten() {
            if row.get("snapshot").is_some() || row["control"] == false || row["online"] == false {
                continue;
            }
            let id = field(row, "id");
            let Some(node) = nodes
                .as_array()
                .into_iter()
                .flatten()
                .find(|n| n["id"] == id)
            else {
                continue;
            };
            let access = &node["snapshot"]["privileges"];
            if access["enabled"].is_array() && grants.iter().any(|p| p.shows_clients(id, &grants)) {
                row["clients_enabled"] = json!(crate::local_policy::allowed(
                    access,
                    crate::local_policy::Feature::Clients
                ));
            }
        }
        visible
    }
}

impl State {
    pub(super) fn revoke_member(&mut self, id: Uuid) {
        self.sessions.retain(|_, s| {
            if s.member == Some(id) {
                s.revoked.send_replace(true);
                false
            } else {
                true
            }
        });
    }
}

impl Auth {
    pub async fn member(&self, id: Uuid) -> Result<Member> {
        let member = self.member_for_review(id).await?;
        ensure!(member.password.is_some(), INVALID);
        Ok(member)
    }

    /// Includes pending invitations. Only suitable for a rights preview.
    pub async fn member_for_review(&self, id: Uuid) -> Result<Member> {
        self.db
            .run(move |c| {
                let mut member = get::<Member>(c, &format!("member:{id}"))?
                    .filter(|m| m.id == id)
                    .ok_or(INVALID)?;
                for id in &member.groups {
                    let group = get::<Group>(c, &format!("member-group:{id}"))?
                        .filter(|g| g.id == *id && matches!(g.role.as_str(), "operator" | "viewer"))
                        .ok_or(crate::language::Msg("server.team.group_missing"))?;
                    member.inherited.push(group);
                }
                Ok(member)
            })
            .await
    }

    // Directory commits hold this same state lock until revocation is
    // complete. An old browser session must never see newly promoted rights.
    pub async fn current_member(&self, g: &Grant) -> Result<Member> {
        let id = g.member.ok_or(INVALID)?;
        let member = self.member(id).await?;
        let state = self.inner.lock().await;
        ensure!(
            !*g.revoked.borrow()
                && state
                    .sessions
                    .get(&g.key)
                    .is_some_and(|s| s.member == Some(id) && s.expires > now()),
            INVALID
        );
        Ok(member)
    }

    pub(super) async fn member_login(&self, action: &str, data: &Value) -> Result<(Uuid, String)> {
        Trace::known_reason(crate::language::Msg("server.trace.member"));
        let name = ident(text(data, "name")?)?;
        let owner = self.db.load::<Owner>("owner").await?.ok_or(INVALID)?;
        ensure!(!name.eq_ignore_ascii_case(&owner.name), INVALID);
        let mut member = self
            .db
            .list::<Member>("member:")
            .await?
            .into_iter()
            .find(|m| m.name == name)
            .ok_or(INVALID)?;
        Trace::user(&member.name);
        if action == "join" {
            Trace::known_method(crate::language::Msg("server.trace.invitation"));
            ensure!(
                member.password.is_none()
                    && member.invite_until > now()
                    && secure_eq(&member.invite_hash, &digest(text(data, "code")?.trim())),
                INVALID
            );
            member.password = Some(password(text(data, "password")?, None).await?);
            member.version += 1;
            member.invite_hash.clear();
            member.invite_until = 0;
            self.db
                .save(&format!("member:{}", member.id), &member)
                .await?;
        } else {
            Trace::known_method(crate::language::Msg("server.trace.password"));
            Trace::known_reason(crate::language::Msg("server.trace.member_password"));
            password(
                field(data, "password"),
                Some(member.password.ok_or(INVALID)?),
            )
            .await?;
        }
        Trace::known_reason(crate::language::Msg("server.trace.confirmed"));
        Ok((member.id, member.name))
    }

    /// Called while the approval queue is locked. Returns the IDs of all
    /// withdrawn requests, so their private bodies are also dropped from RAM.
    pub async fn team(
        &self,
        g: &Grant,
        data: &Value,
        nodes: &Value,
        requests: &[(Uuid, Uuid)],
    ) -> Result<(Value, Vec<Uuid>)> {
        let _hold = self
            .gate
            .try_acquire()
            .map_err(|error| crate::language::Msg("server.team.account_pending").because(error))?;
        ensure!(
            !*g.revoked.borrow()
                && g.expires > now()
                && self.inner.lock().await.sessions.contains_key(&g.key),
            INVALID
        );
        let owner = self.db.load::<Owner>("owner").await?.ok_or(INVALID)?;
        let action = field(data, "action");
        if let Some(id) = g.member {
            let mut member = self.member(id).await?;
            if action == "password" {
                password(
                    text(data, "password")?,
                    Some(member.password.clone().ok_or(INVALID)?),
                )
                .await?;
                member.password = Some(password(text(data, "new_password")?, None).await?);
                member.version += 1;
                return change::Change::password(member)
                    .commit(self, g, data, requests)
                    .await;
            }
            ensure!(
                member.role == "owner",
                crate::language::Msg("server.team.owner")
            );
        }
        let mut team = self.db.list::<Member>("member:").await?;
        let mut groups = self.db.list::<Group>("member-group:").await?;
        if action == "list" {
            team.sort_by(|a, b| a.name.cmp(&b.name));
            groups.sort_by(|a, b| a.name.cmp(&b.name));
            return Ok((
                json!({"owner":owner.name,"members":team.iter().map(Member::public).collect::<Vec<_>>(),"groups":groups}),
                vec![],
            ));
        }
        let change = change::Directory {
            owner: &owner,
            team: &team,
            groups: &groups,
            grant: g,
            nodes,
        }
        .prepare(data)?;
        change.commit(self, g, data, requests).await
    }
}
