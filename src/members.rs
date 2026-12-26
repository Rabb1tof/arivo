//! Invited people use their own passwords and session revocation channels.
//! The installation owner is never converted into a removable member.
use super::{Auth, Grant, INVALID, Owner, State, password};
use crate::{
    now,
    permission::{Mode, Policy},
    trace::Trace,
    util::{digest, field, ident, random_token, secure_eq, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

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
}

impl Member {
    fn public(&self) -> Value {
        json!({"id":self.id,"name":self.name,"role":self.role,"policy":self.policy,
            "pending":self.password.is_none(),"invite_until":self.invite_until})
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
        self.db
            .load::<Member>(&format!("member:{id}"))
            .await?
            .filter(|m| m.password.is_some())
            .context(INVALID)
    }

    pub(super) async fn member_login(&self, action: &str, data: &Value) -> Result<(Uuid, String)> {
        Trace::reason("Проверьте логин и данные пользователя");
        let name = ident(text(data, "name")?)?;
        let owner = self.db.load::<Owner>("owner").await?.context(INVALID)?;
        ensure!(!name.eq_ignore_ascii_case(&owner.name), INVALID);
        let mut member = self
            .db
            .list::<Member>("member:")
            .await?
            .into_iter()
            .find(|m| m.name == name)
            .context(INVALID)?;
        Trace::user(&member.name);
        if action == "join" {
            Trace::method("Приглашение");
            ensure!(
                member.password.is_none()
                    && member.invite_until > now()
                    && secure_eq(&member.invite_hash, &digest(text(data, "code")?.trim())),
                INVALID
            );
            member.password = Some(password(text(data, "password")?, None).await?);
            member.invite_hash.clear();
            member.invite_until = 0;
            self.db
                .save(&format!("member:{}", member.id), &member)
                .await?;
        } else {
            Trace::method("Пароль");
            Trace::reason("Проверьте логин и пароль пользователя");
            password(
                field(data, "password"),
                Some(member.password.context(INVALID)?),
            )
            .await?;
        }
        Trace::reason("Вход подтверждён");
        Ok((member.id, member.name))
    }

    pub async fn team(&self, g: &Grant, data: &Value, nodes: &Value) -> Result<Value> {
        let _hold = self
            .gate
            .try_acquire()
            .context("Уже меняются настройки входа")?;
        ensure!(
            !*g.revoked.borrow() && self.inner.lock().await.sessions.contains_key(&g.key),
            INVALID
        );
        let owner = self.db.load::<Owner>("owner").await?.context(INVALID)?;
        let action = field(data, "action");
        if let Some(id) = g.member {
            let member = self.member(id).await?;
            if action == "password" {
                password(
                    text(data, "password")?,
                    Some(member.password.clone().context(INVALID)?),
                )
                .await?;
                let mut next = member;
                next.password = Some(password(text(data, "new_password")?, None).await?);
                next.version += 1;
                self.db.save(&format!("member:{id}"), &next).await?;
                self.inner.lock().await.revoke_member(id);
                self.db
                    .audit("security", format!("Смена пароля · {}", next.name))
                    .await?;
                return Ok(json!({"ok":true}));
            }
            ensure!(member.role == "owner", "Нужны права владельца");
        }
        let mut team = self.db.list::<Member>("member:").await?;
        if action == "list" {
            team.sort_by(|a, b| a.name.cmp(&b.name));
            return Ok(
                json!({"owner":owner.name,"members":team.iter().map(Member::public).collect::<Vec<_>>()}),
            );
        }
        let new = action == "invite";
        let mut member = if new {
            let name = ident(text(data, "name")?.trim())?;
            ensure!(team.len() < 128, "Достигнут лимит пользователей");
            ensure!(
                !name.eq_ignore_ascii_case(&owner.name)
                    && !team.iter().any(|m| m.name.eq_ignore_ascii_case(name)),
                "Этот логин уже занят"
            );
            Member {
                id: Uuid::new_v4(),
                name: name.into(),
                role: String::new(),
                policy: Policy::default(),
                invite_hash: String::new(),
                invite_until: 0,
                password: None,
                version: 0,
            }
        } else {
            let id = Uuid::parse_str(text(data, "id")?).context("Выберите участника")?;
            ensure!(
                id != owner.id && Some(id) != g.member,
                "Нельзя удалить владельца или изменить собственные права"
            );
            team.into_iter()
                .find(|m| m.id == id)
                .context("Участник не найден")?
        };
        let key = format!("member:{}", member.id);
        let mut code = None;
        let label = match action {
            "invite" | "edit" => {
                let role = text(data, "role")?;
                ensure!(
                    matches!(role, "viewer" | "operator" | "owner"),
                    "Укажите роль"
                );
                member.role = role.into();
                if role == "owner" {
                    ensure!(
                        g.member.is_none() && data["confirm_owner"] == true,
                        "Подтвердите полный доступ владельца"
                    );
                    member.policy = Policy::default();
                } else {
                    let mut policy: Policy = serde_json::from_value(data["policy"].clone())
                        .context("Проверьте права пользователя")?;
                    if role == "viewer" {
                        policy.rights = vec!["read".into()];
                        policy.mode = Mode::Deny;
                        policy.rules.clear();
                    }
                    policy.prepare(nodes)?;
                    member.policy = policy;
                }
                if new {
                    let token = random_token(24);
                    member.invite_hash = digest(&token);
                    member.invite_until = now() + 86400;
                    code = Some(token);
                    "Приглашение пользователя"
                } else {
                    "Изменение прав"
                }
            }
            "revoke" => "Отзыв доступа",
            "reinvite" => {
                ensure!(member.password.is_none(), "Приглашение уже принято");
                let token = random_token(24);
                member.invite_hash = digest(&token);
                member.invite_until = now() + 86400;
                code = Some(token);
                "Новое приглашение"
            }
            _ => bail!("Неизвестное действие пользователя"),
        };
        member.version += 1;
        if action == "revoke" {
            self.db.delete(&key).await?;
        } else {
            self.db.save(&key, &member).await?;
        }
        self.inner.lock().await.revoke_member(member.id);
        self.db
            .audit(
                "security",
                format!("{label} · {} · {}", member.name, member.role),
            )
            .await?;
        Ok(json!({"member":member.public(),"code":code}))
    }
}
