//! Hub-side channels. Configuring a sender does not create per-service timers.
//! One bounded queue, one optional Telegram long poll and one periodic evaluation.
#[path = "notify_incidents.rs"]
mod incidents;
#[path = "notify_language.rs"]
mod locales;
pub(crate) use locales::parse_zone;
#[path = "media.rs"]
mod media;
#[path = "messages.rs"]
mod messages;
pub(crate) use messages::DisplayClock;
pub(crate) use messages::ReportKind;
use messages::*;
#[path = "telegram.rs"]
mod telegram;
use crate::{
    language::{Language, Msg, Text},
    metrics::Snapshot,
    node::Node,
    now,
    store::Store,
    util::{field, ident},
};
use anyhow::{Context, Result, bail, ensure};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Notify};

const IDS: [&str; 4] = ["telegram", "discord", "mail", "webhook"];
const TOPICS: [&str; 5] = ["urgent", "load", "deploy", "summary", "updates"];

pub(crate) struct SshPacket {
    pub text: String,
    pub events: u64,
}

fn channel_name(id: &str) -> Result<Text> {
    Ok(match id {
        "telegram" => Text::literal("Telegram"),
        "mail" => Msg("server.report.mail").into(),
        "webhook" => Msg("server.report.webhook").into(),
        "discord" => Text::literal("Discord"),
        _ => bail!(Msg("server.delivery.unknown")),
    })
}

enum Delivery {
    Sent,
    Menu(Arc<telegram::Menu>),
    RetryAfter(i64),
}

// A channel edit may have been prepared before a simultaneous revocation.
// Filter on the connection that reads or commits the config in both cases.
fn active_rules(db: &rusqlite::Connection, cfg: &mut Config) -> Result<()> {
    let ids = db
        .prepare("SELECT substr(k,8) FROM kv WHERE k GLOB 'device:*'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::BTreeSet<_>>>()?;
    cfg.rules.retain(|id, _| id == "local" || ids.contains(id));
    Ok(())
}

pub(crate) fn retire_node(db: &rusqlite::Connection, node: &str) -> Result<()> {
    if let Some(mut cfg) = crate::store::get::<Config>(db, "channels")?
        && cfg.rules.remove(node).is_some()
    {
        crate::store::put(db, "channels", &cfg)?;
    }
    db.execute("DELETE FROM kv WHERE k GLOB 'urgent-overflow:*:'||?1 OR k GLOB 'notify-destination:*:'||?1",[node])?;
    Ok(())
}

// Never identify a recipient by the channel name alone. A route removed
// and re-added (even to the original address) is a new subscription.
#[derive(Default, Serialize, Deserialize)]
struct Destination {
    id: uuid::Uuid,
    since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<i64>,
}

fn last_local_event(db: &rusqlite::Connection) -> Result<i64> {
    Ok(
        db.query_row("SELECT COALESCE(max(id),0) FROM events", [], |row| {
            row.get(0)
        })?,
    )
}

pub(crate) fn update_recipients(
    db: &rusqlite::Connection,
    node: &str,
) -> Result<BTreeMap<String, uuid::Uuid>> {
    live_routes(db, node, "updates")?
        .into_iter()
        .map(|channel| {
            let subscriber = destination(db, "updates", &channel, node)?.id;
            Ok((channel, subscriber))
        })
        .collect()
}

pub(crate) fn enqueue_update<'a>(
    db: &rusqlite::Connection,
    node: &str,
    channel: &str,
    message: impl Into<Content<'a>>,
) -> Result<bool> {
    if !queue_has_room(db, channel)? {
        return Ok(false);
    }
    let message = message.into();
    let (language, zone) = locales::preferences(db, channel)?;
    enqueue(
        db,
        channel,
        node,
        &message.render(language, &DisplayClock::new(&zone), db, node),
        false,
    )?;
    locales::remember(
        db,
        db.last_insert_rowid(),
        channel,
        language,
        &zone,
        message.event(),
        None,
    )?;
    Ok(true)
}

fn destination(
    db: &rusqlite::Connection,
    topic: &str,
    channel: &str,
    node: &str,
) -> Result<Destination> {
    Ok(
        crate::store::get(db, &format!("notify-destination:{topic}:{channel}:{node}"))?
            .unwrap_or_default(),
    )
}

fn reconcile_destinations(
    db: &rusqlite::Connection,
    old: &Config,
    next: &Config,
    replaced: Option<&str>,
) -> Result<()> {
    for (node, rules) in &next.rules {
        for topic in ["urgent", "deploy", "updates"] {
            for dest in rules.routes.get(topic).into_iter().flatten() {
                let unchanged = replaced != Some(dest)
                    && old
                        .rules
                        .get(node)
                        .and_then(|r| r.routes.get(topic))
                        .is_some_and(|routes| routes.contains(dest));
                if !unchanged {
                    crate::store::put(
                        db,
                        &format!("notify-destination:{topic}:{dest}:{node}"),
                        &Destination {
                            id: uuid::Uuid::new_v4(),
                            since: now().saturating_add(1),
                            after: if node == "local" && topic != "updates" {
                                Some(last_local_event(db)?)
                            } else {
                                None
                            },
                        },
                    )?;
                }
            }
        }
    }
    for (node, rules) in &old.rules {
        for topic in ["urgent", "deploy", "updates"] {
            for dest in rules.routes.get(topic).into_iter().flatten() {
                let retained = next
                    .rules
                    .get(node)
                    .and_then(|r| r.routes.get(topic))
                    .is_some_and(|routes| routes.contains(dest));
                if !retained {
                    db.execute(
                        "DELETE FROM kv WHERE k=?1",
                        [format!("notify-destination:{topic}:{dest}:{node}")],
                    )?;
                }
                if topic == "urgent" && (!retained || replaced == Some(dest)) {
                    db.execute(
                        "DELETE FROM kv WHERE k=?1",
                        [format!("urgent-overflow:{dest}:{node}")],
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Channel {
    enabled: bool,
    address: String,
    secret: String,
    user: String,
    from: String,
    port: u16,
    server: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    delete_commands: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    charts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    chart_hours: Option<u16>,
}
impl Channel {
    fn hours(&self) -> u16 {
        self.chart_hours.unwrap_or(6)
    }

    fn public(&self) -> Value {
        json!({"enabled":self.enabled,"address":self.address,"has_secret":!self.secret.is_empty(),
            "user":self.user,"server":self.server,"port":self.port,"from":self.from,
             "delete_commands":self.delete_commands.unwrap_or(true),"charts":self.charts,"chart_hours":self.hours()})
    }
    fn validate(&self, id: &str) -> Result<()> {
        ensure!(
            IDS.contains(&id) && self.secret.len() <= 2048 && self.address.len() <= 300,
            crate::language::Msg("server.delivery.channel")
        );
        if !self.enabled {
            return Ok(());
        }
        ensure!(
            matches!(self.hours(), 1 | 6 | 24 | 168),
            crate::language::Msg("server.delivery.select_period")
        );
        match id {
            "telegram" => {
                // Only private chats have command controls.
                let (bot, key) = self
                    .secret
                    .split_once(':')
                    .ok_or(crate::language::Msg("server.delivery.telegram_token"))?;
                ensure!(
                    bot.parse::<u64>().is_ok()
                        && key.len() >= 16
                        && key
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                    crate::language::Msg("server.delivery.token")
                );
                ensure!(
                    self.address.parse::<u64>().is_ok_and(|v| v > 0),
                    crate::language::Msg("server.delivery.chat")
                );
            }
            "mail" => {
                self.address
                    .parse::<lettre::message::Mailbox>()
                    .map_err(|_| crate::language::Msg("server.delivery.recipient"))?;
                self.from
                    .parse::<lettre::message::Mailbox>()
                    .map_err(|_| crate::language::Msg("server.delivery.sender"))?;
                crate::util::hostname(&self.server)?;
                ensure!(
                    matches!(self.port, 465 | 587)
                        && !self.user.is_empty()
                        && !self.secret.is_empty(),
                    crate::language::Msg("server.delivery.smtp")
                );
            }
            "discord" | "webhook" => {
                let url = url::Url::parse(&self.secret)
                    .map_err(|_| crate::language::Msg("server.delivery.url"))?;
                ensure!(
                    url.scheme() == "https"
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.domain().is_some(),
                    crate::language::Msg("server.delivery.https")
                );
                if id == "discord" {
                    ensure!(
                        url.domain() == Some("discord.com")
                            && url.path().starts_with("/api/webhooks/"),
                        crate::language::Msg("server.delivery.discord")
                    )
                }
            }
            _ => bail!(crate::language::Msg("server.delivery.unknown")),
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    routes: BTreeMap<String, Vec<String>>,
    thresholds: [u8; 3],
    minutes: u16,
    daily: bool,
    hour: u8,
    minute: u8,
    traffic_gb: u32,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            routes: Default::default(),
            thresholds: [85, 90, 90],
            minutes: 5,
            daily: false,
            hour: 9,
            minute: 0,
            traffic_gb: 0,
        }
    }
}
impl Rules {
    fn has_route(&self, topic: &str) -> bool {
        self.routes
            .get(topic)
            .is_some_and(|targets| !targets.is_empty())
    }

    fn summary_routed(&self) -> bool {
        self.has_route("summary")
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.daily || self.summary_routed(),
            crate::language::Msg("server.delivery.daily")
        );
        ensure!(
            self.thresholds.iter().all(|&x| x <= 100)
                && self.minutes >= 1
                && self.minutes <= 1440
                && self.hour < 24
                && self.minute < 60,
            crate::language::Msg("server.delivery.thresholds")
        );
        for (topic, targets) in &self.routes {
            ensure!(
                TOPICS.contains(&topic.as_str())
                    && targets.len() <= 4
                    && targets
                        .iter()
                        .enumerate()
                        .all(|(i, k)| !targets[..i].contains(k))
                    && targets.iter().all(|id| IDS.contains(&id.as_str())),
                crate::language::Msg("server.delivery.category")
            );
        }
        Ok(())
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Config {
    channels: BTreeMap<String, Channel>,
    rules: BTreeMap<String, Rules>,
}
impl Config {
    // Never carry an already-fired alarm across a new routing policy. Other
    // edits (e.g. the graph range) must not duplicate a live incident.
    fn same_route(&self, next: &Self, id: &str, topic: &str) -> bool {
        let (Some(a), Some(b)) = (self.rules.get(id), next.rules.get(id)) else {
            return false;
        };
        if topic == "load" && (a.minutes != b.minutes || a.thresholds != b.thresholds) {
            return false;
        }
        a.routes.get(topic) == b.routes.get(topic)
            && a.routes.get(topic).into_iter().flatten().all(|key| {
                match (self.channels.get(key), next.channels.get(key)) {
                    (Some(a), Some(b)) => {
                        a.enabled == b.enabled
                            && a.secret == b.secret
                            && a.address == b.address
                            && a.server == b.server
                    }
                    _ => false,
                }
            })
    }
}
#[derive(Default, Clone, Copy)]
struct Threshold {
    since: Option<i64>,
    last: Option<i64>,
    alarm: bool,
    missing_recipient: bool,
}
impl Threshold {
    fn evaluate(&mut self, ts: i64, v: Option<f64>, limit: u8, minutes: u16) -> Option<bool> {
        if limit == 0 {
            *self = Self::default();
            return None;
        }
        if self
            .last
            .replace(ts)
            .is_some_and(|last| ts < last || ts.saturating_sub(last) >= 60)
        {
            self.since = None;
        }
        let Some(value) = v else {
            self.since = None;
            return None;
        };
        if value >= limit as f64 {
            let since = *self.since.get_or_insert(ts);
            if !self.alarm && ts - since >= i64::from(minutes) * 60 {
                self.alarm = true;
                return Some(true);
            }
        } else {
            self.since = None;
            if self.alarm && value <= (f64::from(limit) - 3.).max(0.) {
                self.alarm = false;
                return Some(false);
            }
        }
        None
    }
}
#[derive(Clone, Default)]
pub struct Notifications {
    wake: Arc<Notify>,
    ready: Arc<[Notify; 4]>,
    config_lock: Arc<Mutex<()>>,
    client: Arc<tokio::sync::OnceCell<reqwest::Client>>,
    #[cfg(test)]
    test_origin: Option<String>,
    #[cfg(test)]
    test_smtp: Option<(u16, String)>,
}
fn limit_key(channel: &str) -> &'static str {
    match channel {
        "telegram" => "tg-limited",
        "discord" => "discord-limited",
        "webhook" => "webhook-limited",
        _ => "mail-limited",
    }
}

fn discord_url(address: &str) -> Result<url::Url> {
    let mut url = url::Url::parse(address)?;
    let params = url
        .query_pairs()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("wait"))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect::<Vec<_>>();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(params)
        .append_pair("wait", "true");
    Ok(url)
}

async fn response_body(mut res: reqwest::Response) -> Result<Value> {
    let mut bytes = Vec::new();
    while let Some(part) = res.chunk().await? {
        ensure!(
            bytes.len() + part.len() <= 128 * 1024,
            crate::language::Msg("server.delivery.oversize")
        );
        bytes.extend_from_slice(&part);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

async fn delay_for(res: reqwest::Response) -> i64 {
    let header = res
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok());
    let seconds = header.and_then(|s| s.parse::<f64>().ok()).or_else(|| {
        header
            .and_then(|s| {
                time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc2822).ok()
            })
            .map(|date| (date.unix_timestamp() - now()) as f64)
    });
    let seconds = if let Some(n) = seconds {
        n
    } else {
        response_body(res)
            .await
            .ok()
            .and_then(|v| v["retry_after"].as_f64())
            .unwrap_or(15.)
    };
    if seconds.is_finite() {
        seconds.ceil().clamp(1., 86400.) as i64
    } else {
        15
    }
}

fn queue_has_room(c: &rusqlite::Connection, channel: &str) -> Result<bool> {
    Ok(queue_capacity(c, channel)? > 0)
}

fn queue_capacity(c: &rusqlite::Connection, channel: &str) -> Result<usize> {
    let pending: u32 = c.query_row(
        "SELECT count(*) FROM deliveries WHERE state='waiting' AND channel=?",
        [channel],
        |r| r.get(0),
    )?;
    Ok(64_usize.saturating_sub(pending as usize))
}

// Keep a complete bounded UTF-8 payload. Provider limits apply to the
// encoded wire format and must never silently discard the end of a warning.
const MAX_DELIVERY_BYTES: usize = 64 * 1024;

fn check_message(message: &str) -> Result<()> {
    ensure!(
        message.len() <= MAX_DELIVERY_BYTES,
        Msg("server.report.too_large")
    );
    Ok(())
}

fn prune_delivery_cache(c: &rusqlite::Connection) -> Result<()> {
    c.execute(
        "DELETE FROM kv WHERE (k GLOB 'delivery-words:*' OR k GLOB 'delivery-image:*')
        AND NOT EXISTS(SELECT 1 FROM deliveries WHERE id=cast(substr(k,instr(k,':')+1) as integer)
        AND state IN ('waiting','failed','deferred'))",
        [],
    )?;
    Ok(())
}

fn prune_deliveries(c: &rusqlite::Connection) -> Result<()> {
    c.execute("DELETE FROM deliveries WHERE id IN (SELECT id FROM deliveries WHERE state NOT IN ('waiting','deferred') ORDER BY id DESC LIMIT -1 OFFSET 255)",[])?;
    prune_delivery_cache(c)?;
    c.execute(
        "DELETE FROM kv WHERE k GLOB 'incident:*' AND json_extract(v,'$.down')=0
        AND NOT EXISTS(SELECT 1 FROM deliveries WHERE id=json_extract(v,'$.last'))",
        [],
    )?;
    Ok(())
}

fn enqueue(
    c: &rusqlite::Connection,
    channel: &str,
    node: &str,
    message: &str,
    command: bool,
) -> Result<()> {
    check_message(message)?;
    prune_deliveries(c)?;
    if matches!(channel, "telegram" | "discord") {
        // Metadata is tiny and lives only as long as a delivery can be retried.
        c.execute("DELETE FROM kv WHERE (k GLOB 'discord-summary:*' OR k GLOB 'tg-view:*' OR k GLOB 'tg-display:*' OR k GLOB 'tg-clean:*' OR k GLOB 'tg-fresh:*' OR k GLOB 'tg-summary:*' OR k GLOB 'tg-reply:*')
            AND NOT EXISTS (SELECT 1 FROM deliveries WHERE id=cast(substr(k,instr(k,':')+1) as integer) AND state IN ('waiting','failed'))",[])?;
    }
    ensure!(
        queue_has_room(c, channel)?,
        crate::language::Msg("server.delivery.full")
    );
    let due = if command { 0 } else { now() };
    c.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(?1,?2,?3,?4,'waiting',?5,0)",
        rusqlite::params![now(),channel,node,message,due])?;
    Ok(())
}

#[cfg(test)]
async fn queue(store: &Store, channel: &str, node: &str, message: String) -> Result<()> {
    let channel = channel.to_owned();
    let node = node.to_owned();
    store
        .run(move |c| {
            let tx = c.transaction()?;
            enqueue(&tx, &channel, &node, &message, false)?;
            tx.commit()?;
            Ok(())
        })
        .await
}

impl Notifications {
    pub(crate) async fn scheduled(
        &self,
        db: &Store,
        server: &str,
        topic: &'static str,
        key: String,
        period: Value,
        message: impl Into<Scheduled>,
    ) -> Result<Enqueued> {
        let message = message.into();
        let server = server.to_owned();
        let result = db
            .finish_write(move |db| {
                let tx = db.transaction()?;
                let routes = live_routes(&tx, &server, topic)?;
                let result = enqueue_period(
                    &tx,
                    routes.iter(),
                    &server,
                    topic,
                    &key,
                    &period,
                    message.content(),
                )?;
                // If every queue was full, no delivery receipt exists yet.
                // Remember only the last warning period for this job or rule.
                // The warning must never prevent an actual delivery later.
                let warning = format!("notify-warning:{key}");
                if !result.full.is_empty()
                    && crate::store::get::<Value>(&tx, &warning)?.as_ref() != Some(&period)
                {
                    Store::text_writer(
                        "integration",
                        Some((&server, "scheduler", "failed")),
                        Text {
                            key: "server.delivery.not_queued",
                            args: json!({"server":server,
                            "channels":result.full.join(", ")}),
                        },
                        Value::Null,
                    )(&tx)?;
                    crate::store::put(&tx, &warning, &period)?;
                }
                tx.commit()?;
                Ok(result)
            })
            .await?;
        for route in &result.queued {
            self.signal(route);
        }
        Ok(result)
    }

    // Never redirect a reviewed maintenance report to a recipient that
    // replaced the original destination after approval.
    pub(crate) async fn care_routes(
        db: &Store,
        node: &str,
        selected: &[String],
    ) -> Result<(Vec<String>, String)> {
        let cfg = db.load::<Config>("channels").await?.unwrap_or_default();
        let routes = cfg
            .rules
            .get(node)
            .and_then(|v| v.routes.get("summary"))
            .cloned()
            .unwrap_or_default();
        let selected = selected
            .iter()
            .map(|name| {
                ensure!(
                    routes.contains(name),
                    crate::language::Msg("server.delivery.targets")
                );
                let channel = cfg
                    .channels
                    .get(name)
                    .ok_or(crate::language::Msg("server.delivery.disabled"))?;
                ensure!(
                    channel.enabled,
                    crate::language::Msg("server.delivery.disabled")
                );
                Ok((name, channel))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((routes, crate::util::digest(serde_json::to_vec(&selected)?)))
    }
    pub(crate) async fn care_report(
        &self,
        db: &Store,
        node: &str,
        selected: &[String],
        expected: &str,
        period: Value,
        lines: Vec<crate::language::Text>,
    ) -> Result<()> {
        if selected.is_empty() {
            return Ok(());
        }
        let _hold = self.config_lock.lock().await;
        let (_, hash) = Self::care_routes(db, node, selected).await?;
        ensure!(
            hash == expected,
            crate::language::Msg("server.delivery.changed")
        );
        let key = format!("care-receipt:{node}");
        let server = node.to_owned();
        let routes = selected.to_vec();
        let receipt = key.clone();
        let window = period.clone();
        db.finish_write(move |c| {
            let tx = c.transaction()?;
            enqueue_period(
                &tx,
                routes.iter(),
                &server,
                "summary",
                &receipt,
                &window,
                Content::Report(&Report {
                    kind: ReportKind::Care,
                    at: now(),
                    lines,
                    local: String::new(),
                }),
            )?;
            tx.commit()?;
            Ok(())
        })
        .await?;
        for route in selected {
            self.signal(route)
        }
        ensure!(
            db.load::<Value>(&key).await?.as_ref() == Some(&period),
            crate::language::Msg("server.delivery.report")
        );
        Ok(())
    }

    pub(crate) async fn summary_now(
        &self,
        db: &Store,
        server: &str,
        node: &Value,
        period: i64,
        send: bool,
    ) -> Result<Enqueued> {
        let snapshot: crate::metrics::Snapshot =
            serde_json::from_value(node["snapshot"].clone())
                .map_err(|e| crate::language::Msg("server.delivery.server").because(e))?;
        let name = [field(node, "name"), &snapshot.host.name]
            .into_iter()
            .find(|name| !name.trim().is_empty())
            .unwrap_or(server);
        let message = server_summary(&snapshot, name);
        db.record_text(
            "schedule",
            Some((server, "scheduler", "done")),
            message.clone(),
        )
        .await?;
        if !send {
            return Ok(Enqueued::default());
        }
        self.scheduled(
            db,
            server,
            "summary",
            format!("summary:{server}"),
            json!(period),
            ReportKind::Summary.at(snapshot.ts, message),
        )
        .await
    }

    pub(crate) async fn daily_schedules(&self, db: &Store) -> Result<Vec<Value>> {
        let cfg = db
            .run(|db| {
                let mut cfg = crate::store::get::<Config>(db, "channels")?.unwrap_or_default();
                active_rules(db, &mut cfg)?;
                Ok(cfg)
            })
            .await?;
        Ok(cfg.rules.into_iter().filter(|(_,r)|r.daily).map(|(node,r)|
            json!({"action":"summary","id":format!("summary-{node}"),"targets":[node],"title":Msg("server.report.daily"),"labels":{"title":Msg("server.report.daily").presentation()},"cron":format!("{} {} * * *",r.minute,r.hour),"zone":"Europe/Moscow","builtin":"alerts"})).collect())
    }
    async fn client(&self) -> Result<&reqwest::Client> {
        self.client
            .get_or_try_init(|| async {
                reqwest::Client::builder()
                    .no_proxy()
                    .connect_timeout(Duration::from_secs(8))
                    .timeout(Duration::from_secs(35))
                    .redirect(reqwest::redirect::Policy::none())
                    .pool_max_idle_per_host(2)
                    .build()
                    .map_err(|e| crate::language::Msg("server.delivery.client").because(e))
            })
            .await
    }
    pub async fn call(&self, node: &Node, action: &str, data: Value) -> Result<Value> {
        let db = &node.db;
        let _lock = self.config_lock.lock().await;
        let mut cfg = db.load::<Config>("channels").await?.unwrap_or_default();
        // Old configurations could have an active schedule without recipients.
        for rule in cfg.rules.values_mut() {
            rule.daily &= rule.summary_routed();
        }
        let k = field(&data, "channel");
        let target = data["node"].as_str().unwrap_or("local");
        ident(target)?;
        let mut locale_edit = None;
        let mut reset_recipient = false;
        let mut reset_bot = false;
        let old_hours = cfg.channels.get("telegram").map(Channel::hours);
        match action{
            "channels"=>{
                let rules=cfg.rules.get(target).cloned().unwrap_or_default();
                let channels=locales::public(db,cfg).await?;
                return Ok(json!({"channels":channels,"rules":rules}))
            }
            "channel-set"=>{
                let mut fields=data["config"].clone();
                let edit=locales::Edit::extract(k,&mut fields)?;
                if fields.as_object().is_some_and(|o|o.is_empty()) {
                    return edit.preferences_only(db,k).await
                }
                locale_edit=Some(edit);
                let mut ch:Channel=serde_json::from_value(fields).map_err(|_|crate::language::Msg("server.delivery.settings"))?;
                if !ch.enabled{
                    for rules in cfg.rules.values_mut(){
                        for list in rules.routes.values_mut(){list.retain(|v|v!=k)}
                        rules.daily &= rules.summary_routed();
                    }
                    cfg.channels.remove(k);
                    reset_recipient=true;
                    reset_bot=k=="telegram";
                }else{
                    if ch.secret.is_empty(){ch.secret=cfg.channels.get(k).ok_or(crate::language::Msg("server.delivery.connection"))?.secret.clone()}
                    ch.validate(k)?;
                    if let Some(old)=cfg.channels.get(k) && (old.address!=ch.address || old.secret!=ch.secret || old.server!=ch.server || old.user!=ch.user || old.port!=ch.port) {
                        reset_recipient=true;
                        reset_bot=k=="telegram" && old.secret!=ch.secret;
                    }
                    cfg.channels.insert(k.into(),ch);
                }
            }
            "rules-set"=>{
                let rules:Rules=serde_json::from_value(data["rules"].clone()).map_err(|_|crate::language::Msg("server.delivery.thresholds"))?;
                rules.validate()?;
                ensure!(rules.routes.values().flatten().all(|k|cfg.channels.contains_key(k)),crate::language::Msg("server.delivery.already_off"));
                cfg.rules.insert(target.to_owned(),rules);
            }
            "test-channel"=>{
                ensure!(cfg.channels.get(k).is_some_and(|ch|ch.enabled),crate::language::Msg("server.delivery.enable"));
                locales::enqueue_test(db,k,target,&data).await?;
                self.signal(k);return Ok(json!(true))
            }
            "deliveries"=>{
                return db.run(|c|{
                    let mut q=c.prepare("SELECT id,ts,channel,node,message,state,tries,language,event_id
                        FROM deliveries LEFT JOIN delivery_text ON delivery_id=id ORDER BY id DESC LIMIT 100")?;
                    let entries=q.query_map([],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"ts":r.get::<_,i64>(1)?,"channel":r.get::<_,String>(2)?,"node":r.get::<_,String>(3)?,
                        "message":r.get::<_,String>(4)?,"state":r.get::<_,String>(5)?,"tries":r.get::<_,u32>(6)?,
                        "language":r.get::<_,Option<String>>(7)?,"event_id":r.get::<_,Option<i64>>(8)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(Value::Array(entries))
                }).await
            }
            "retry-delivery"=>{
                ensure!(cfg.channels.contains_key(k),crate::language::Msg("server.delivery.connect"));
                let id=data["id"].as_i64().ok_or(crate::language::Msg("server.delivery.test"))?;
                let key=k.to_owned();
                db.run(move|c|{
                    let tx = c.transaction()?;
                    ensure!(queue_has_room(&tx, &key)?, crate::language::Msg("server.delivery.full"));
                    ensure!(tx.execute("UPDATE deliveries SET state='waiting',due=?1,tries=0 WHERE id=?2 AND channel=?3 AND state='failed'",
                        rusqlite::params![now(),id,key])?==1,crate::language::Msg("server.delivery.retry"));
                    tx.commit()?;
                    Ok(())
                }).await?;
                self.signal(k);return Ok(json!(true))
            }
            _=>bail!(crate::language::Msg("server.grant.unknown"))
        }
        let key = k.to_owned();
        let mut value = cfg.clone();
        let editing = (action == "rules-set").then(|| target.to_string());
        db.run(move|c|{
            let tx=c.transaction()?;
            active_rules(&tx,&mut value)?;
            ensure!(editing.is_none_or(|id|value.rules.contains_key(&id)),crate::language::Msg("server.delivery.revoked"));
            if old_hours != value.channels.get("telegram").map(Channel::hours) {
                tx.execute("UPDATE kv SET v=json_remove(v,'$.hours') WHERE k='tg-choice'", [])?;
            }
            if reset_recipient {
                tx.execute("UPDATE deliveries SET state='cancelled' WHERE channel=? AND state IN ('waiting','failed','deferred')",[&key])?;
                tx.execute("DELETE FROM kv WHERE k GLOB ?1",[format!("incident:{key}:*")])?;
                tx.execute("DELETE FROM kv WHERE k=?",[limit_key(&key)])?;
                if key=="telegram" {
                    tx.execute("DELETE FROM kv WHERE k IN ('tg-menu','tg-photo','tg-choice') OR k GLOB 'tg-view:*' OR k GLOB 'tg-display:*' OR k GLOB 'tg-reply:*' OR k GLOB 'tg-clean:*' OR k GLOB 'tg-fresh:*' OR k GLOB 'tg-summary:*'",[])?;
                    if reset_bot { tx.execute("DELETE FROM kv WHERE k IN ('tg-offset','tg-limited')",[])?; }
                }
            }
            let previous=crate::store::get::<Config>(&tx,"channels")?.unwrap_or_default();
            if let Some(edit)=locale_edit {edit.configure(&tx,&key,&previous,&value)?;}
            reconcile_destinations(&tx, &previous, &value, reset_recipient.then_some(key.as_str()))?;
            for (server,rules) in &previous.rules {
                for topic in ["load","urgent"] {
                    for channel in rules.routes.get(topic).into_iter().flatten() {
                        let same=value.rules.get(server).is_some_and(|r| r.routes.get(topic).is_some_and(|v|v.contains(channel)) && (topic!="load" || (rules.minutes==r.minutes && rules.thresholds==r.thresholds)));
                        if same {continue;}
                        tx.execute("UPDATE deliveries SET state='cancelled' WHERE channel=?1 AND node=?2 AND state='deferred'
                            AND coalesce((SELECT json_extract(v,'$') FROM kv WHERE k='incident-topic:'||deliveries.id),'urgent')=?3",
                            rusqlite::params![channel,server,topic])?;
                        tx.execute("DELETE FROM kv WHERE k GLOB ?1 AND (k GLOB ?2)=?3",
                            rusqlite::params![format!("incident:{channel}:{server}:*"),format!("incident:{channel}:{server}:load-*"),topic=="load"])?;
                    }
                }
            }
            tx.execute("DELETE FROM kv WHERE (k GLOB 'incident-parent:*' OR k GLOB 'incident-topic:*' OR k GLOB 'incident-warning:*') AND NOT EXISTS(
                SELECT 1 FROM deliveries WHERE state='deferred' AND k IN ('incident-parent:'||id,'incident-topic:'||id,'incident-warning:'||id))",[])?;
            prune_delivery_cache(&tx)?;
            crate::store::put(&tx,"channels",&value)?;
            tx.commit()?;Ok(())
        }).await?;
        self.wake.notify_one();
        let message = if action == "rules-set" {
            let rule = &cfg.rules[target];
            if rule.daily {
                Text {
                    key: "server.report.daily_enabled",
                    args: json!({"server":target,"time":format!("{:02}:{:02}",rule.hour,rule.minute)}),
                }
            } else {
                Text {
                    key: "server.report.daily_disabled",
                    args: json!({"server":target}),
                }
            }
        } else {
            let name = channel_name(k)?;
            Text {
                key: if cfg.channels.contains_key(k) {
                    "server.report.destination_saved"
                } else {
                    "server.report.destination_disabled"
                },
                args: json!({"name":name}),
            }
        };
        db.record_text("integration", None, message).await?;
        Ok(json!(true))
    }

    async fn deliver(
        &self,
        id: &str,
        ch: &Channel,
        message: &str,
        delivery: (i64, i64),
        wording: &locales::Wording,
        picture: Option<&[u8]>,
    ) -> Result<Option<i64>> {
        if id == "mail" {
            use lettre::message::{MultiPart, SinglePart};
            let title = mail_subject(message, &wording.note);
            let email = Message::builder()
                .from(ch.from.parse()?)
                .to(ch.address.parse()?)
                .subject(title)
                .message_id(Some(format!(
                    "<arivo-{}-{}@arivo.invalid>",
                    delivery.0, delivery.1
                )))
                .multipart(
                    MultiPart::alternative()
                        .singlepart(SinglePart::plain(message.to_owned()))
                        .singlepart(SinglePart::html(mail_body(message, &wording.tag))),
                )?;
            let builder = if ch.port == 465 {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&ch.server)?
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&ch.server)?
            };
            let builder = builder.port(ch.port);
            #[cfg(test)]
            let builder = if let Some((local_port, ca)) = &self.test_smtp {
                use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
                let params = TlsParameters::builder(ch.server.clone())
                    .add_root_certificate(Certificate::from_pem(ca.as_bytes())?)
                    .build()?;
                builder.port(*local_port).tls(if ch.port == 465 {
                    Tls::Wrapper(params)
                } else {
                    Tls::Required(params)
                })
            } else {
                builder
            };
            let transport = builder
                .credentials(Credentials::new(ch.user.clone(), ch.secret.clone()))
                .build();
            transport.send(email).await?;
            return Ok(None);
        }
        let client = self.client().await?;
        if id == "discord" {
            let url = discord_url(&ch.secret)?;
            let rendered = discord_body(message);
            let document = rendered.is_none();
            let content = if let Some(body) = rendered {
                body
            } else {
                discord_body(&wording.note).ok_or(Msg("server.delivery.oversize"))?
            };
            let mut payload = json!({"content":content,"allowed_mentions":{"parse":[]}});
            let mut file = if document { None } else { picture };
            loop {
                let req = if document || file.is_some() {
                    let attachment = if let Some(image) = file {
                        payload["attachments"] = json!([{"id":0,"filename":"arivo.png","description":wording.description}]);
                        media::File::Png(image)
                    } else {
                        payload["attachments"] = json!([{"id":0,"filename":"arivo.txt"}]);
                        media::File::Text(message)
                    };
                    media::upload(
                        client,
                        url.as_str(),
                        &[("payload_json", payload.to_string())],
                        "files[0]",
                        attachment,
                    )
                } else {
                    client.post(url.clone()).json(&payload)
                };
                let res = req.send().await?;
                if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    return Ok(Some(delay_for(res).await));
                }
                if file.is_some() && matches!(res.status().as_u16(), 400 | 413 | 415) {
                    file = None;
                    payload.as_object_mut().unwrap().remove("attachments");
                    continue;
                }
                ensure!(
                    res.status().is_success(),
                    crate::language::Msg("server.delivery.discord_rejected")
                );
                let response = response_body(res).await?;
                ensure!(
                    field(&response, "id").parse::<u64>().is_ok_and(|v| v > 0),
                    crate::language::Msg("server.delivery.discord_unconfirmed")
                );
                return Ok(None);
            }
        }
        ensure!(
            id == "webhook",
            crate::language::Msg("server.delivery.unknown")
        );
        let res = client
            .post(&ch.secret)
            .header(
                "Idempotency-Key",
                format!("arivo-{}-{}", delivery.0, delivery.1),
            )
            .json(&json!({"source":"Arivo","ts":delivery.0,"message":message}))
            .send()
            .await?;
        if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
            || (res.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
                && res.headers().contains_key(reqwest::header::RETRY_AFTER))
        {
            return Ok(Some(delay_for(res).await));
        }
        ensure!(
            res.status().is_success(),
            crate::language::Msg("server.delivery.webhook_rejected")
        );
        let json_response = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            });
        if json_response
            && res.status() != reqwest::StatusCode::NO_CONTENT
            && res.content_length() != Some(0)
        {
            let response = response_body(res).await?;
            ensure!(
                !["ok", "success", "accepted"]
                    .iter()
                    .any(|key| response[key] == false),
                crate::language::Msg("server.delivery.webhook_failed")
            );
        }
        Ok(None)
    }
    pub(crate) fn signal(&self, channel: &str) {
        if let Some(i) = IDS.iter().position(|k| *k == channel) {
            self.ready[i].notify_one();
        }
    }

    // One consumer per channel. A configuration reload never cancels a
    // request whose recipient may have already accepted the message.
    async fn drain(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        key: &'static str,
    ) -> Result<bool> {
        use rusqlite::OptionalExtension;
        let db = &node.db;
        let pending = db
            .run(move |c| {
                if crate::store::get::<i64>(c, limit_key(key))?.is_some_and(|until| until > now()) {
                    return Ok(None);
                }
                let tx = c.transaction()?;
                incidents::promote(&tx, key)?;
                tx.commit()?;
                let next = c
                    .query_row(
                        "SELECT id,ts,message,tries,COALESCE(language,'und')
                FROM deliveries LEFT JOIN delivery_text ON delivery_id=id
                WHERE state='waiting' AND due<=? AND channel=? ORDER BY due=0 DESC,id LIMIT 1",
                        rusqlite::params![now(), key],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, i64>(3)?,
                                r.get::<_, String>(4)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((id, ts, message, tries, language)) = next else {
                    return Ok(None);
                };
                // Read the recipient and the pending row under the same database lock.
                let channel = crate::store::get::<Config>(c, "channels")?
                    .and_then(|mut cfg| cfg.channels.remove(key));
                let wording = locales::Wording::load(c, id, key, &language)?;
                Ok(Some((id, ts, message, tries, channel, wording)))
            })
            .await?;
        let Some((id, ts, message, tries, channel, wording)) = pending else {
            return Ok(false);
        };
        let mut delay = if tries == 0 { 15 } else { 90 };
        let mut rate_limited = false;
        let mut menu = None;
        let state = if let Some(c) = channel.filter(|c| c.enabled) {
            let send = async {
                if key == "telegram" {
                    self.deliver_telegram(node, fleet, id, &c, &message, &wording)
                        .await
                } else {
                    let picture = if key == "discord" && c.charts {
                        media::report_picture(node, fleet, id, c.hours(), &wording).await?
                    } else {
                        None
                    };
                    self.deliver(key, &c, &message, (ts, id), &wording, picture.as_deref())
                        .await
                        .map(|delay| delay.map_or(Delivery::Sent, Delivery::RetryAfter))
                }
            };
            match tokio::time::timeout(Duration::from_secs(12), send).await {
                Ok(Ok(Delivery::Sent)) => "sent",
                Ok(Ok(Delivery::Menu(ack))) => {
                    menu = Some(ack);
                    "sent"
                }
                Ok(Ok(Delivery::RetryAfter(seconds))) => {
                    delay = seconds;
                    rate_limited = true;
                    if tries < 2 { "waiting" } else { "failed" }
                }
                _ if tries < 2 => "waiting",
                _ => "failed",
            }
        } else {
            "cancelled"
        };
        // Once the recipient has replied, retry only this local commit.
        // Releasing the sole consumer while the old row is still waiting
        // could send an already accepted message a second time.
        let due = now() + delay;
        let mut pause = Duration::from_millis(100);
        loop {
            let ack = menu.clone();
            let committed = db.finish_write(move |c| {
                let tx = c.transaction()?;
                let changed = tx.execute(
                    "UPDATE deliveries SET state=?1,tries=tries+1,due=?2 WHERE id=?3 AND state='waiting'",
                    rusqlite::params![state,due,id],
                )?;
                if changed==1 && matches!(state,"sent"|"cancelled") {
                    tx.execute("DELETE FROM kv WHERE k IN ('delivery-words:'||?1,'delivery-image:'||?1)",[id])?;
                }
                if changed == 1 && rate_limited {
                    crate::store::put(&tx, limit_key(key), &due)?;
                    tx.execute(
                        "UPDATE deliveries SET due=?1 WHERE channel=?2 AND state='waiting' AND due<?1",
                        rusqlite::params![due,key],
                    )?;
                }
                let cleanup = if changed == 1 && let Some(ack) = ack {
                    ack.record(&tx)?
                } else {
                    None
                };
                tx.commit()?;
                Ok(cleanup)
            }).await;
            if let Ok(cleanup) = committed {
                if let (Some(task), Some(ack)) = (cleanup, menu) {
                    ack.cleanup(self, task).await;
                }
                return Ok(!rate_limited);
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(Duration::from_secs(10));
        }
    }

    async fn deliveries(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        index: usize,
        mut enabled: tokio::sync::watch::Receiver<[bool; 4]>,
    ) {
        loop {
            let active = enabled.borrow_and_update()[index];
            if active && matches!(self.drain(node, fleet, IDS[index]).await, Ok(true)) {
                continue;
            }
            tokio::select! {
                update=enabled.changed()=>{if update.is_err(){return;}},
                _=self.ready[index].notified()=>{},
                _=tokio::time::sleep(Duration::from_secs(3)),if active=>{}
            }
        }
    }

    pub async fn run(self, node: Node, fleet: crate::fleet::Fleet) {
        let (tx, rx) = tokio::sync::watch::channel([false; 4]);
        tokio::join!(
            self.monitor(node.clone(), fleet.clone(), tx),
            self.deliveries(&node, &fleet, 0, rx.clone()),
            self.deliveries(&node, &fleet, 1, rx.clone()),
            self.deliveries(&node, &fleet, 2, rx.clone()),
            self.deliveries(&node, &fleet, 3, rx)
        );
    }

    async fn monitor(
        &self,
        node: Node,
        fleet: crate::fleet::Fleet,
        enabled: tokio::sync::watch::Sender<[bool; 4]>,
    ) {
        let mut links = BTreeMap::<String, incidents::LinkState>::new();
        let mut thresholds: BTreeMap<String, [Threshold; 3]> = BTreeMap::new();
        let mut previous = Config::default();
        // Establish a tail for legacy subscriptions before waiting on metrics.
        // New local routes already have one from the settings transaction.
        let _ = event_cursors(&node.db, "local").await;
        loop {
            let cfg = match node.db.load::<Config>("channels").await {
                Ok(Some(c)) => c,
                Ok(None) => Config::default(),
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
            };
            thresholds.retain(|id, _| previous.same_route(&cfg, id, "load"));
            links.retain(|id, _| previous.same_route(&cfg, id, "urgent"));
            previous = cfg.clone();
            enabled.send_replace(IDS.map(|id| cfg.channels.get(id).is_some_and(|c| c.enabled)));
            if cfg.channels.is_empty() {
                thresholds.clear();
                links.clear();
                self.wake.notified().await;
                continue;
            }
            let telegram = async {
                if let Some(ch) = cfg.channels.get("telegram").filter(|c| c.enabled) {
                    let mut backoff = 1;
                    loop {
                        let started = tokio::time::Instant::now();
                        let _ = self.telegram(&node, ch, &fleet).await;
                        if started.elapsed() >= Duration::from_secs(25) {
                            backoff = 1;
                        }
                        tokio::time::sleep(Duration::from_secs(backoff)).await;
                        backoff = (backoff * 2).min(30);
                    }
                }
                std::future::pending::<()>().await;
            };
            let activity = async {
                loop {
                    if cfg.rules.keys().any(|k| k != "local")
                        && let Ok(nodes) = fleet.snapshots().await
                    {
                        for (id, name, snapshot) in nodes {
                            let Some(rules) = cfg.rules.get(&id) else {
                                continue;
                            };
                            if !snapshot.is_some_and(|s| s.ts > now() - 60) {
                                continue;
                            }
                            let _ = remote_activity(&node.db, &fleet, &id, &name, rules).await;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            };
            let evaluate = async {
                loop {
                    let _ = self.evaluate(&node, &cfg, &mut thresholds).await;
                    if let Ok(nodes) = fleet.snapshots().await {
                        for (id, name, s) in nodes {
                            let Some(r) = cfg.rules.get(&id) else {
                                continue;
                            };
                            let live = s.filter(|s| s.ts > now() - 60);
                            if r.has_route("urgent") {
                                let _ = links
                                    .entry(id.clone())
                                    .or_default()
                                    .observe(self, &node.db, &id, &name, live.is_some(), now())
                                    .await;
                            }
                            if let Some(s) = live {
                                let _ = evaluate_node(
                                    &node.db,
                                    r,
                                    thresholds.entry(id.clone()).or_default(),
                                    &id,
                                    &name,
                                    &s,
                                    now(),
                                )
                                .await;
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            };
            tokio::select! {
                _=self.wake.notified()=>{},
                _=telegram=>{},
                _=evaluate=>{},
                _=activity=>{},
            }
        }
    }
    async fn evaluate(
        &self,
        node: &Node,
        cfg: &Config,
        states: &mut BTreeMap<String, [Threshold; 3]>,
    ) -> Result<()> {
        let snap = node.metrics.latest.borrow().clone();
        if snap.ts == 0 {
            return Ok(());
        }
        let current = now();
        if let Some(r) = cfg.rules.get("local") {
            evaluate_node(
                &node.db,
                r,
                states.entry("local".into()).or_default(),
                "local",
                &snap.host.name,
                &snap,
                current,
            )
            .await?;
            if r.traffic_gb > 0 && r.has_route("load") {
                let day = time::OffsetDateTime::now_utc().day() as i64;
                let data = node
                    .metrics
                    .traffic(snap.host.interface.clone(), day)
                    .await?;
                traffic_alert(&node.db, "local", &snap.host.name, r, &data).await?;
            }
            if r.has_route("urgent") || r.has_route("deploy") {
                for (after, routes) in event_cursors(&node.db, "local").await? {
                    let page = node.db.event_list(None, None, 100, after).await?;
                    deliver_events(&node.db, "local", &snap.host.name, after, routes, page).await?;
                }
            }
        }
        Ok(())
    }
}
// A recipient blocked on one page must not delay another channel or
// subscribe a newly enabled topic to that backlog. Group equal offsets
// so normal polling still performs just one journal read per node.
struct EventRoute {
    channel: String,
    topic: &'static str,
    subscriber: uuid::Uuid,
}

async fn event_cursors(db: &Store, id: &str) -> Result<BTreeMap<Option<i64>, Vec<EventRoute>>> {
    let node = id.to_owned();
    db.run(move |db| {
        let tx = db.transaction()?;
        let mut offsets = BTreeMap::<_, Vec<_>>::new();
        for topic in ["urgent", "deploy"] {
            for channel in live_routes(&tx, &node, topic)? {
                let mut route = destination(&tx, topic, &channel, &node)?;
                if node == "local" && route.after.is_none() {
                    route.after = Some(last_local_event(&tx)?);
                    crate::store::put(
                        &tx,
                        &format!("notify-destination:{topic}:{channel}:{node}"),
                        &route,
                    )?;
                }
                offsets.entry(route.after).or_default().push(EventRoute {
                    channel,
                    topic,
                    subscriber: route.id,
                });
            }
        }
        tx.commit()?;
        Ok(offsets)
    })
    .await
}

async fn deliver_events(
    db: &Store,
    id: &str,
    name: &str,
    after: Option<i64>,
    routes: Vec<EventRoute>,
    events: Vec<Value>,
) -> Result<()> {
    if after.is_some() && events.is_empty() {
        return Ok(());
    }
    let node = id.to_owned();
    let name = name.to_owned();
    db.finish_write(move |db| {
        let tx = db.transaction()?;
        for EventRoute {
            channel,
            topic,
            subscriber,
        } in routes
        {
            let mut live = destination(&tx, topic, &channel, &node)?;
            // Channel edits, a revoked node or a concurrent poll may have
            // invalidated this page while it was in flight.
            if live.id != subscriber
                || live.after != after
                || !live_routes(&tx, &node, topic)?.contains(&channel)
            {
                continue;
            }
            if let Some(mut cursor) = after {
                // A page is newest first. Even if each row needs a separate
                // message the oldest batch can fit into an empty queue.
                let (language, zone) = locales::preferences(&tx, &channel)?;
                let clock = DisplayClock::new(&zone);
                for batch in events.rchunks(32) {
                    let mut messages = Vec::new();
                    let mut next = cursor;
                    append_events(&mut messages, &name, batch, &mut next, language, &clock);
                    messages.retain(|(kind, _, _)| *kind == topic);
                    if !messages.is_empty() && messages.len() > queue_capacity(&tx, &channel)? {
                        break;
                    }
                    for (_, message, event) in messages {
                        enqueue(&tx, &channel, &node, &message, false)?;
                        locales::remember(
                            &tx,
                            tx.last_insert_rowid(),
                            &channel,
                            language,
                            &zone,
                            event,
                            None,
                        )?;
                    }
                    cursor = next;
                }
                live.after = Some(cursor);
            } else {
                // First successful read on an agent, including an empty
                // journal. Subscriptions with an offset never jump to tail.
                live.after = Some(match events.first() {
                    Some(row) => row["id"]
                        .as_i64()
                        .ok_or(crate::language::Msg("server.delivery.event"))?,
                    None => 0,
                });
            }
            if live.after != after {
                crate::store::put(
                    &tx,
                    &format!("notify-destination:{topic}:{channel}:{node}"),
                    &live,
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    })
    .await
}

fn append_events(
    messages: &mut Vec<(&'static str, String, Option<i64>)>,
    name: &str,
    events: &[Value],
    cursor: &mut i64,
    language: Language,
    clock: &DisplayClock,
) {
    // Deduplicate repeated entries by their original evidence within the
    // displayed minute. Translation must not merge two different events.
    let mut seen = std::collections::BTreeSet::new();
    for event in events.iter().rev() {
        let id = event["id"].as_i64().unwrap_or_default();
        if id <= *cursor {
            continue;
        }
        *cursor = id;
        let topic = match field(event, "kind") {
            "error" => "urgent",
            "security"
                if (event["target"] == "login" && event["outcome"] == "failed")
                    || (event["target"].is_null()
                        && event["outcome"].is_null()
                        && event["presentation"].is_null()
                        && event["message"] == "Неудачная попытка входа") =>
            {
                "urgent"
            }
            "deploy" | "project" => "deploy",
            _ => continue,
        };
        let evidence = [
            "kind", "target", "outcome", "message", "reason", "login", "client", "ip",
        ]
        .map(|k| field(event, k));
        if !seen.insert((event["ts"].as_i64().map(|ts| ts.div_euclid(60)), evidence)) {
            continue;
        }
        let (key, step) = match field(event, "kind") {
            "security" => ("delivery.login", "delivery.review_login"),
            "project" => ("delivery.project", "delivery.review_project"),
            "deploy" => ("delivery.deploy", "delivery.review_deploy"),
            _ => ("delivery.error", "delivery.review_error"),
        };
        let title = language.format(key, &json!({"server":name}));
        let mut line = format!("{title}\n\n{}", event_for(language, event, clock));
        if topic == "deploy" {
            let outcome = match field(event, "outcome") {
                "done" => Some("delivery.completed"),
                "failed" => Some("delivery.failed"),
                "unknown" => Some("delivery.uncertain"),
                _ => None,
            };
            if let Some(key) = outcome {
                line.push('\n');
                line.push_str(&language.format(key, &json!({})));
            }
        }
        line.push_str("\n\n");
        line.push_str(&language.format(step, &json!({})));
        if let Some((_, body, source)) = messages.iter_mut().rev().find(|(t, _, _)| *t == topic)
            && body.encode_utf16().count() + 2 + line.encode_utf16().count() <= 1500
        {
            // A batch has no single originating ID. Its durable cursor
            // covers every included event, including repeated messages.
            *source = None;
            body.push_str("\n\n");
            body.push_str(&line);
        } else {
            messages.push((topic, line, Some(id)));
        }
    }
}

pub(crate) fn live_routes(
    db: &rusqlite::Connection,
    node: &str,
    topic: &str,
) -> Result<Vec<String>> {
    let mut cfg = crate::store::get::<Config>(db, "channels")?.unwrap_or_default();
    active_rules(db, &mut cfg)?;
    Ok(cfg
        .rules
        .get(node)
        .and_then(|r| r.routes.get(topic))
        .into_iter()
        .flatten()
        .filter(|dest| cfg.channels.get(*dest).is_some_and(|c| c.enabled))
        .cloned()
        .collect())
}

#[derive(Debug, Default)]
pub(crate) struct Enqueued {
    pub(crate) queued: Vec<String>,
    pub(crate) full: Vec<String>,
    first: bool,
}

impl Enqueued {
    // Delivery and job success are separate outcomes. No caller should
    // repeat an operation just because one of its recipients was full.
    pub(crate) fn annotate(&self, result: Text) -> Text {
        if self.full.is_empty() {
            return result;
        }
        Text {
            key: "server.detail.also",
            args: json!({"first":result,"second":Msg("server.delivery.report").presentation()}),
        }
    }
}

/// Keep the presentation arguments until the destination is known. Original
/// is for existing plain text that cannot be translated reliably.
pub(crate) enum Scheduled {
    Original(String),
    Message(Text),
    Lines(Vec<Text>),
    Report(Report),
}
impl From<String> for Scheduled {
    fn from(value: String) -> Self {
        Self::Original(value)
    }
}
impl From<Text> for Scheduled {
    fn from(value: Text) -> Self {
        Self::Message(value)
    }
}
impl From<Vec<Text>> for Scheduled {
    fn from(value: Vec<Text>) -> Self {
        Self::Lines(value)
    }
}
impl Scheduled {
    fn content(&self) -> Content<'_> {
        match self {
            Self::Original(value) => Content::Original(value),
            Self::Message(value) => Content::Event(value, None),
            Self::Lines(lines) => Content::Lines(lines),
            Self::Report(report) => Content::Report(report),
        }
    }
}

pub(crate) enum Content<'a> {
    Original(&'a str),
    Event(&'a crate::language::Text, Option<i64>),
    Lines(&'a [crate::language::Text]),
    Report(&'a Report),
    Localized(&'a dyn Fn(Language, &DisplayClock) -> String, Option<i64>),
}

impl<'a> From<&'a str> for Content<'a> {
    fn from(value: &'a str) -> Self {
        Self::Original(value)
    }
}
impl<'a> From<&'a Text> for Content<'a> {
    fn from(text: &'a Text) -> Self {
        Self::Event(text, None)
    }
}
impl Content<'_> {
    fn render(
        &self,
        language: Language,
        clock: &DisplayClock,
        db: &rusqlite::Connection,
        node: &str,
    ) -> String {
        match self {
            Self::Original(value) => value.to_string(),
            Self::Event(text, _) => text.render(language),
            Self::Localized(render, _) => render(language, clock),
            Self::Report(report) => report.render(language, clock, db, node),
            Self::Lines(lines) => lines
                .iter()
                .map(|text| text.render(language))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
    fn event(&self) -> Option<i64> {
        match self {
            Self::Event(_, id) | Self::Localized(_, id) => *id,
            _ => None,
        }
    }
}

// Store the period in the same transaction as the delivery. Keep a receipt
// per destination so a full queue cannot suppress or duplicate another one.
pub(crate) fn enqueue_period<'a>(
    tx: &rusqlite::Connection,
    routes: impl Iterator<Item = &'a String>,
    server: &str,
    topic: &str,
    key: &str,
    period: &Value,
    message: Content<'_>,
) -> Result<Enqueued> {
    // Also honor the single receipt saved by earlier versions.
    if crate::store::get::<Value>(tx, key)?.as_ref() == Some(period) {
        return Ok(Enqueued::default());
    }
    let mut result = Enqueued {
        first: true,
        ..Default::default()
    };
    for channel in routes {
        let receipt = format!("{key}:{channel}");
        if crate::store::get::<Value>(tx, &receipt)?.as_ref() == Some(period) {
            result.first = false;
            continue;
        }
        let room = queue_has_room(tx, channel)?;
        if !room && topic != "urgent" {
            result.full.push(channel.clone());
            continue;
        }
        let (language, zone) = locales::preferences(tx, channel)?;
        let body = message.render(language, &DisplayClock::new(&zone), tx, server);
        // The summary subscription also receives disk scans, cleanup plans
        // and maintenance receipts. They describe no host chart.
        let illustration = match &message {
            Content::Report(report)
                if topic == "summary"
                    && matches!(report.kind, ReportKind::Summary)
                    && report
                        .lines
                        .first()
                        .is_some_and(|line| line.key == "server.report.status")
                    && report.at > 0
                    && report.at.abs_diff(now()) < 60
                    && matches!(channel.as_str(), "telegram" | "discord")
                    && crate::store::get::<Config>(tx, "channels")?.is_some_and(|cfg| {
                        cfg.channels.get(channel).is_some_and(|ch| ch.charts)
                    }) =>
            {
                Some(("/status", report.at))
            }
            _ => None,
        };
        let delivery = if room {
            enqueue(tx, channel, server, &body, false)?;
            Some(tx.last_insert_rowid())
        } else {
            incidents::defer_once(tx, channel, server, &body)?
        };
        if let Some(id) = delivery {
            locales::remember(
                tx,
                id,
                channel,
                language,
                &zone,
                message.event(),
                illustration,
            )?;
            if illustration.is_some() {
                report_metadata(tx, id, channel, server, false)?;
            }
            result.queued.push(channel.clone());
        } else {
            // The bounded urgent queue retained an overflow counter only.
            // Keep the receipt so a retry never counts this event twice.
            result.full.push(channel.clone());
        }
        crate::store::put(tx, &receipt, period)?;
    }
    if result.full.is_empty() && (!result.queued.is_empty() || !result.first) {
        crate::store::put(tx, key, period)?;
    }
    Ok(result)
}

async fn queue_periodic(
    db: &Store,
    rules: &Rules,
    server: &str,
    topic: &'static str,
    key: String,
    period: Value,
    message: impl Into<Scheduled>,
) -> Result<()> {
    let message = message.into();
    let Some(routes) = rules.routes.get(topic).filter(|r| !r.is_empty()).cloned() else {
        return Ok(());
    };
    let server = server.to_string();
    let audit = db
        .finish_write(move |c| {
            let tx = c.transaction()?;
            let result = enqueue_period(
                &tx,
                routes.iter(),
                &server,
                topic,
                &key,
                &period,
                message.content(),
            )?;
            tx.commit()?;
            Ok(
                if result.first && !result.queued.is_empty() && topic == "load" {
                    match message {
                        Scheduled::Message(text) => Some(text),
                        Scheduled::Report(report) => report.lines.into_iter().next(),
                        _ => None,
                    }
                } else {
                    None
                },
            )
        })
        .await?;
    if let Some(message) = audit {
        db.record_text("alert", None, message).await?;
    }
    Ok(())
}

async fn traffic_alert(
    db: &Store,
    id: &str,
    name: &str,
    rules: &Rules,
    report: &Value,
) -> Result<()> {
    let limit = rules.traffic_gb;
    let used = report["data"]
        .as_array()
        .ok_or(crate::language::Msg("server.delivery.traffic"))?
        .iter()
        .flat_map(|v| [&v["rx"], &v["tx"]])
        .filter_map(Value::as_u64)
        .fold(0u64, u64::saturating_add);
    if limit == 0 || used < u64::from(limit) * 1_000_000_000 {
        return Ok(());
    }
    let utc = time::OffsetDateTime::now_utc();
    let period = format!("{:04}-{:02}", utc.year(), utc.month() as u8);
    let key = if id == "local" {
        "traffic-alert".to_owned()
    } else {
        format!("traffic-alert:{id}")
    };
    queue_periodic(
        db,
        rules,
        id,
        "load",
        key,
        json!(period),
        ReportKind::Traffic.at(utc.unix_timestamp(), Text { key:"server.report.traffic",args:json!({
            "server":name,"used":(used as f64/1e7).round()/100.,"limit":limit,"time":clock_label(utc.unix_timestamp())
        })}),
    )
    .await
}

// The agent has no sender credentials. Fetch only the data needed by this
// node's routes and keep a separate cursor for each connected server.
pub(crate) async fn remote_activity(
    db: &Store,
    fleet: &crate::fleet::Fleet,
    id: &str,
    name: &str,
    rules: &Rules,
) -> Result<()> {
    let routed = |topic| rules.has_route(topic);
    if routed("urgent") || routed("deploy") {
        for (after, routes) in event_cursors(db, id).await? {
            let query = after.map_or_else(|| json!({}), |id| json!({"after":id}));
            let data = fleet.call(id, "events", &query).await?;
            let Value::Array(entries) = data else {
                bail!(crate::language::Msg("server.delivery.events"))
            };
            deliver_events(db, id, name, after, routes, entries).await?;
        }
    }
    if routed("load") && rules.traffic_gb > 0 {
        let report = fleet
            .call(
                id,
                "traffic",
                &json!({"days":time::OffsetDateTime::now_utc().day()}),
            )
            .await?;
        traffic_alert(db, id, name, rules, &report).await?;
    }
    Ok(())
}

fn report_metadata(
    c: &rusqlite::Connection,
    id: i64,
    channel: &str,
    server: &str,
    cover: bool,
) -> Result<()> {
    if channel == "telegram" {
        crate::store::put(c, &format!("tg-summary:{id}"), &server)?;
    }
    if channel == "discord" {
        crate::store::put(c, &format!("discord-summary:{id}"), &(server, cover))?;
    }
    Ok(())
}

async fn evaluate_node(
    db: &Store,
    r: &Rules,
    limits: &mut [Threshold; 3],
    id: &str,
    name: &str,
    s: &Snapshot,
    current: i64,
) -> Result<()> {
    let ratio = |n: Option<u64>, tot: u64| {
        if tot > 0 {
            n.map(|v| v as f64 * 100. / tot as f64)
        } else {
            None
        }
    };
    let values = [
        s.usage.cpu,
        ratio(s.usage.ram, s.host.total),
        ratio(s.usage.disk, s.host.capacity),
    ];
    if current - s.ts < 60 {
        if let Some(routes) = r.routes.get("load").filter(|routes| !routes.is_empty())
            && limits.iter().all(|l| l.last.is_none())
            && r.thresholds.iter().any(|t| *t > 0)
        {
            for (limit, count) in limits
                .iter_mut()
                .zip(incidents::load_state(db, id, routes).await?)
            {
                limit.alarm = count > 0;
                limit.missing_recipient = limit.alarm && count < routes.len();
            }
        }
        for i in 0..3 {
            let mut next = limits[i];
            let transition = next.evaluate(s.ts, values[i], r.thresholds[i], r.minutes);
            // Reconcile only on a fresh high reading. The persisted cursor
            // suppresses duplicates for recipients already notified.
            let pending = next.missing_recipient
                && next.alarm
                && values[i].is_some_and(|v| v >= f64::from(r.thresholds[i]));
            if let Some(firing) = transition.or(pending.then_some(true)) {
                let metric = Msg([
                    "server.report.cpu",
                    "server.report.ram",
                    "server.report.disk",
                ][i]);
                let message = Text {
                    key: if firing {
                        "server.report.alarm"
                    } else {
                        "server.report.recovery"
                    },
                    args: json!({"server":name,"metric":metric.presentation(),"value":percent_text(values[i]),
                              "limit":percent_text(Some(f64::from(r.thresholds[i]))),"time":clock_label(s.ts)}),
                };
                incidents::load_transition(db, id, r, i, firing, message.clone(), s.ts).await?;
                next.missing_recipient = false;
                limits[i] = next;
                if transition.is_some() {
                    db.record_text("alert", None, message).await?;
                }
            } else {
                limits[i] = next;
            }
        }
    }
    if r.daily
        && r.summary_routed()
        && let Some(dt) = crate::util::moscow_time(current)
        && dt.hour() == r.hour
        && dt.minute() == r.minute
    {
        queue_periodic(
            db,
            r,
            id,
            "summary",
            format!("summary:{id}"),
            json!(current / 60),
            ReportKind::Summary.at(s.ts, server_summary(s, name)),
        )
        .await?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn local_tls_channels_retry_and_private_telegram_commands() -> Result<()> {
        use axum::{Json, Router, http::StatusCode, routing::post};
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("test.db"))?;
        let node = Node::new(db.clone(), d.path().into(), None);
        let fleet = crate::fleet::Fleet::new(db.clone());
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (send, mut receive) = tokio::sync::mpsc::channel::<Value>(10);
        let retry = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let srv=Router::new().route("/botfixture/getUpdates",post(|Json(data):Json<Value>|async move{
            let items=if data["offset"]==0{
                json!([{"update_id":1,"message":{"chat":{"type":"private","id":900},"from":{"id":900},"text":"/status"}},
                       {"update_id":2,"message":{"chat":{"type":"group","id":100},"from":{"id":100},"text":"/nodes"}},
                       {"update_id":3,"message":{"chat":{"type":"private","id":100},"from":{"id":100},"text":"/status"}}])
            }else{json!([])};
            Json(json!({"ok":true,"result":items}))
        })).fallback(post(move|Json(data):Json<Value>|{
            let tx=send.clone();let flag=retry.clone();
            async move{
                let first=data["source"]=="Arivo"&&flag.swap(false,std::sync::atomic::Ordering::SeqCst);
                let _=tx.send(data).await;
                (if first{StatusCode::TOO_MANY_REQUESTS}else{StatusCode::OK},Json(json!({"id":"288","ok":!first,"result":{"message_id":88}})))
            }
        }));
        let cert = rcgen::generate_simple_self_signed(vec!["notify.test".into()])?;
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
            cert.cert.pem().into_bytes(),
            cert.signing_key.serialize_pem().into_bytes(),
        )
        .await?;
        let server = tokio::spawn(
            axum_server::from_tcp_rustls(listener, tls)?.serve(srv.into_make_service()),
        );
        let base = format!("https://notify.test:{}", addr.port());
        let n = Notifications {
            test_origin: Some(base.clone()),
            ..Default::default()
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .add_root_certificate(reqwest::Certificate::from_der(cert.cert.der())?)
            .resolve("notify.test", addr)
            .timeout(Duration::from_secs(2))
            .build()?;
        assert!(n.client.set(client).is_ok());
        let tg = Channel {
            enabled: true,
            secret: "fixture".into(),
            address: "100".into(),
            ..Default::default()
        };
        let mut cfg = Config::default();
        for key in ["webhook", "discord"] {
            cfg.channels.insert(
                key.into(),
                Channel {
                    enabled: true,
                    secret: format!("{base}/{key}"),
                    ..Default::default()
                },
            );
        }
        cfg.channels.insert("telegram".into(), tg.clone());
        db.save("channels", &cfg).await?;
        tokio::select! {
            r=n.telegram(&node,&tg,&fleet)=>r?,
            _=tokio::time::sleep(Duration::from_millis(450))=>()
        }
        assert_eq!(db.load::<i64>("tg-offset").await?, Some(4));
        queue(&db, "discord", "local", "one".into()).await?;
        queue(&db, "webhook", "local", "two".into()).await?;
        n.drain(&node, &fleet, "telegram").await?;
        n.drain(&node, &fleet, "discord").await?;
        n.drain(&node, &fleet, "webhook").await?;
        let private = receive.try_recv()?;
        assert_eq!(private["chat_id"], "100");
        assert_eq!(receive.try_recv()?["allowed_mentions"]["parse"], json!([]));
        assert_eq!(receive.try_recv()?["message"], "two");
        assert!(receive.try_recv().is_err());
        let items = n.call(&node, "deliveries", json!({})).await?;
        assert_eq!(items[0]["state"], "waiting");
        assert_eq!(items[1]["state"], "sent");
        assert!(db.load::<i64>("webhook-limited").await?.is_some());
        assert!(!n.drain(&node, &fleet, "webhook").await?);
        assert!(receive.try_recv().is_err());
        db.run(|c| {
            crate::store::put(c, "webhook-limited", &0)?;
            c.execute("UPDATE deliveries SET due=0 WHERE state='waiting'", [])?;
            Ok(())
        })
        .await?;
        n.drain(&node, &fleet, "webhook").await?;
        assert_eq!(receive.try_recv()?["message"], "two");
        assert_eq!(
            n.call(&node, "deliveries", json!({})).await?[0]["state"],
            "sent"
        );
        // The maintenance plan selects only the local TLS recipient. Neither
        // duplicates nor a recipient replaced since approval get a message.
        cfg.rules
            .entry("local".into())
            .or_default()
            .routes
            .insert("summary".into(), vec!["webhook".into(), "discord".into()]);
        db.save("channels", &cfg).await?;
        let recipients = vec!["webhook".into()];
        let (_, hash) = Notifications::care_routes(&db, "local", &recipients).await?;
        for _ in 0..2 {
            n.care_report(
                &db,
                "local",
                &recipients,
                &hash,
                json!("window-1"),
                vec![
                    crate::language::Msg("server.care.plan").into(),
                    crate::language::Text::literal("{server}"),
                ],
            )
            .await?;
        }
        n.drain(&node, &fleet, "webhook").await?;
        let report = receive.try_recv()?;
        let body = field(&report, "message");
        assert!(body.starts_with("Maintenance report\nTime  "));
        assert!(body.ends_with(" UTC\n\nMaintenance plan\n{server}\n\nReview the completed and remaining steps under Maintenance → Jobs."));
        assert!(!n.drain(&node, &fleet, "discord").await?);
        assert!(receive.try_recv().is_err());
        cfg.channels.get_mut("webhook").unwrap().secret = format!("{base}/changed");
        db.save("channels", &cfg).await?;
        assert!(
            n.care_report(
                &db,
                "local",
                &recipients,
                &hash,
                json!("window-2"),
                vec![crate::language::Text::literal("stale")]
            )
            .await
            .is_err()
        );
        assert!(
            Notifications::care_routes(&db, "local", &["mail".into()])
                .await
                .is_err()
        );
        server.abort();
        Ok(())
    }
    #[test]
    fn threshold_uses_elapsed_time_and_hysteresis() {
        let mut t = Threshold::default();
        for v in [10, 11, 12, 16, 40, 69] {
            assert_eq!(t.evaluate(v, Some(91.), 90, 1), None)
        }
        assert_eq!(t.evaluate(70, Some(92.), 90, 1), Some(true));
        assert_eq!(t.evaluate(80, Some(97.), 90, 1), None);
        assert_eq!(t.evaluate(90, Some(89.), 90, 1), None);
        assert_eq!(t.evaluate(91, Some(87.), 90, 1), Some(false));
        assert_eq!(t.evaluate(92, Some(86.), 90, 1), None);
        assert_eq!(t.evaluate(99, Some(91.), 0, 1), None)
    }
    #[tokio::test]
    async fn pending_delivery_queue_is_bounded_and_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("db");
        let s = Store::open(&file)?;
        for _ in 0..64 {
            queue(&s, "webhook", "local", "test".into()).await?;
        }
        assert!(
            queue(&s, "webhook", "local", "overflow".into())
                .await
                .is_err()
        );
        drop(s);
        let s = Store::open(&file)?;
        let n = s
            .run(|c| {
                Ok(c.query_row("SELECT count(*) FROM deliveries", [], |r| {
                    r.get::<_, u32>(0)
                })?)
            })
            .await?;
        assert_eq!(n, 64);
        Ok(())
    }
    #[test]
    fn channel_public_view_keeps_secret_private() {
        let ch = Channel {
            enabled: true,
            secret: "https://example.org/hook/hidden".into(),
            ..Default::default()
        };
        assert!(ch.validate("webhook").is_ok());
        assert!(ch.validate("discord").is_err());
        assert!(!ch.public().to_string().contains("hidden"));
    }
}
#[cfg(test)]
#[path = "../tests/cases/notify.rs"]
mod scenarios;

#[cfg(test)]
#[path = "../tests/cases/channels.rs"]
mod channels;

#[cfg(test)]
mod delivery_regressions {
    use super::*;
    #[tokio::test]
    async fn traffic_limit_retries_only_the_full_channel() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        let rules = Rules {
            traffic_gb: 1,
            routes: [("load".to_owned(), vec!["webhook".into(), "mail".into()])].into(),
            ..Default::default()
        };
        for _ in 0..64 {
            queue(&db, "webhook", "local", "old".into()).await?;
        }
        db.save(
            "channels",
            &json!({"rules":{},"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}}}),
        )
        .await?;
        let report = json!({"data":[{"rx":1000000000,"tx":0}]});
        traffic_alert(&db, "local", "box", &rules, &report).await?;
        assert!(db.load::<String>("traffic-alert").await?.is_none());
        db.run(|c| {
            c.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
            Ok(())
        })
        .await?;
        for _ in 0..2 {
            traffic_alert(&db, "local", "box", &rules, &report).await?;
        }
        let counts = db
            .run(|c| {
                Ok(c.query_row(
                    "SELECT count(*),count(DISTINCT channel) FROM deliveries WHERE state='waiting'",
                    [],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                )?)
            })
            .await?;
        assert_eq!(counts, (2, 2));
        assert_eq!(db.events(Some("alert".into()), 10).await?.len(), 1);
        Ok(())
    }
    #[tokio::test]
    async fn urgent_event_at_start_of_burst_reaches_agent_consumer() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        let node = Node::new(db.clone(), d.path().to_owned(), None);
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
            "rules":{"local":{"routes":{"urgent":["mail","webhook"]}}}}),
        )
        .await?;
        let deliver = async |after, events: Value| -> Result<_> {
            let routes = event_cursors(&db, "local")
                .await?
                .remove(&Some(after))
                .unwrap();
            deliver_events(
                &db,
                "local",
                "box",
                Some(after),
                routes,
                serde_json::from_value(events)?,
            )
            .await?;
            Ok(event_cursors(&db, "local")
                .await?
                .into_keys()
                .flatten()
                .collect::<Vec<_>>())
        };
        event_cursors(&db, "local").await?;
        db.audit("error", "first important failure").await?;
        for _ in 0..100 {
            db.audit("network", "regular event").await?;
        }
        let v = node.call("events", json!({"after":0})).await?;
        assert_eq!(v[0]["id"], 100);
        assert_eq!(v[99]["id"], 1);
        let next = node.call("events", json!({"after":100})).await?;
        assert_eq!(next.as_array().unwrap().len(), 1);
        assert_eq!(next[0]["id"], 101);
        for _ in 0..64 {
            queue(&db, "webhook", "local", "old".into()).await?;
        }
        assert_eq!(deliver(0, v.clone()).await?, [0, 100]);
        db.audit("error", "second page").await?;
        let next = node.call("events", json!({"after":100})).await?;
        assert_eq!(deliver(100, next.clone()).await?, [0, 102]);
        let offsets = event_cursors(&db, "local").await?;
        assert_eq!(offsets[&Some(102)][0].channel, "mail");
        assert_eq!(offsets[&Some(0)][0].channel, "webhook");
        db.run(|c| {
            c.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
            Ok(())
        })
        .await?;
        assert_eq!(deliver(0, v).await?, [100, 102]);
        assert_eq!(deliver(100, next).await?, [102]);
        let counts=db.run(|c| Ok(c.query_row(
            "SELECT count(*),count(DISTINCT channel) FROM deliveries WHERE message LIKE '%first important failure%'",
            [],|r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))
        )?)).await?;
        assert_eq!(counts, (2, 2));
        Ok(())
    }
    #[tokio::test]
    async fn outage_is_not_sustained_cpu_usage() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        let r = Rules::default();
        let mut limits: [Threshold; 3] = Default::default();
        for ts in [1000, 4600] {
            let mut s = Snapshot {
                ts,
                ..Default::default()
            };
            s.usage.cpu = Some(95.);
            evaluate_node(&db, &r, &mut limits, "edge", "box", &s, ts).await?;
            assert!(!limits[0].alarm);
            assert!(db.events(Some("alert".into()), 1).await?.is_empty());
        }
        Ok(())
    }
    #[tokio::test]
    async fn retry_must_respect_the_64_message_limit() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        let node = Node::new(db.clone(), d.path().to_owned(), None);
        let n = Notifications::default();
        n.call(&node,"channel-set",json!({"channel":"webhook","config":{"enabled":true,"secret":"https://example.test/fixture"}})).await?;
        queue(&db, "webhook", "local", "test".into()).await?;
        db.run(|c| {
            c.execute("UPDATE deliveries SET state='failed'", [])?;
            Ok(())
        })
        .await?;
        for _ in 0..64 {
            queue(&db, "webhook", "local", "test".into()).await?;
        }
        let error = n
            .call(&node, "retry-delivery", json!({"channel":"webhook","id":1}))
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.delivery.full"
        );
        for (tag, text) in [
            ("en", "queue full"),
            ("ru", "Очередь"),
            ("de", "Warteschlange voll"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    assert!(
                        error
                            .to_string()
                            .to_lowercase()
                            .contains(&text.to_lowercase())
                    );
                })
                .await;
        }
        let count = db
            .run(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM deliveries WHERE state='waiting'",
                    [],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await?;
        assert_eq!(count, 64);
        Ok(())
    }
}
