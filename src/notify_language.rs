//! Language is keyed by the configured recipient, separately from the
//! strict Channel document read by older versions of the panel.
use super::{Channel, Config, IDS};
use crate::language::Msg;
use crate::{
    language,
    store::{self, Store},
    util::digest,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

const STALE: Msg = Msg("server.delivery.stale");
const LANGUAGE: Msg = Msg("server.delivery.language");

#[derive(Serialize, Deserialize)]
struct Saved {
    recipient: String,
    language: String,
    revision: Uuid,
}

fn key(id: &str) -> String {
    format!("destination-language:{id}")
}

// Keep credentials and their fingerprint private. The public revision is an
// independent random ID. Edits made during downgrade can replace a recipient.
fn recipient(id: &str, ch: &Channel) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        id,
        &ch.address,
        &ch.secret,
        &ch.server,
        &ch.user,
        ch.port,
    ))?))
}

fn read(db: &Connection, id: &str, ch: &Channel) -> Result<Saved> {
    let recipient = recipient(id, ch)?;
    let raw: Option<String> = db
        .query_row("SELECT v FROM kv WHERE k=?", [key(id)], |row| row.get(0))
        .optional()?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Saved>(&s).ok())
        .filter(|s| s.recipient == recipient)
        .unwrap_or_else(|| Saved {
            recipient,
            language: String::new(),
            revision: Uuid::nil(),
        }))
}

pub(super) async fn public(db: &Store, cfg: Config) -> Result<Value> {
    db.run(move |c| {
        let mut channels = json!({});
        for (id, ch) in cfg.channels {
            let pref = read(c, &id, &ch)?;
            let mut item = ch.public();
            item["language"] = json!(language::resolve(&id, &pref.language).tag());
            item["language_revision"] = json!(pref.revision);
            channels[id] = item;
        }
        Ok(channels)
    })
    .await
}

fn revision(value: Option<&Value>) -> Result<Option<Uuid>> {
    value
        .map(|v| Uuid::parse_str(v.as_str().ok_or(STALE)?).map_err(|_| anyhow::Error::new(STALE)))
        .transpose()
}

pub(super) struct Edit {
    language: Option<&'static str>,
    expected: Option<Uuid>,
}

impl Edit {
    pub(super) fn extract(id: &str, config: &mut Value) -> Result<Self> {
        ensure!(IDS.contains(&id), Msg("server.delivery.destination"));
        let fields = config
            .as_object_mut()
            .ok_or(Msg("server.delivery.settings"))?;
        let expected = revision(fields.remove("language_revision").as_ref())?;
        let language = fields
            .remove("language")
            .map(|value| language::choice(id, value.as_str().ok_or(LANGUAGE)?).ok_or(LANGUAGE))
            .transpose()?;
        ensure!(
            fields.get("enabled").is_some_and(Value::is_boolean)
                || (fields.is_empty() && language.is_some() && expected.is_some()),
            Msg("server.delivery.specify")
        );
        ensure!(
            language.is_none() || fields.get("enabled") != Some(&Value::Bool(false)),
            Msg("server.delivery.disconnect")
        );
        Ok(Self { language, expected })
    }

    pub(super) async fn language_only(&self, db: &Store, id: &str) -> Result<Value> {
        let id = id.to_owned();
        let tag = self.language.ok_or(LANGUAGE)?;
        let expected = self.expected.ok_or(STALE)?;
        db.run(move |c| {
            let tx = c.transaction()?;
            let config = store::get::<Config>(&tx, "channels")?.ok_or(STALE)?;
            let ch = config
                .channels
                .get(&id)
                .filter(|ch| ch.enabled)
                .ok_or(STALE)?;
            let mut saved = read(&tx, &id, ch)?;
            ensure!(saved.revision == expected, STALE);
            if saved.language != tag {
                saved.language = tag.to_owned();
                saved.revision = Uuid::new_v4();
                store::put(&tx, &key(&id), &saved)?;
                Store::text_writer(
                    "integration",
                    None,
                    language::Text {
                        key: "server.delivery.audit",
                        args: json!({"channel":id,"language":tag}),
                    },
                    Value::Null,
                )(&tx)?;
            }
            tx.commit()?;
            Ok(json!({"language":tag,"language_revision":saved.revision}))
        })
        .await
    }

    pub(super) fn configure(
        &self,
        db: &Connection,
        id: &str,
        old: &Config,
        new: &Config,
    ) -> Result<()> {
        let original = old
            .channels
            .get(id)
            .map(|ch| read(db, id, ch))
            .transpose()?;
        if let Some(expected) = self.expected {
            ensure!(
                original.as_ref().is_some_and(|p| p.revision == expected),
                STALE
            );
        }
        let Some(ch) = new.channels.get(id) else {
            db.execute("DELETE FROM kv WHERE k=?", [key(id)])?;
            return Ok(());
        };
        let identity = recipient(id, ch)?;
        let prior = original.filter(|p| p.recipient == identity);
        let tag = self
            .language
            .or_else(|| prior.as_ref().map(|p| p.language.as_str()))
            .unwrap_or("en");
        if prior
            .as_ref()
            .is_some_and(|p| p.language == tag && !p.revision.is_nil())
        {
            return Ok(());
        }
        store::put(
            db,
            &key(id),
            &Saved {
                recipient: identity,
                language: tag.to_owned(),
                revision: Uuid::new_v4(),
            },
        )
    }
}

pub(super) fn destination(db: &Connection, id: &str) -> Result<language::Language> {
    let config = store::get::<Config>(db, "channels")?.ok_or(STALE)?;
    let channel = config
        .channels
        .get(id)
        .filter(|ch| ch.enabled)
        .ok_or(STALE)?;
    Ok(language::resolve(id, &read(db, id, channel)?.language))
}

// Freeze provider-only copy alongside the plain-text body. A retry can
// run after an upgrade that changed the labels or removed the locale.
#[derive(Serialize, Deserialize)]
pub(super) struct Wording {
    pub(super) tag: String,
    pub(super) note: String,
    pub(super) description: String,
}
impl Wording {
    pub(super) fn for_tag(channel: &str, tag: &str) -> Self {
        let locale = language::resolve(channel, tag);
        let note = match channel {
            "telegram" | "discord" => locale.format("delivery.attachment", &json!({})),
            "mail" => locale.format("mail.subject", &json!({})),
            _ => String::new(),
        };
        let description = if channel == "discord" {
            format!(
                "Arivo · {}\n{}",
                locale.format("discord.summary", &json!({})),
                super::legend(locale, "/status")
            )
        } else {
            String::new()
        };
        Self {
            tag: tag.to_owned(),
            note,
            description,
        }
    }

    pub(super) fn load(db: &Connection, id: i64, channel: &str, tag: &str) -> Result<Self> {
        // Old queues carry no auxiliary labels. Invalid optional metadata
        // must never stall the sole consumer or replace the stored body.
        if channel != "webhook" {
            let raw: Option<String> = db
                .query_row(
                    "SELECT v FROM kv WHERE k=?1",
                    [format!("delivery-words:{id}")],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(words) = raw.and_then(|data| serde_json::from_str::<Self>(&data).ok())
                && words.tag == tag
            {
                return Ok(words);
            }
        }
        Ok(Self::for_tag(channel, tag))
    }
}

// A delivery retains its own text and language for the entire retry window.
// Its originating event can legitimately expire before the queue drains.
pub(super) fn remember(
    db: &Connection,
    delivery: i64,
    channel: &str,
    language: language::Language,
    event: Option<i64>,
) -> Result<()> {
    db.execute(
        "INSERT INTO delivery_text(delivery_id, language, event_id) VALUES(?1, ?2, ?3)",
        rusqlite::params![delivery, language.tag(), event],
    )?;
    if channel != "webhook" {
        let mut words = Wording::for_tag(channel, language.tag());
        if channel == "discord"
            && store::get::<(String, bool)>(db, &format!("discord-summary:{delivery}"))?
                .is_some_and(|(_, cover)| cover)
        {
            words.description.push('\n');
            words
                .description
                .push_str(&language.format("delivery.freshness", &json!({})));
        }
        store::put(db, &format!("delivery-words:{delivery}"), &words)?;
    }
    Ok(())
}

pub(super) async fn enqueue_test(db: &Store, id: &str, node: &str, data: &Value) -> Result<()> {
    let expected = revision(data.get("language_revision"))?;
    let id = id.to_owned();
    let node = node.to_owned();
    db.run(move |c| {
        let tx = c.transaction()?;
        let config = store::get::<Config>(&tx, "channels")?.ok_or(STALE)?;
        let ch = config
            .channels
            .get(&id)
            .filter(|ch| ch.enabled)
            .ok_or(STALE)?;
        let pref = read(&tx, &id, ch)?;
        ensure!(expected.is_none_or(|v| v == pref.revision), STALE);
        let language = language::resolve(&id, &pref.language);
        let body = language.format("delivery.check", &json!({}));
        super::enqueue(&tx, &id, &node, &body, false)?;
        let delivery = tx.last_insert_rowid();
        if id == "discord" && ch.charts {
            super::report_metadata(&tx, delivery, &id, &node, true)?;
        }
        remember(&tx, delivery, &id, language, None)?;
        tx.commit()?;
        Ok(())
    })
    .await
}
