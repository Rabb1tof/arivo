//! Only the issuing response contains the bearer value. Rotation changes the
//! secret and generation in one write and invalidates outstanding proposals.
use crate::{
    now,
    permission::{OPS, Policy},
    store::Store,
    util::{digest, field, random_token, secure_eq, text},
};
use anyhow::{Context, Result, bail, ensure};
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
            .context("Укажите дату окончания действия ключа")?,
        None => old
            .filter(|time| *time != 0 || !writes || unlimited)
            .unwrap_or(at + DEFAULT_LIFETIME),
    };
    ensure!(time == 0 || time > at, "Выберите будущую дату");
    ensure!(
        time > 0 || !writes || unlimited,
        "Укажите срок действия ключа с записью. Бессрочную запись разрешает только локальный администратор командой sudo arivo settings --enable unlimited-writes"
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
}

impl Key {
    fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"created":self.created,"expires":self.expires,
            "expired":self.expires>0&&self.expires<=now(),"policy":self.policy,"writes":has_writes(&self.policy)})
    }
    fn issue(&mut self) -> String {
        let token = format!("arivo_k_{}.{}", self.id.simple(), random_token(32));
        self.hash = digest(&token);
        token
    }
    pub async fn active(db: &Store, id: Uuid) -> Result<Self> {
        db.load::<Self>(&format!("api-key:{id}"))
            .await?
            .filter(|k| k.id == id && (k.expires == 0 || k.expires > now()))
            .context("Ключ отозван или истёк")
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
    if action == "list" {
        let mut keys = db.list::<Key>("api-key:").await?;
        keys.sort_by_key(|k| std::cmp::Reverse(k.created));
        return Ok(
            json!({"keys":keys.iter().map(Key::public).collect::<Vec<_>>(),"operations":OPS,"components":crate::packages::COMPONENTS,
                "default_expires":now()+DEFAULT_LIFETIME,
                "unlimited_writes":crate::local_policy::allowed(&nodes[0]["snapshot"]["privileges"],crate::local_policy::Feature::UnlimitedWrites)}),
        );
    }
    let mut key = if action == "create" {
        ensure!(
            db.list::<Key>("api-key:").await?.len() < 128,
            "Слишком много ключей. Отзовите неиспользуемые"
        );
        Key {
            id: Uuid::new_v4(),
            name: String::new(),
            hash: String::new(),
            version: 0,
            expires: 0,
            created: now(),
            policy: Policy::default(),
        }
    } else {
        let id = Uuid::parse_str(text(data, "id")?)?;
        db.load::<Key>(&format!("api-key:{id}"))
            .await?
            .context("Ключ не найден")?
    };
    let slot = format!("api-key:{}", key.id);
    let mut secret = None;
    let label = match action {
        "create" | "edit" => {
            let name = field(data, "name").trim();
            ensure!(
                !name.is_empty() && name.len() <= 64 && !name.chars().any(|c| c.is_control()),
                "Дайте ключу короткое название"
            );
            key.name = name.to_owned();
            key.policy = serde_json::from_value(data["policy"].clone())
                .context("Проверьте параметры доступа")?;
            key.policy.prepare(nodes)?;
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
            if action == "create" {
                secret = Some(key.issue());
                "Выдан"
            } else {
                "Изменён"
            }
        }
        "rotate" => {
            ensure!(
                key.expires == 0 || key.expires > now(),
                "Ключ истёк. Сначала измените срок действия"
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
            "Заменён"
        }
        "revoke" => "Отозван",
        _ => bail!("Неизвестное действие с ключом"),
    };
    key.version += 1;
    if action == "revoke" {
        db.delete(&slot).await?;
    } else {
        db.save(&slot, &key).await?;
    }
    db.audit("security", format!("{label} ключ API · {}", key.name))
        .await?;
    Ok(json!({"key":key.public(),"token":secret}))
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
