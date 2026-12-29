//! The hub records only public attribution. A read of the original account
//! can finish a missing reply, but can never resend the SSH operation.
use super::*;
use crate::{fleet::Fleet, node::Node};

const STALE: &str = "Состояние уже изменилось. Обновите список назначений";
const NOT_PROVEN: &str = "Сервер не подтвердил результат. Проверьте подключение и ключи пользователя. Повторная команда не отправлена.";

impl Pending {
    fn account(&self, info: &Value) -> Result<u32> {
        ensure!(info["user"] == self.entry.user, MISMATCH);
        let uid = u32::try_from(info["uid"].as_u64().context(MISMATCH)?)?;
        ensure!(
            uid != 0 && self.entry.uid.is_none_or(|old| old == uid),
            MISMATCH
        );
        Ok(uid)
    }

    fn key(&self, row: &Value) -> Result<Uuid> {
        let id = Uuid::parse_str(text(row, "id")?)?;
        ensure!(
            !id.is_nil()
                && row["name"] == self.entry.name
                && row["expires"] == self.entry.expires
                && row["fingerprint"] == self.entry.fingerprint
                && row["assignment"] == json!(self.entry.assignment),
            MISMATCH
        );
        match self.action.as_str() {
            "grant" => ensure!(row["replaces"].is_null(), MISMATCH),
            "rotate" => ensure!(
                self.previous.is_some()
                    && self.previous != Some(id)
                    && row["replaces"] == json!(self.previous),
                MISMATCH
            ),
            "revoke" => ensure!(self.previous == Some(id), MISMATCH),
            _ => bail!(MISMATCH),
        }
        Ok(id)
    }

    pub(super) fn confirmed(&self, reply: &Value) -> Result<(Uuid, u32)> {
        ensure!(
            reply["applied"] == true && reply["action"] == self.action,
            MISMATCH
        );
        if self.action == "rotate" {
            let previous = &reply["previous"];
            ensure!(
                previous["id"] == json!(self.previous)
                    && previous["assignment"] == json!(self.entry.assignment),
                MISMATCH
            );
        }
        Ok((self.key(reply)?, self.account(reply)?))
    }

    fn observed(&self, info: &Value) -> Result<(Uuid, u32)> {
        let uid = self.account(info)?;
        ensure!(
            info["key_management"] == true && info["partial"] != true,
            MISMATCH
        );
        // A missing list, partial list, duplicate ID or changed owner
        // cannot establish that an earlier key has been removed.
        let keys = info["keys"].as_array().context(MISMATCH)?;
        let mut ids = BTreeSet::new();
        let mut found = None;
        for row in keys {
            let id = Uuid::parse_str(text(row, "id")?)?;
            let fingerprint = text(row, "fingerprint")?;
            ensure!(
                !id.is_nil() && ids.insert(id) && !fingerprint.is_empty(),
                MISMATCH
            );
            if fingerprint == self.entry.fingerprint {
                ensure!(found.is_none(), MISMATCH);
                found = Some(self.key(row)?);
            }
        }
        if self.action == "revoke" {
            let id = self.previous.context(MISMATCH)?;
            ensure!(found.is_none() && !ids.contains(&id), MISMATCH);
            return Ok((id, uid));
        }
        Ok((found.context(MISMATCH)?, uid))
    }

    pub(super) fn commit(
        &self,
        db: &Connection,
        proof: Option<(Uuid, u32)>,
        actor: &str,
    ) -> Result<()> {
        let key = receipt(self.request);
        ensure!(get::<Pending>(db, &key)?.as_ref() == Some(self), STALE);
        let mut row = self.entry.clone();
        let verb = if let Some((id, uid)) = proof {
            let target = index(&row.node, &row.user, id);
            if self.action == "revoke" {
                ensure!(
                    get::<Binding>(db, &target)?.as_ref() == Some(&row),
                    MISMATCH
                );
                db.execute("DELETE FROM kv WHERE k=?1", [target])?;
                "Доступ SSH отозван"
            } else {
                // A rotation never creates or reassigns the old key. Its own
                // immutable binding remains until a separate confirmed revoke.
                ensure!(get::<Binding>(db, &target)?.is_none(), MISMATCH);
                row.id = id;
                row.uid = Some(uid);
                put(db, &target, &row)?;
                "Ключ SSH назначен"
            }
        } else {
            "Владелец завершил сверку SSH вручную. Ключи сервера не изменялись"
        };
        db.execute("DELETE FROM kv WHERE k=?1", [key])?;
        put(db, &completed(&row.node, self.request), &true)?;
        event(
            db,
            "security",
            &row.node,
            actor,
            format!(
                "{verb} · {} · {} · {}",
                row.user, row.login, row.fingerprint
            ),
        )
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    Check {
        request_id: Uuid,
    },
    Dismiss {
        request_id: Uuid,
        confirm: bool,
        fingerprint: String,
    },
}

pub(crate) async fn review(
    node: &Node,
    fleet: &Fleet,
    grant: &Grant,
    data: Value,
) -> Result<Value> {
    let request: Request =
        serde_json::from_value(data).context("Проверьте параметры сверки SSH")?;
    let (number, manual) = match request {
        Request::Check { request_id } => (request_id, None),
        Request::Dismiss {
            request_id,
            confirm,
            fingerprint,
        } => {
            ensure!(confirm, "Подтвердите ручную сверку доступа");
            (request_id, Some(fingerprint))
        }
    };
    let g = grant.clone();
    let pending = node
        .db
        .run(move |db| {
            authorize_session(db, &g, true)?;
            ensure!(
                !ACTIVE.lock().unwrap().contains(&number),
                "Команда ещё выполняется. Дождитесь ответа и обновите список"
            );
            get::<Pending>(db, &receipt(number))?.context(STALE)
        })
        .await?;
    ensure!(pending.request == number, STALE);
    let entry = &pending.entry;
    let proof = if let Some(expected) = manual {
        ensure!(expected == entry.fingerprint, STALE);
        ensure!(
            entry.node != "local" || !node.operation_active(&number.to_string()),
            STALE
        );
        None
    } else {
        let data = json!({"user":entry.user});
        let response = if entry.node == "local" {
            node.call("ssh-admin-access", data).await
        } else {
            fleet.call(&entry.node, "ssh-admin-access", &data).await
        };
        let Ok(found) = response.and_then(|body| pending.observed(&body)) else {
            return Ok(json!({"state":"unconfirmed","message":NOT_PROVEN}));
        };
        Some(found)
    };
    let g = grant.clone();
    node.db.finish_write(move |db| {
        let tx = db.transaction()?;
        authorize_session(&tx, &g, true)?;
        if proof.is_some() {
            ensure!(node_available(&tx, &pending.entry.node)?, "Сервер отключён. Проверьте доступ вручную");
        }
        pending.commit(&tx, proof, &g.owner)?;
        tx.commit()?;
        Ok(if proof.is_some() {
            json!({"state":"confirmed","message":"Состояние ключей подтверждено сервером. Назначения обновлены."})
        } else {
            json!({"state":"dismissed","message":"Сверка завершена вручную. Ключи на сервере и подтверждённые назначения сохранены."})
        })
    }).await
}
