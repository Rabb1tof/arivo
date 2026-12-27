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
            "expired":self.expires>0&&self.expires<=now(),"policy":self.policy})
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

pub async fn manage(db: &Store, data: &Value, nodes: &Value) -> Result<Value> {
    let action = text(data, "action")?;
    if action == "list" {
        let mut keys = db.list::<Key>("api-key:").await?;
        keys.sort_by_key(|k| std::cmp::Reverse(k.created));
        return Ok(
            json!({"keys":keys.iter().map(Key::public).collect::<Vec<_>>(),"operations":OPS,"components":crate::packages::COMPONENTS}),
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
            key.expires = data["expires"].as_i64().unwrap_or(0);
            ensure!(
                key.expires == 0 || key.expires > now(),
                "Выберите будущую дату"
            );
            key.policy = serde_json::from_value(data["policy"].clone())
                .context("Проверьте параметры доступа")?;
            key.policy.prepare(nodes)?;
            if action == "create" {
                secret = Some(key.issue());
                "Выдан"
            } else {
                "Изменён"
            }
        }
        "rotate" => {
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
