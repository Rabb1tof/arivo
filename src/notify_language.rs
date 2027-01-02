//! Preferences are keyed by the configured recipient, separately from the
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
    // rc.2 rewrites this document on language edits. Join the zone only
    // in memory so the persistent language format stays identical.
    #[serde(skip)]
    timezone: String,
    revision: Uuid,
}

pub(super) fn valid_timezone(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && !value.starts_with('/')
        && value
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"/-+_".contains(&v))
        && value != "Etc/Unknown"
        && jiff::tz::TimeZone::get(value).is_ok_and(|tz| tz.iana_name() == Some(value))
}

pub(crate) fn parse_zone(value: &Value) -> Result<&str> {
    let zone = value.as_str().ok_or(Msg("server.delivery.timezone"))?;
    ensure!(
        zone.is_empty() || valid_timezone(zone),
        Msg("server.delivery.timezone")
    );
    Ok(zone)
}

fn key(id: &str) -> String {
    format!("destination-language:{id}")
}

fn zone_key(id: &str) -> String {
    format!("destination-timezone:{id}")
}

// Called in the same transaction as the shared preference revision.
// Retain only a recipient fingerprint and an explicit display zone.
fn save_zone(db: &Connection, id: &str, recipient: &str, timezone: &str) -> Result<()> {
    if timezone.is_empty() {
        db.execute("DELETE FROM kv WHERE k=?", [zone_key(id)])?;
        return Ok(());
    }
    store::put(db, &zone_key(id), &(recipient, timezone))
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
    let (raw, zone) = db.query_row(
        "SELECT (SELECT v FROM kv WHERE k=?1), (SELECT v FROM kv WHERE k=?2)",
        [key(id), zone_key(id)],
        |row| {
            Ok((
                store::event_metadata(row, 0)?,
                store::event_metadata(row, 1)?,
            ))
        },
    )?;
    let mut pref = raw
        .and_then(|s| serde_json::from_str::<Saved>(&s).ok())
        .filter(|s| s.recipient == recipient)
        .unwrap_or_else(|| Saved {
            recipient,
            language: String::new(),
            timezone: String::new(),
            revision: Uuid::nil(),
        });
    if let Some((owner, timezone)) =
        zone.and_then(|s| serde_json::from_str::<(String, String)>(&s).ok())
        && owner == pref.recipient
        && valid_timezone(&timezone)
    {
        pref.timezone = timezone;
    }
    Ok(pref)
}

pub(super) async fn public(db: &Store, cfg: Config) -> Result<Value> {
    db.run(move |c| {
        let mut channels = json!({});
        for (id, ch) in cfg.channels {
            let pref = read(c, &id, &ch)?;
            let mut item = ch.public();
            item["language"] = json!(language::resolve(&id, &pref.language).tag());
            item["timezone"] = json!(pref.timezone);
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
    timezone: Option<String>,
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
        let timezone = fields
            .remove("timezone")
            .map(|value| parse_zone(&value).map(str::to_owned))
            .transpose()?;
        let preference = language.is_some() || timezone.is_some();
        ensure!(
            fields.get("enabled").is_some_and(Value::is_boolean)
                || (fields.is_empty() && preference && expected.is_some()),
            Msg("server.delivery.specify")
        );
        ensure!(
            !preference || fields.get("enabled") != Some(&Value::Bool(false)),
            Msg("server.delivery.disconnect")
        );
        Ok(Self {
            language,
            timezone,
            expected,
        })
    }

    pub(super) async fn preferences_only(self, db: &Store, id: &str) -> Result<Value> {
        let id = id.to_owned();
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
            let changed_zone = self
                .timezone
                .as_ref()
                .is_some_and(|zone| *zone != saved.timezone);
            if changed_zone || self.language.is_some_and(|tag| tag != saved.language) {
                if let Some(tag) = self.language {
                    saved.language = tag.to_owned();
                }
                if let Some(zone) = self.timezone {
                    saved.timezone = zone;
                }
                saved.revision = Uuid::new_v4();
                store::put(&tx, &key(&id), &saved)?;
                let tag = language::resolve(&id, &saved.language).tag();
                let message = if changed_zone {
                    save_zone(&tx, &id, &saved.recipient, &saved.timezone)?;
                    let zone = if saved.timezone.is_empty() {
                        Msg("server.delivery.default_zone").presentation()
                    } else {
                        language::Text::literal(&saved.timezone)
                    };
                    language::Text {
                        key: "server.delivery.preferences",
                        args: json!({"channel":id,"language":tag,"timezone":zone}),
                    }
                } else {
                    language::Text {
                        key: "server.delivery.audit",
                        args: json!({"channel":id,"language":tag}),
                    }
                };
                Store::text_writer("integration", None, message, Value::Null)(&tx)?;
            }
            tx.commit()?;
            Ok(
                json!({"language":language::resolve(&id, &saved.language).tag(),
                "timezone":saved.timezone,"language_revision":saved.revision}),
            )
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
            db.execute("DELETE FROM kv WHERE k IN (?1,?2)", [key(id), zone_key(id)])?;
            return Ok(());
        };
        let identity = recipient(id, ch)?;
        let prior = original.filter(|p| p.recipient == identity);
        let tag = self
            .language
            .or_else(|| prior.as_ref().map(|p| p.language.as_str()))
            .unwrap_or("en");
        let zone = self
            .timezone
            .as_deref()
            .or_else(|| prior.as_ref().map(|p| p.timezone.as_str()))
            .unwrap_or_default();
        if prior
            .as_ref()
            .is_some_and(|p| p.language == tag && p.timezone == zone && !p.revision.is_nil())
        {
            return Ok(());
        }
        if prior.as_ref().is_none_or(|p| p.timezone != zone) {
            save_zone(db, id, &identity, zone)?;
        }
        store::put(
            db,
            &key(id),
            &Saved {
                recipient: identity,
                language: tag.to_owned(),
                timezone: String::new(),
                revision: Uuid::new_v4(),
            },
        )
    }
}

pub(super) fn destination(db: &Connection, id: &str) -> Result<language::Language> {
    Ok(preferences(db, id)?.0)
}

pub(super) fn preferences(db: &Connection, id: &str) -> Result<(language::Language, String)> {
    let config = store::get::<Config>(db, "channels")?.ok_or(STALE)?;
    let channel = config
        .channels
        .get(id)
        .filter(|ch| ch.enabled)
        .ok_or(STALE)?;
    let pref = read(db, id, channel)?;
    Ok((language::resolve(id, &pref.language), pref.timezone))
}

// Freeze provider-only copy alongside the plain-text body. A retry can
// run after an upgrade that changed the labels or removed the locale.
#[derive(Serialize, Deserialize)]
pub(super) struct Wording {
    pub(super) tag: String,
    pub(super) note: String,
    pub(super) description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_at: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) timezone: String,
}
impl Wording {
    pub(super) fn for_tag(channel: &str, tag: &str) -> Self {
        Self::for_zone(channel, tag, "")
    }

    fn for_zone(channel: &str, tag: &str, zone: &str) -> Self {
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
                super::legend(locale, "/status", zone)
            )
        } else {
            String::new()
        };
        Self {
            tag: tag.to_owned(),
            chart_at: None,
            timezone: zone.to_owned(),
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
                    |row| store::event_metadata(row, 0),
                )
                .optional()?
                .flatten();
            if let Some(words) = raw.and_then(|data| serde_json::from_str::<Self>(&data).ok())
                && words.tag == tag
                && (words.timezone.is_empty() || valid_timezone(&words.timezone))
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
    timezone: &str,
    event: Option<i64>,
    illustration: Option<(&str, i64)>,
) -> Result<()> {
    db.execute(
        "INSERT INTO delivery_text(delivery_id, language, event_id) VALUES(?1, ?2, ?3)",
        rusqlite::params![delivery, language.tag(), event],
    )?;
    if channel != "webhook" {
        let mut words = Wording::for_zone(channel, language.tag(), timezone);
        if let Some((page, at)) = illustration {
            words.chart_at = Some(at);
            if channel == "telegram" {
                // Freeze the legend separately. If no image can be sent,
                // the unchanged durable body is a complete text message.
                words.description = super::legend(language, page, timezone);
            }
        }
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
        let body = [
            language.format("delivery.check", &json!({})),
            language.format("delivery.channel", &json!({"value":super::channel_name(&id)?.render(language)})),
            language.format("delivery.when", &json!({"value":super::DisplayClock::new(&pref.timezone).at(crate::now()).render(language)})),
            String::new(),
            language.format("delivery.check_hint", &json!({})),
        ].join("\n");
        super::enqueue(&tx, &id, &node, &body, false)?;
        let delivery = tx.last_insert_rowid();
        if id == "discord" && ch.charts {
            super::report_metadata(&tx, delivery, &id, &node, true)?;
        }
        remember(&tx, delivery, &id, language, &pref.timezone, None, None)?;
        tx.commit()?;
        Ok(())
    })
    .await
}
