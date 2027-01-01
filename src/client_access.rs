//! Manage clients only through the installed service's native interface.
//! Requests carry an instance ID and public selectors, never a provider URL,
//! command, API credential, or a token to be revoked.
use crate::{
    broker::{Task, output, program},
    deploy::Deployment,
    language::{Msg, Text},
    node::Node,
    now, runtime,
    util::{digest, field, ident, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[path = "client_headscale.rs"]
mod headscale;
#[path = "client_instance.rs"]
mod instance;
#[path = "client_outline.rs"]
mod outline;

const UNKNOWN: Msg = Msg("server.client.unknown");
const STALE: Msg = Msg("server.client.stale");
const ENDPOINT: Msg = Msg("server.client.endpoint");
const CAPACITY: usize = 1024;
const CLIENT_PAGE: usize = 256;
const FULL: Msg = Msg("server.client.full");
const INVALID: Msg = Msg("server.client.invalid");
const FORMAT: Msg = Msg("server.client.format");
const OFFLINE: Msg = Msg("server.client.offline");
const UNTRUSTED: Msg = Msg("server.client.untrusted");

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
        let r: Self = serde_json::from_value(data.clone()).map_err(|_| INVALID)?;
        let (project, instance) = r.id.split_once(':').ok_or(INVALID)?;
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
                crate::language::Msg("server.apps.client_name")
            );
            if r.action == "add-user" {
                ensure!(
                    crate::deploy::slug(&r.name) && r.name.as_bytes()[0].is_ascii_lowercase(),
                    crate::language::Msg("server.apps.first_letter")
                );
            }
        } else {
            ensure!(
                r.target.len() == 64 && r.target.bytes().all(|b| b.is_ascii_hexdigit()),
                crate::language::Msg("server.apps.client")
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
    #[serde(skip)]
    subject_label: Option<Text>,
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
    fn public(&self) -> Value {
        let mut row = json!(self);
        if let Some(text) = &self.subject_label {
            row["labels"]["subject"] = json!(text);
        }
        row
    }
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
            subject_label: None,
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

// Wire v1 stores the original public title and effect in reviewed
// summaries. Keep these compatibility fields independent of catalog edits.
struct ActionText {
    title: &'static str,
    impact: &'static str,
    action: Msg,
    effect: Msg,
}
fn action_text(provider: &str, action: &str) -> Result<ActionText> {
    Ok(match (provider, action) {
        ("outline", "issue-key") => ActionText {
            title: "Выдать ключ Outline",
            impact: "Ключ даёт доступ до отзыва. Его получит один раз только владелец, подтвердивший выдачу.",
            action: Msg("server.client.issue"),
            effect: Msg("server.client.issue_effect"),
        },
        ("outline", "revoke-key") => ActionText {
            title: "Отозвать ключ Outline",
            impact: "Все устройства с этим ключом потеряют доступ. Вернуть тот же ключ через Arivo нельзя.",
            action: Msg("server.client.revoke"),
            effect: Msg("server.client.revoke_effect"),
        },
        ("headscale", "add-user") => ActionText {
            title: "Создать пользователя Headscale",
            impact: "Появится учётная запись для привязки устройств. Чтобы подключить устройство, выдайте отдельное приглашение.",
            action: Msg("server.client.create"),
            effect: Msg("server.client.create_effect"),
        },
        ("headscale", "invite") => ActionText {
            title: "Выдать приглашение Headscale",
            impact: "Одно устройство сможет зарегистрироваться в течение 10 минут. Оно получит права выбранного пользователя. Срок приглашения не ограничивает доступ после регистрации.",
            action: Msg("server.client.invite"),
            effect: Msg("server.client.invite_effect"),
        },
        ("headscale", "expire-invite") => ActionText {
            title: "Отозвать приглашение Headscale",
            impact: "Новые регистрации по этому приглашению прекратятся. Уже привязанные узлы останутся подключёнными.",
            action: Msg("server.client.expire"),
            effect: Msg("server.client.expire_effect"),
        },
        ("headscale", "disconnect") => ActionText {
            title: "Отключить узел Headscale",
            impact: "Срок регистрации узла закончится. Для возвращения в сеть понадобится новый вход. Другие узлы и приглашения сохранятся.",
            action: Msg("server.client.disconnect"),
            effect: Msg("server.client.disconnect_effect"),
        },
        _ => bail!(Msg("server.apps.unsupported")),
    })
}

#[derive(Default)]
struct Inventory {
    entries: Vec<Entry>,
    issue_blocked: Option<Msg>,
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
        ensure!(offset <= total, crate::language::Msg("server.apps.clients"));
        let end = offset.saturating_add(CLIENT_PAGE).min(total);
        let blocked = if total >= CAPACITY {
            Some(FULL)
        } else {
            self.issue_blocked
        };
        let entries = self.entries[offset..end]
            .iter()
            .map(Entry::public)
            .collect::<Vec<_>>();
        Ok(
            json!({"id":id,"provider":service.provider,"endpoint":service.endpoint,"local":service.local,
            "entries":entries,"total":total,"offset":offset,"next_offset":(end < total).then_some(end),
            "capacity_reached":total>=CAPACITY,
            "issue_blocked":blocked.map(Msg::english).unwrap_or_default(),"issue_allowed":blocked.is_none(),"labels":{"issue_blocked":blocked.map(Msg::presentation)}}),
        )
    }

    fn selected(&self, request: &Request) -> Result<&Entry> {
        self.entries
            .iter()
            .find(|e| {
                e.target == request.target && e.action == request.action && !e.action.is_empty()
            })
            .ok_or_else(|| crate::language::Msg("server.apps.active_record").into())
    }
    fn review(&self, service: &instance::Service, r: &Request) -> Result<Value> {
        let current = now();
        let prepared = r.prepared.unwrap_or(current);
        ensure!(
            prepared <= current && prepared > current - 900,
            crate::language::Msg("server.apps.elapsed")
        );
        let copy = action_text(&service.provider, &r.action)?;
        if matches!(r.action.as_str(), "issue-key" | "add-user" | "invite") {
            ensure!(self.entries.len() < CAPACITY, FULL);
        }
        if r.operation()? == "client-issue"
            && let Some(reason) = self.issue_blocked
        {
            bail!(reason);
        }
        let mut labels =
            json!({"title":copy.action.presentation(),"impact":copy.effect.presentation()});
        let recipient =
            if r.target.is_empty() {
                ensure!(
                    !self.entries.iter().any(|e| matches!(e.kind, "key" | "user")
                        && e.title.eq_ignore_ascii_case(&r.name)),
                    crate::language::Msg("server.apps.name_taken")
                );
                r.name.clone()
            } else {
                let row = self.selected(r)?;
                let mut display = row.title.clone();
                if !row.reference.is_empty() && row.reference != row.title {
                    display.push_str(" · ");
                    display.push_str(&row.reference);
                }
                if !row.subject.is_empty() && row.subject != row.title {
                    if let Some(text) = &row.subject_label {
                        labels["recipient"] = json!(Text {
                            key: "server.client.recipient",
                            args: json!({"target":display,"subject":text})
                        });
                    }
                    display.push_str(" · ");
                    display.push_str(&row.subject);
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
            "title":copy.title,"impact":copy.impact,"recipient":recipient,"labels":labels,"endpoint":service.endpoint,"local":service.local,
            "valid_for":prepared + 900 - current}),
        )
    }
}

// Only recognize labels for the exact provider action or public subject.
// Legacy prose stays available as original text. Client names, references,
// endpoints and one-time values are never interpreted as message IDs.
fn caption(row: &Value, name: &str) -> Option<Text> {
    let raw = row[name].as_str().filter(|v| !v.is_empty())?;
    let supplied = || Text::from_server(&row["labels"][name]);
    match name {
        "title" | "impact" => {
            let copy = action_text(field(row, "provider"), field(row, "action")).ok()?;
            let (source, label) = if name == "title" {
                (copy.title, copy.action)
            } else {
                (copy.impact, copy.effect)
            };
            Some(if raw == source {
                label.into()
            } else {
                Text::original(raw)
            })
        }
        "subject" => {
            let text = supplied()?;
            (headscale::subject_source(&text)?.as_str() == raw).then_some(text)
        }
        "recipient" => {
            let text = supplied()?;
            if text.key != "server.client.recipient" {
                return None;
            }
            let target = text.args["target"].as_str()?;
            let subject = Text::from_server(&text.args["subject"])?;
            let source = headscale::subject_source(&subject)?;
            (raw == format!("{target} · {source}")).then_some(text)
        }
        "issue_blocked" => {
            if row["capacity_reached"] == true {
                return Some(FULL.into());
            }
            if row["provider"] == "outline" && supplied().is_some_and(|text| text.key == ENDPOINT.0)
            {
                Some(ENDPOINT.into())
            } else {
                Some(Text::original(raw))
            }
        }
        _ => None,
    }
}

pub(crate) fn review_labels(row: &Value, summary: &mut crate::review_text::ReviewText) {
    for (field, key) in [
        ("Действие", "title"),
        ("Последствия", "impact"),
        ("Получатель", "recipient"),
    ] {
        if let Some(text) = caption(row, key) {
            summary.set(field, text);
        }
    }
}

fn display(row: &mut Value, fields: &[&str]) {
    if !row.is_object() {
        return;
    }
    let mut labels = crate::language::Labels::default();
    let mut rendered = json!({});
    for key in fields {
        if let Some(text) = caption(row, key) {
            rendered[*key] = json!(text.to_string());
            labels.set(key, text);
        }
    }
    let object = row.as_object_mut().unwrap();
    object.remove("labels");
    object.remove("display");
    if rendered.as_object().is_some_and(|v| !v.is_empty()) {
        object.insert("labels".into(), json!(labels));
        object.insert("display".into(), rendered);
    }
}

pub(crate) fn present(action: &str, row: &mut Value) {
    match action {
        "client-list" => {
            display(row, &["issue_blocked"]);
            for entry in row
                .get_mut("entries")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                display(entry, &["subject"]);
            }
        }
        "client-plan" => display(row, &["title", "impact", "recipient"]),
        "client-issue" | "client-user" | "client-revoke" => display(row, &["title"]),
        _ => {}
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
    let item = runtime::active(root, &request.id).map_err(|error| UNTRUSTED.because(error))?;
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
    let mut result = json!({"ok":true,"applied":true,"id":request.id,"title":review["title"],"action":request.action,"labels":{"title":review["labels"]["title"]},"provider":service.provider});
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
        .map_err(|e| Msg("server.ssh.await_check").because(e))?;
    let item = node.deployment(&request.id).await?;
    ensure!(
        item.config.id() == request.id
            && matches!(item.config.template.as_str(), "outline" | "headscale"),
        UNTRUSTED
    );
    ensure!(
        item.runtime.running,
        crate::language::Msg("server.apps.stopped")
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
        text(&reply, "title")?;
        let copy = action_text(&item.config.template, &request.action)?;
        let message = Text {
            key: "server.client.confirmed",
            args: json!({"action":copy.action.presentation(),"instance":request.id}),
        };
        node.db
            .record_text(
                "client-access",
                Some((&request.id, "owner", "done")),
                message,
            )
            .await
            .map_err(|e| crate::language::Msg("server.apps.client_write").because(e))?;
    }
    Ok(reply)
}

#[cfg(test)]
#[path = "../tests/cases/client_access.rs"]
mod tests;
