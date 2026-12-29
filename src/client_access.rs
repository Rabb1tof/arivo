//! Manage clients only through the installed service's native interface.
//! Requests carry an instance ID and public selectors, never a provider URL,
//! command, API credential, or a token to be revoked.
use crate::{
    broker::{Task, output, program},
    deploy::Deployment,
    node::Node,
    now, runtime,
    util::{digest, field, ident, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[path = "client_headscale.rs"]
mod headscale;
#[path = "client_instance.rs"]
mod instance;
#[path = "client_outline.rs"]
mod outline;

const UNKNOWN: &str = "Сервис не подтвердил результат. Обновите список. Если доступ появился, отзовите его перед повторной выдачей.";
const STALE: &str = "Состояние сервиса или клиента изменилось. Проверьте действие заново.";
const CAPACITY: usize = 1024;
const CLIENT_PAGE: usize = 256;
const FULL: &str = "Достигнут предел 1 024 записей. Новая выдача приостановлена. Отзыв доступен в списке. Для очистки старых записей используйте штатные средства сервиса.";
const INVALID: &str = "Проверьте параметры управления клиентами";
const FORMAT: &str = "Сервис вернул неподдерживаемый ответ. Проверьте совместимость версии.";
const OFFLINE: &str = "Сервис недоступен. Проверьте, что инстанс работает, и обновите список.";
const UNTRUSTED: &str = "Не удалось подтвердить шаблон, контейнер или образ. Проверьте установку и обновите инстанс через шаблон.";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    id: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    prepared: Option<i64>,
    #[serde(default)]
    plan: String,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    request_id: Option<uuid::Uuid>,
    #[serde(default)]
    offset: Option<usize>,
}

impl Request {
    pub(crate) fn parse(op: &str, data: &Value) -> Result<Self> {
        let r: Self = serde_json::from_value(data.clone()).context(INVALID)?;
        let (project, instance) = r.id.split_once(':').context(INVALID)?;
        ensure!(
            crate::deploy::slug(project) && crate::deploy::slug(instance),
            INVALID
        );
        if op == "client-list" {
            ensure!(
                r.action.is_empty()
                    && r.target.is_empty()
                    && r.name.is_empty()
                    && r.plan.is_empty(),
                INVALID
            );
            return Ok(r);
        }
        ensure!(r.offset.is_none(), INVALID);
        let name = matches!(r.action.as_str(), "issue-key" | "add-user");
        ensure!(
            name != r.name.is_empty() && name == r.target.is_empty(),
            INVALID
        );
        if name {
            ensure!(
                safe_label(&r.name) && r.name.trim() == r.name,
                "Введите короткое имя без ссылок и секретов"
            );
            if r.action == "add-user" {
                ensure!(
                    crate::deploy::slug(&r.name) && r.name.as_bytes()[0].is_ascii_lowercase(),
                    "Начните с маленькой латинской буквы. Затем можно использовать цифры и дефис"
                );
            }
        } else {
            ensure!(
                r.target.len() == 64 && r.target.bytes().all(|b| b.is_ascii_hexdigit()),
                "Выберите клиента из списка"
            );
        }
        ensure!(
            r.plan.is_empty()
                || r.plan.len() == 64 && r.plan.bytes().all(|b| b.is_ascii_hexdigit()),
            STALE
        );
        let expected = r.operation()?;
        ensure!(op == "client-plan" || op == expected, INVALID);
        Ok(r)
    }
    fn operation(&self) -> Result<&'static str> {
        Ok(match self.action.as_str() {
            "add-user" => "client-user",
            "issue-key" | "invite" => "client-issue",
            "revoke-key" | "expire-invite" | "disconnect" => "client-revoke",
            _ => bail!(INVALID),
        })
    }
}

fn safe_label(label: &str) -> bool {
    !label.is_empty()
        && label.chars().count() <= 32
        && label.chars().any(char::is_alphanumeric)
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-".contains(c))
        && !["hskey-", "tskey-", "arivo_k_", "private key"]
            .iter()
            .any(|v| label.to_ascii_lowercase().contains(v))
}

#[derive(Serialize, Clone)]
struct Entry {
    kind: &'static str,
    title: String,
    reference: String,
    subject: String,
    target: String,
    action: &'static str,
    state: &'static str,
    expires: Option<i64>,
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    owner: Option<String>,
    // A provider can rotate a key in place. Bind review to that exact
    // revision without putting the credential or its digest in any listing.
    #[serde(skip)]
    revision: String,
}

impl Entry {
    fn new(kind: &'static str, id: &str, label: &str, action: &'static str) -> Self {
        let target = digest(format!("{kind}/{id}"));
        let reference = if id.len() <= 16 && id.bytes().all(|c| c.is_ascii_digit()) {
            format!("№ {id}")
        } else {
            format!("№ {}", &target[..8])
        };
        let title = if safe_label(label) {
            label.to_owned()
        } else {
            reference.clone()
        };
        Self {
            kind,
            title,
            reference,
            subject: String::new(),
            id: id.into(),
            owner: None,
            target,
            action,
            state: "active",
            expires: None,
            revision: String::new(),
        }
    }
}

#[derive(Default)]
struct Inventory {
    entries: Vec<Entry>,
    issue_blocked: String,
}
impl Inventory {
    fn validate(&self) -> Result<()> {
        let mut unique = BTreeSet::new();
        ensure!(
            self.entries.iter().all(|r| unique.insert(&r.target)),
            FORMAT
        );
        Ok(())
    }
    // Provider replies are already byte-bounded. Capacity is an admission
    // limit, never a reason to block inspection or revocation.
    fn page(&self, id: &str, service: &instance::Service, offset: usize) -> Result<Value> {
        let total = self.entries.len();
        ensure!(offset <= total, "Список изменился. Обновите клиентов");
        let end = offset.saturating_add(CLIENT_PAGE).min(total);
        Ok(
            json!({"id":id,"provider":service.provider,"endpoint":service.endpoint,"local":service.local,
            "entries":&self.entries[offset..end],"total":total,"offset":offset,"next_offset":(end < total).then_some(end),
            "capacity_reached":total>=CAPACITY,
            "issue_blocked":if total >= CAPACITY { FULL } else { &self.issue_blocked }}),
        )
    }

    fn selected(&self, request: &Request) -> Result<&Entry> {
        self.entries.iter().find(|e|e.target==request.target && e.action==request.action && !e.action.is_empty())
            .context("Выберите действующую запись. Для уже привязанного устройства используйте отключение узла")
    }
    fn review(&self, service: &instance::Service, r: &Request) -> Result<Value> {
        let current = now();
        let prepared = r.prepared.unwrap_or(current);
        ensure!(
            prepared <= current && prepared > current - 900,
            "Прошло более 15 минут. Проверьте действие заново"
        );
        let (title, impact) = match (service.provider.as_str(), r.action.as_str()) {
            ("outline", "issue-key") => (
                "Выдать ключ Outline",
                "Ключ даёт доступ до отзыва. Его получит один раз только владелец, подтвердивший выдачу.",
            ),
            ("outline", "revoke-key") => (
                "Отозвать ключ Outline",
                "Все устройства с этим ключом потеряют доступ. Вернуть тот же ключ через Arivo нельзя.",
            ),
            ("headscale", "add-user") => (
                "Создать пользователя Headscale",
                "Появится учётная запись для привязки устройств. Чтобы подключить устройство, выдайте отдельное приглашение.",
            ),
            ("headscale", "invite") => (
                "Выдать приглашение Headscale",
                "Одно устройство сможет зарегистрироваться в течение 10 минут. Оно получит права выбранного пользователя. Срок приглашения не ограничивает доступ после регистрации.",
            ),
            ("headscale", "expire-invite") => (
                "Отозвать приглашение Headscale",
                "Новые регистрации по этому приглашению прекратятся. Уже привязанные узлы останутся подключёнными.",
            ),
            ("headscale", "disconnect") => (
                "Отключить узел Headscale",
                "Срок регистрации узла закончится. Для возвращения в сеть понадобится новый вход. Другие узлы и приглашения сохранятся.",
            ),
            _ => bail!("Этот сервис не поддерживает выбранное действие"),
        };
        if matches!(r.action.as_str(), "issue-key" | "add-user" | "invite") {
            ensure!(self.entries.len() < CAPACITY, FULL);
        }
        if r.operation()? == "client-issue" {
            ensure!(self.issue_blocked.is_empty(), "{}", self.issue_blocked);
        }
        let recipient =
            if r.target.is_empty() {
                ensure!(
                    !self.entries.iter().any(|e| matches!(e.kind, "key" | "user")
                        && e.title.eq_ignore_ascii_case(&r.name)),
                    "Такое имя уже занято. Обновите список или укажите другое"
                );
                r.name.clone()
            } else {
                let row = self.selected(r)?;
                let mut display = row.title.clone();
                for text in [&row.reference, &row.subject] {
                    if !text.is_empty() && text != &row.title {
                        display.push_str(" · ");
                        display.push_str(text);
                    }
                }
                display
            };
        // Include all persistent identity fields, but not volatile traffic,
        // last-seen timestamps or online state.
        let mut revision = self
            .entries
            .iter()
            .map(|e| {
                (
                    &e.target,
                    &e.title,
                    &e.subject,
                    &e.revision,
                    e.expires,
                    e.action,
                )
            })
            .collect::<Vec<_>>();
        revision.sort();
        let plan = digest(serde_json::to_vec(&(
            service, &r.id, &r.action, &r.target, &r.name, prepared, revision,
        ))?);
        Ok(
            json!({"id":r.id,"provider":service.provider,"operation":r.operation()?,"action":r.action,"prepared":prepared,"plan":plan,
            "title":title,"impact":impact,"recipient":recipient,"endpoint":service.endpoint,"local":service.local,
            "valid_for":prepared + 900 - current}),
        )
    }
}

pub(crate) fn confirm(op: &str, data: &Value, review: &Value) -> Result<()> {
    let r = Request::parse(op, data)?;
    ensure!(
        op == r.operation()?
            && review["operation"] == op
            && review["id"] == r.id
            && review["action"] == r.action
            && r.confirm
            && r.prepared.is_some()
            && review["prepared"].as_i64() == r.prepared
            && !r.plan.is_empty()
            && review["plan"] == r.plan,
        STALE
    );
    Ok(())
}

pub async fn executor(root: &Path, op: &str, release: &str, data: &Value) -> Result<Value> {
    let request = Request::parse(op, data)?;
    let _hold = runtime::lock(root)?;
    let item = runtime::active(root, &request.id).context(UNTRUSTED)?;
    let service = instance::inspect(root, &item, release).await?;
    let provider = if service.provider == "outline" {
        Some(outline::Server::connect(root, &item)?)
    } else {
        None
    };
    let cli = headscale::Cli {
        container: &service.container,
        execute: output,
    };
    let inventory = match &provider {
        Some(server) => server.list().await?,
        None => cli.list().await?,
    };
    inventory.validate()?;
    if op == "client-list" {
        return inventory.page(&request.id, &service, request.offset.unwrap_or_default());
    }
    let review = inventory.review(&service, &request)?;
    if op == "client-plan" {
        return Ok(review);
    }
    confirm(op, data, &review)?;
    let issued = match &provider {
        Some(server) => server.apply(&inventory, &request).await?,
        None => cli.apply(&inventory, &request).await?,
    };
    let mut result = json!({"ok":true,"applied":true,"id":request.id,"title":review["title"],"provider":service.provider});
    if let Some((credential, expires)) = issued {
        result["one_time"] = json!({"credential":credential,"expires":expires,"id":request.id,"provider":service.provider,
            "endpoint":service.endpoint,"recipient":review["recipient"],"local":service.local});
    }
    Ok(result)
}

pub async fn call(node: &Node, op: &str, data: Value) -> Result<Value> {
    let request = Request::parse(op, &data)?;
    let _guard = node
        .checks
        .try_acquire()
        .context("Дождитесь завершения проверки на сервере")?;
    let item = node.deployment(&request.id).await?;
    ensure!(
        item.config.id() == request.id
            && matches!(item.config.template.as_str(), "outline" | "headscale"),
        UNTRUSTED
    );
    ensure!(
        item.runtime.running,
        "Инстанс остановлен. Сначала запустите его"
    );
    let write = !Node::read_only(op);
    let _hold = if write {
        Some(node.write_slot().await?)
    } else {
        None
    };
    let reply = node
        .broker
        .run(Task::ClientAccess {
            action: op.into(),
            release: item.runtime.release,
            data,
        })
        .await?;
    ensure!(
        reply["id"] == request.id && reply["provider"] == item.config.template,
        UNTRUSTED
    );
    if write {
        let message = format!(
            "{} · {} · подтверждено сервисом",
            text(&reply, "title")?,
            request.id
        );
        node.db
            .record(
                "client-access",
                Some((&request.id, "owner", "done")),
                message,
            )
            .await
            .context("Сервис подтвердил изменение, но запись в журнал не удалась. Сверьте список клиентов. Отзовите доступ, если ключ не был получен")?;
    }
    Ok(reply)
}

#[cfg(test)]
#[path = "../tests/cases/client_access.rs"]
mod tests;
