//! Track effective OpenSSH entries independently of the profile directory.
//! Only a confirmed executor reply can create or retire an assignment.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    node: String,
    user: String,
    id: Uuid,
    assignment: Uuid,
    member: Option<Uuid>,
    login: String,
    invited: bool,
    name: String,
    expires: i64,
    fingerprint: String,
}

pub(crate) struct Assignment {
    entry: Binding,
    previous: Option<Uuid>,
    action: String,
    request: Uuid,
    actor: String,
}

fn index(node: &str, user: &str, id: Uuid) -> String {
    format!("ssh-binding:{node}:{user}:{id}")
}

pub(super) fn list(db: &Connection, actor: Option<&Grant>) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for mut row in rows::<Binding>(db, "ssh-binding:*")? {
        if actor.is_some_and(|g| row.member != g.member || row.invited) {
            continue;
        }
        let missing = !refresh_login(db, row.member, &mut row.login)?;
        let mut item = json!(row);
        item["expired"] = json!(row.expires > 0 && row.expires <= now());
        item["member_missing"] = json!(missing);
        item["node_missing"] = json!(!node_available(db, &row.node)?);
        result.push(item);
    }
    Ok(result)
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
    let mut entry = get::<Identity>(db, &key)?.context(MISSING)?;
    ensure!(
        entry.usable(db, node, user)? && node_available(db, node)?,
        MISSING
    );
    if let Some(saved) = &old {
        ensure!(
            !saved.invited && entry.invitation.is_none() && saved.member == entry.member,
            "Заменить ключ можно только в рамках одного профиля. Для другого участника выдайте отдельный доступ"
        );
    }
    let params = request.as_object_mut().context(MISSING)?;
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
        "Проверьте действие с ключом SSH"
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
        .unwrap_or_else(|| "Владелец".into());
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
                "Сначала проверьте и подтвердите доступ"
            );
            if action != "revoke" {
                binding.name = label(text(&request, "name")?)?;
                binding.expires = request["expires"].as_i64().context("Укажите срок")?;
                ensure!(
                    binding.expires > now()
                        || binding.expires == 0 && request["confirm_permanent"] == true,
                    "Подтвердите срок доступа"
                );
            }
            if let Some(key) = consumed {
                // The token was spent on submission. The resulting proposal may
                // also authorize only one dispatch, even if a response gets lost.
                tx.execute("DELETE FROM kv WHERE k=?1", [key])?;
            }
            event(
                &tx,
                "security",
                &node,
                &actor,
                format!(
                    "Подтверждено действие SSH · {user} · {} · {}",
                    binding.login, binding.fingerprint
                ),
            )?;
            tx.commit()?;
            let attempt = Assignment {
                entry: binding,
                previous,
                action,
                request: number,
                actor,
            };
            Ok((request, Some(attempt)))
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
    let Some(Assignment {
        mut entry,
        previous,
        action,
        request,
        actor,
    }) = attempt
    else {
        return Ok(());
    };
    let Some(reply) = result else {
        return store.audit("security",format!(
            "Не удалось подтвердить результат действия SSH · {} · {}. Проверьте доступ на сервере",entry.user,entry.fingerprint
        )).await;
    };
    ensure!(
        reply["applied"] == true
            && reply["user"] == entry.user
            && reply["fingerprint"] == entry.fingerprint
            && reply["assignment"] == json!(entry.assignment)
            && reply["action"] == action,
        "Ответ сервера не соответствует назначению. Проверьте ключи SSH на сервере"
    );
    let id = Uuid::parse_str(text(reply, "id")?)?;
    ensure!(
        !id.is_nil() && (action != "revoke" || previous == Some(id)),
        MISSING
    );
    let mut prior = None;
    if action == "rotate" {
        let old = &reply["previous"];
        let target = previous.context(MISSING)?;
        ensure!(old["id"] == json!(target) && target != id, MISSING);
        prior = Some(Binding {
            id: target,
            fingerprint: text(old, "fingerprint")?.into(),
            name: text(old, "name")?.into(),
            expires: old["expires"].as_i64().context(MISSING)?,
            ..entry.clone()
        });
    }
    entry.id = id;
    store
        .finish_write(move |db| {
            let tx = db.transaction()?;
            let receipt = format!("ssh-bound:{}:{request}", entry.node);
            if get::<bool>(&tx, &receipt)?.is_some() {
                return Ok(());
            }
            let k = index(&entry.node, &entry.user, id);
            if action == "revoke" {
                tx.execute("DELETE FROM kv WHERE k=?1", [k])?;
            } else {
                if let Some(prior) = prior {
                    let old = index(&prior.node, &prior.user, prior.id);
                    if get::<Binding>(&tx, &old)?.is_none() {
                        put(&tx, &old, &prior)?;
                    }
                }
                put(&tx, &k, &entry)?;
            }
            put(&tx, &receipt, &true)?;
            event(
                &tx,
                "security",
                &entry.node,
                &actor,
                format!(
                    "{} · {} · {} · {}",
                    if action == "revoke" {
                        "Доступ SSH отозван"
                    } else {
                        "Ключ SSH назначен"
                    },
                    entry.user,
                    entry.login,
                    entry.fingerprint
                ),
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
}
