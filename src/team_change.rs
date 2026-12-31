//! Build the change from authoritative records. A review binds the old
//! revisions, proposed rights, exact live sessions and unapproved requests.
use super::*;

pub(super) struct Directory<'a> {
    pub owner: &'a Owner,
    pub team: &'a [Member],
    pub groups: &'a [Group],
    pub grant: &'a Grant,
    pub nodes: &'a Value,
}

pub(super) struct Change {
    label: crate::language::Text,
    members: Vec<Member>,
    remove_member: bool,
    group: Option<Group>,
    remove_group: bool,
    review: bool,
    code: Option<String>,
    // Include the current versions of assigned groups in member reviews.
    sources: Vec<(Uuid, u64)>,
}

impl Directory<'_> {
    fn policy(&self, role: &str, data: &Value) -> Result<Policy> {
        ensure!(
            matches!(role, "viewer" | "operator"),
            crate::language::Msg("server.team.role")
        );
        let mut policy: Policy = serde_json::from_value(data["policy"].clone())
            .map_err(|error| crate::language::Msg("server.team.policy").because(error))?;
        if role == "viewer" {
            policy.rights = vec!["read".into()];
            policy.mode = Mode::Deny;
            // Downgrading an operator must not widen access to previously
            // excluded data. Drop only rules for known write operations.
            policy.rules.retain(|rule| {
                !rule
                    .operation
                    .split_once('.')
                    .and_then(|(scope, name)| crate::permission::lookup(scope, name))
                    .is_some_and(|op| op.right != "read")
            });
        }
        policy.prepare(self.nodes)?;
        Ok(policy)
    }

    fn group(&self, data: &Value, action: &str) -> Result<Change> {
        let new = action == "group-create";
        let delete = action == "group-delete";
        let mut group = if new {
            ensure!(
                self.groups.len() < 64,
                crate::language::Msg("server.team.limit")
            );
            Group {
                id: Uuid::new_v4(),
                name: String::new(),
                role: String::new(),
                policy: Policy::default(),
                version: 0,
            }
        } else {
            let id = Uuid::parse_str(text(data, "id")?)
                .map_err(|error| crate::language::Msg("server.team.choose").because(error))?;
            self.groups
                .iter()
                .find(|g| g.id == id)
                .ok_or(crate::language::Msg("server.team.not_found"))?
                .clone()
        };
        ensure!(
            new || data.get("version").is_none_or(|v| v == group.version),
            crate::language::Msg("server.team.changed")
        );
        if !delete {
            let name = text(data, "name")?.trim();
            ensure!(
                !name.is_empty()
                    && name.chars().count() <= 64
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || " ._-".contains(c)),
                crate::language::Msg("server.team.name")
            );
            ensure!(
                !self
                    .groups
                    .iter()
                    .any(|g| g.id != group.id && g.name.to_lowercase() == name.to_lowercase()),
                crate::language::Msg("server.team.duplicate")
            );
            group.name = name.into();
            let role = text(data, "role")?;
            if new || group.role != role || data.get("policy").is_some() {
                group.policy = self.policy(role, data)?;
                group.role = role.into();
            }
        }
        group.version += 1;
        let mut members = Vec::new();
        for row in self.team.iter().filter(|m| m.groups.contains(&group.id)) {
            ensure!(
                row.role != "owner" && Some(row.id) != self.grant.member && row.id != self.owner.id,
                crate::language::Msg("server.team.own_group")
            );
            let mut next = row.clone();
            next.version += 1;
            next.invite_hash.clear();
            next.invite_until = 0;
            if delete {
                next.groups.retain(|id| *id != group.id);
            }
            members.push(next);
        }
        let label = if new {
            "server.audit.group_create"
        } else if delete {
            "server.audit.group_remove"
        } else {
            "server.audit.group_edit"
        };
        Ok(Change {
            label: crate::language::Text {
                key: label,
                args: json!({"name":group.name,"count":members.len()}),
            },
            members,
            remove_member: false,
            group: Some(group),
            remove_group: delete,
            review: !new,
            code: None,
            sources: Vec::new(),
        })
    }

    pub(super) fn prepare(&self, data: &Value) -> Result<Change> {
        let action = text(data, "action")?;
        ensure!(
            ["password", "new_password", "code", "token"]
                .iter()
                .all(|k| data.get(*k).is_none()),
            crate::language::Msg("server.team.password")
        );
        if matches!(action, "group-create" | "group-edit" | "group-delete") {
            return self.group(data, action);
        }
        ensure!(
            matches!(action, "create" | "invite" | "edit" | "reinvite" | "revoke"),
            crate::language::Msg("server.team.unknown")
        );
        let new = matches!(action, "create" | "invite");
        let mut member = if new {
            ensure!(
                self.team.len() < 128,
                crate::language::Msg("server.team.users")
            );
            Member {
                id: Uuid::new_v4(),
                name: String::new(),
                role: String::new(),
                policy: Policy::default(),
                invite_hash: String::new(),
                invite_until: 0,
                password: None,
                version: 0,
                groups: Vec::new(),
                inherited: Vec::new(),
            }
        } else {
            let id = Uuid::parse_str(text(data, "id")?)
                .map_err(|error| crate::language::Msg("server.team.member").because(error))?;
            ensure!(
                id != self.owner.id && Some(id) != self.grant.member,
                crate::language::Msg("server.team.self")
            );
            let m = self
                .team
                .iter()
                .find(|m| m.id == id)
                .ok_or(crate::language::Msg("server.team.missing"))?;
            ensure!(
                m.role != "owner" || self.grant.member.is_none(),
                crate::language::Msg("server.team.owner_access")
            );
            ensure!(
                data.get("version").is_none_or(|v| v == m.version),
                crate::language::Msg("server.team.member_changed")
            );
            m.clone()
        };
        if new || action == "edit" {
            let name = ident(
                data.get("name")
                    .map_or(member.name.as_str(), |v| v.as_str().unwrap_or_default())
                    .trim(),
            )?;
            ensure!(
                !name.eq_ignore_ascii_case(&self.owner.name)
                    && !self
                        .team
                        .iter()
                        .any(|m| m.id != member.id && m.name.eq_ignore_ascii_case(name)),
                crate::language::Msg("server.team.login")
            );
            member.name = name.into();
            if let Some(list) = data.get("groups") {
                let mut groups = Vec::new();
                for id in list
                    .as_array()
                    .ok_or(crate::language::Msg("server.team.groups"))?
                {
                    let id = Uuid::parse_str(
                        id.as_str()
                            .ok_or(crate::language::Msg("server.team.choose"))?,
                    )?;
                    ensure!(
                        !groups.contains(&id) && self.groups.iter().any(|g| g.id == id),
                        crate::language::Msg("server.team.group_list")
                    );
                    groups.push(id);
                }
                ensure!(
                    groups.len() <= 16,
                    crate::language::Msg("server.team.membership")
                );
                if let Some(versions) = data.get("group_versions") {
                    for group in self.groups.iter().filter(|g| groups.contains(&g.id)) {
                        ensure!(
                            versions[group.id.to_string()] == group.version,
                            crate::language::Msg("server.team.group_rights")
                        );
                    }
                }
                member.groups = groups;
            }
            let role = data
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or(&member.role);
            if role == "owner" {
                ensure!(
                    self.grant.member.is_none()
                        && data["confirm_owner"] == true
                        && member.groups.is_empty(),
                    crate::language::Msg("server.team.full")
                );
                member.policy = Policy::default();
            } else if role == "groups" {
                ensure!(
                    !new || !member.groups.is_empty(),
                    crate::language::Msg("server.team.group_required")
                );
                member.policy = Policy::default();
            } else if new || role != member.role || data.get("policy").is_some() {
                member.policy = self.policy(role, data)?;
            }
            member.role = role.into();
            member.invite_hash.clear();
            member.invite_until = 0;
        }
        let mut code = None;
        let label = match action {
            "invite" | "reinvite" => {
                ensure!(
                    member.password.is_none(),
                    crate::language::Msg("server.team.accepted")
                );
                let token = random_token(24);
                member.invite_hash = digest(&token);
                member.invite_until = now() + 86400;
                code = Some(token);
                if new {
                    "server.audit.invite"
                } else {
                    "server.audit.reinvite"
                }
            }
            "create" => "server.audit.create",
            "edit" => "server.audit.change",
            "revoke" => "server.audit.withdraw",
            _ => bail!(crate::language::Msg("server.team.unknown")),
        };
        member.version += 1;
        let sources = self
            .groups
            .iter()
            .filter(|g| member.groups.contains(&g.id))
            .map(|g| (g.id, g.version))
            .collect();
        Ok(Change {
            label: crate::language::Text {
                key: label,
                args: json!({"name":member.name,"role":member.role,"count":member.groups.len()}),
            },
            members: vec![member],
            remove_member: action == "revoke",
            group: None,
            remove_group: false,
            review: matches!(action, "edit" | "revoke"),
            code,
            sources,
        })
    }
}

impl Change {
    pub(super) fn password(member: Member) -> Self {
        Self {
            label: crate::language::Text {
                key: "server.audit.member_password",
                args: json!({"name":member.name}),
            },
            members: vec![member],
            remove_member: false,
            group: None,
            remove_group: false,
            review: false,
            code: None,
            sources: Vec::new(),
        }
    }

    pub(super) async fn commit(
        self,
        auth: &Auth,
        g: &Grant,
        data: &Value,
        requests: &[(Uuid, Uuid)],
    ) -> Result<(Value, Vec<Uuid>)> {
        ensure!(
            self.review || data["preview"] != true,
            crate::language::Msg("server.team.no_preview")
        );
        let mut state = auth.inner.lock().await;
        state.prune(now());
        ensure!(
            !*g.revoked.borrow() && state.sessions.contains_key(&g.key),
            INVALID
        );
        let mut cancelled = Vec::new();
        let mut session_keys = Vec::new();
        let mut impact = Vec::new();
        for m in &self.members {
            let mut sessions = Vec::new();
            for (key, s) in &state.sessions {
                if s.member == Some(m.id) {
                    session_keys.push(key);
                    sessions.push(json!({"origin":s.origin,"expires":s.expires}));
                }
            }
            let count = cancelled.len();
            cancelled.extend(
                requests
                    .iter()
                    .filter(|(_, actor)| *actor == m.id)
                    .map(|(id, _)| *id),
            );
            impact.push(
                json!({"id":m.id,"name":m.name,"version":m.version,"sessions":sessions,
                "requests":cancelled.len()-count,"pending":m.password.is_none(),
                "role":m.role,"groups":m.groups,"removed":self.remove_member}),
            );
        }
        let member = if self.group.is_none() {
            self.members.first().map(Member::public)
        } else {
            None
        };
        let mut reply = json!({"member":member,"group":self.group});
        if self.review {
            // The token binds secret-free public data plus the private session
            // keys. The latter never appear in JSON, logs or audit records.
            session_keys.sort();
            cancelled.sort();
            let plan = digest(serde_json::to_vec(&(
                field(data, "action"),
                &g.key,
                &reply,
                &self.sources,
                self.members
                    .iter()
                    .map(|m| (m.id, m.version))
                    .collect::<Vec<_>>(),
                &session_keys,
                &cancelled,
            ))?);
            if data["preview"] == true {
                reply["plan"] = json!(plan);
                reply["impact"] = json!(impact);
                reply["sessions"] = json!(session_keys.len());
                reply["requests"] = json!(cancelled.len());
                return Ok((reply, vec![]));
            }
            ensure!(
                data["confirm"] == true && secure_eq(&plan, field(data, "plan")),
                crate::language::Msg("server.team.review")
            );
        }
        let ids = self.members.iter().map(|m| m.id).collect::<Vec<_>>();
        let withdrawn = cancelled.clone();
        let trace = Trace::current();
        let who = g.owner.clone();
        // A localized caption is never part of the approval proof.
        let label = self.label.render(crate::language::resolve("panel", "en"));
        let mut meta = json!({"presentation":self.label});
        trace.add_labels(&mut meta);
        auth.db
            .run(move |c| {
                let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                for m in self.members {
                    let key = format!("member:{}", m.id);
                    if self.remove_member {
                        tx.execute(
                            "DELETE FROM kv WHERE k IN (?1,?2)",
                            [key, crate::auth::member_language_key(m.id)],
                        )?;
                    } else {
                        put(&tx, &key, &m)?;
                    }
                }
                if let Some(group) = self.group {
                    let key = format!("member-group:{}", group.id);
                    if self.remove_group {
                        tx.execute("DELETE FROM kv WHERE k=?1", [key])?;
                    } else {
                        put(&tx, &key, &group)?;
                    }
                }
                for id in withdrawn {
                    let key = format!("receipt:{id}");
                    if let Some(mut item) = get::<Value>(&tx, &key)?
                        && item["state"] == "pending"
                    {
                        item["state"] = json!("cancelled");
                        put(&tx, &key, &item)?;
                    }
                }
                tx.execute(
                    "INSERT INTO events(ts,kind,message,actor,outcome,ip,login,client,method,reason)
                     VALUES(?1,'security',?2,'owner','done',?3,?4,?5,?6,?7)",
                    rusqlite::params![now(), label, trace.ip.map(|v|v.to_string()), who,
                        trace.client, trace.method, trace.reason],
                )?;
                tx.execute(
                    "INSERT INTO event_text(event_id,meta) VALUES(last_insert_rowid(),?)",
                    [meta.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(|error| crate::language::Msg("server.team.commit").because(error))?;
        for id in ids {
            state.revoke_member(id);
        }
        reply["code"] = json!(self.code);
        reply["ok"] = json!(true);
        Ok((reply, cancelled))
    }
}
