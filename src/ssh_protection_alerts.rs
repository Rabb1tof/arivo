//! Optional SSH summaries on the hub. Storage contains only settings,
//! bounded cooldowns and remembered IP digests. Never persist journal lines.
use super::*;
use crate::{
    language::{Language, Msg, Text},
    notify::{DisplayClock, SshPacket},
    store::Store,
};
use futures_util::StreamExt;
use std::collections::VecDeque;
use tokio::sync::{Mutex, Notify};

const PREFIX: &str = "ssh-watch:";
const DAY: i64 = 86400;
const WINDOW: i64 = 600;
const HISTORY: usize = 4096;
const CHECK: i64 = 10;
const IDLE: i64 = 60;
static COMMIT: Mutex<()> = Mutex::const_new(());
static TICK: Mutex<()> = Mutex::const_new(());
static WAKE: Notify = Notify::const_new();

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Settings {
    enabled: bool,
    external: bool,
    #[serde(default)]
    all_logins: bool,
    new_ip: bool,
    root: bool,
    failures: bool,
    expiry: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            external: false,
            all_logins: false,
            new_ip: true,
            root: true,
            failures: true,
            expiry: true,
        }
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct Watch {
    node: String,
    revision: Uuid,
    settings: Settings,
    #[serde(default)]
    starts: Starts,
    checked: i64,
    // Agent clocks and successful source reads are independent. Retain the
    // old checked value as a compatibility cursor on the first rc.2 read.
    #[serde(default)]
    journal_through: Option<i64>,
    #[serde(default)]
    keys_through: Option<i64>,
    #[serde(default)]
    polled: i64,
    #[serde(default)]
    gap: i64,
    unavailable: bool,
    journal: Option<bool>,
    keys: Option<bool>,
    partial: bool,
    seen: BTreeMap<String, i64>,
    sent: BTreeMap<String, i64>,
}

// A single journal may be needed for several independent subscriptions.
// Retaining an unread interval for one must not subscribe another to it.
#[derive(Default, Serialize, Deserialize, Clone)]
struct Starts {
    all_logins: i64,
    root: i64,
    new_ip: i64,
    failures: i64,
    external: i64,
}

#[derive(Default)]
struct Burst {
    attempts: VecDeque<(i64, bool)>,
    invalid: usize,
}

// Do not infer the timestamp from localized text. The first contributing
// attempt governs visibility, the threshold crossing is the actual event.
#[derive(Debug)]
#[cfg_attr(test, derive(Serialize))]
struct Notice {
    since: i64,
    at: i64,
    method: Option<LoginMethod>,
    line: Text,
}

impl Notice {
    fn new(at: i64, line: Text) -> Self {
        Self {
            since: at,
            at,
            method: None,
            line,
        }
    }
}

use crate::ssh_admin::stamp;

#[cfg(test)]
fn timestamp(at: i64) -> String {
    stamp(at).english()
}

fn bound(values: &mut BTreeMap<String, i64>, cutoff: i64) {
    values.retain(|_, at| *at >= cutoff);
    if values.len() > HISTORY {
        let mut order = values
            .iter()
            .map(|(key, ts)| (*ts, key.clone()))
            .collect::<Vec<_>>();
        order.sort_unstable();
        for (_, key) in order.into_iter().take(values.len() - HISTORY) {
            values.remove(&key);
        }
    }
}

impl Settings {
    fn logins(&self) -> bool {
        self.all_logins || self.new_ip || self.root || self.failures
    }
}

impl Watch {
    fn configured(mut self, node: &str, settings: Settings, baseline: Option<Snapshot>) -> Self {
        let revision = Uuid::new_v4();
        let Some(snapshot) = baseline else {
            return Self {
                node: node.into(),
                settings,
                revision,
                ..Default::default()
            };
        };
        let old = &self.settings;
        let keep_journal = old.enabled && old.logins() && settings.logins();
        let keep_keys = old.enabled && old.expiry && settings.expiry;
        let at = snapshot.at.max(self.checked);
        let keys_through = if keep_keys {
            self.keys_through.unwrap_or(self.checked)
        } else {
            at
        };
        let start = |was_enabled: bool, prior| {
            if old.enabled && was_enabled {
                prior
            } else {
                at.saturating_add(1)
            }
        };
        // A complete first journal already seeds exact login ordinals and
        // known IPs. A second login after saving, in the same second, must
        // still reach the local inbox. Other opt-ins use the next full second.
        let seed_logins = !keep_journal && snapshot.journal.is_some() && !snapshot.partial;
        self.starts = Starts {
            all_logins: if seed_logins {
                at
            } else {
                start(old.all_logins, self.starts.all_logins)
            },
            root: start(old.root, self.starts.root),
            new_ip: if seed_logins {
                at
            } else {
                start(old.new_ip, self.starts.new_ip)
            },
            failures: start(old.failures, self.starts.failures),
            external: start(old.external, self.starts.external),
        };
        self.node = node.into();
        self.revision = revision;
        self.settings = settings;
        self.unavailable = false;
        self.keys = self.settings.expiry.then_some(snapshot.keys.is_some());
        if keep_journal {
            // Even a successful probe can contain unreported events. Let
            // commit() acknowledge them atomically with the next batch.
            self.journal_through = Some(self.journal_through.unwrap_or(self.checked));
        } else {
            self.collect(snapshot, true);
        }
        self.checked = at;
        self.keys_through = self.settings.expiry.then_some(keys_through);
        self.polled = if keep_keys || keep_journal { 0 } else { now() };
        self
    }

    fn interval(&self) -> i64 {
        if self.settings.enabled && self.settings.logins() && !self.unavailable {
            CHECK
        } else {
            IDLE
        }
    }

    fn since(&self) -> i64 {
        let latest = self.checked;
        // Include the failure window before the earliest unread login,
        // including a burst that began shortly before a journal outage.
        let journal = if self.settings.logins() {
            self.journal_through
                .unwrap_or(latest)
                .saturating_sub(WINDOW)
        } else {
            latest
        };
        if self.settings.expiry {
            journal.min(self.keys_through.unwrap_or(latest))
        } else {
            journal
        }
    }

    fn visible(&self, routes: usize) -> Value {
        json!({"node":self.node,"settings":self.settings,"revision":self.revision,"routes":routes,
            "checked":self.checked,"unavailable":self.unavailable,"journal":self.journal,
            "keys":self.keys,"partial":self.partial,"gap":self.gap})
    }

    fn emit(&mut self, id: String, at: i64, cooldown: i64) -> bool {
        if self
            .sent
            .get(&id)
            .is_some_and(|last| last.saturating_add(cooldown) > at)
        {
            return false;
        }
        self.sent.insert(id, at);
        true
    }

    // Each line carries its earliest contributing observation. A destination
    // added during an outage cannot receive even a summary of earlier events.
    fn collect(&mut self, mut sample: Snapshot, baseline: bool) -> Vec<Notice> {
        let mut notices = Vec::new();
        let clock = sample.at;
        let logins = self.settings.logins();
        let start = if baseline || self.checked == 0 {
            clock
        } else {
            self.checked.min(clock)
        };
        let since = self.journal_through.unwrap_or(start).min(clock);
        let keys_since = self.keys_through.unwrap_or(start).min(clock);
        let floor = clock - DAY;
        let lost = (logins && sample.journal.is_some() && since < floor)
            || (self.settings.expiry && sample.keys.is_some() && keys_since < floor);
        if !baseline && lost {
            self.gap = clock;
            notices.push(Notice::new(
                clock,
                Text {
                    key: "server.ssh_watch.lost",
                    args: json!({"time":stamp(clock)}),
                },
            ));
        }
        if !baseline && logins && sample.partial && !self.partial {
            self.gap = clock;
            notices.push(Notice::new(
                clock,
                Text {
                    key: "server.ssh_watch.partial",
                    args: json!({"time":stamp(clock)}),
                },
            ));
        }
        self.unavailable = false;
        if logins && let Some(ref mut events) = sample.journal {
            let mut windows = BTreeMap::<IpAddr, Burst>::new();
            // Old agents send second-granularity observations, never raw
            // usernames or journal lines. Keep distinct simultaneous logins
            // by ordinal, including when a poll repeats the boundary second.
            let mut same_second = BTreeMap::new();
            events.sort_by_key(|e| e.at);
            for e in events
                .iter()
                .filter(|e| e.at > 0 && e.at <= clock && e.at >= clock - DAY)
            {
                if e.accepted {
                    let addr = digest(e.ip.to_canonical().to_string());
                    let fresh = !self.seen.contains_key(&addr);
                    let last = self.seen.entry(addr.clone()).or_default();
                    *last = (*last).max(e.at);
                    if e.at < since {
                        continue;
                    }
                    let all = self.settings.all_logins && e.at >= self.starts.all_logins;
                    // Track the root-only cooldown even when all logins
                    // are being reported. Turning off all-logins must not
                    // re-announce a root session on the overlapping read.
                    let root_notice = !baseline
                        && e.root
                        && self.settings.root
                        && e.at >= self.starts.root
                        && self.emit(format!("root:{addr}"), e.at, WINDOW);
                    if all {
                        // Old agents omit the login. On recent agents two
                        // users at the same NAT address can reconnect within
                        // one second, even in a different journal order.
                        let login = e
                            .login
                            .as_deref()
                            .filter(|v| crate::ssh_access::valid_login(v))
                            .unwrap_or("");
                        let n = same_second
                            .entry((e.at, e.ip, e.root, login))
                            .or_insert(0_u16);
                        *n = n.saturating_add(1);
                        let mut marker = format!("login:{addr}:{}:{}:{}", e.at, e.root, n);
                        if !login.is_empty() {
                            marker.push(':');
                            marker.push_str(login);
                        }
                        if !self.emit(digest(marker), e.at, 2 * DAY) {
                            continue;
                        }
                    }
                    if baseline {
                        continue;
                    }
                    let root = (all && e.root) || root_notice;
                    let new = fresh && self.settings.new_ip && e.at >= self.starts.new_ip;
                    if new || root || all {
                        let account = e
                            .login
                            .as_deref()
                            .filter(|name| all && !e.root && crate::ssh_access::valid_login(name));
                        let key = match (root, new, account.is_some()) {
                            (true, true, _) => "server.ssh_watch.root_new",
                            (true, false, _) => "server.ssh_watch.root",
                            (false, true, true) => "server.ssh_watch.new_named",
                            (false, true, false) => "server.ssh_watch.new",
                            (false, false, true) => "server.ssh_watch.success_named",
                            (false, false, false) => "server.ssh_watch.success",
                        };
                        let mut args = json!({"time":stamp(e.at),"ip":e.ip});
                        if let Some(user) = account {
                            args["user"] = json!(user);
                        }
                        notices.push(Notice {
                            method: e.method,
                            ..Notice::new(e.at, Text { key, args })
                        });
                    }
                } else if self.settings.failures
                    && !baseline
                    && e.at >= since.saturating_sub(WINDOW).max(self.starts.failures)
                {
                    let window = windows.entry(e.ip).or_default();
                    while window
                        .attempts
                        .front()
                        .is_some_and(|(at, _)| *at < e.at - WINDOW)
                    {
                        if let Some((_, true)) = window.attempts.pop_front() {
                            window.invalid -= 1;
                        }
                    }
                    window.attempts.push_back((e.at, e.invalid));
                    window.invalid += usize::from(e.invalid);
                    // Report at the threshold in event time. One delayed
                    // read may cover several independent windows for this IP.
                    let count = window.attempts.len();
                    if count >= 5
                        && e.at >= since
                        && self.emit(format!("failed:{}", digest(e.ip.to_string())), e.at, WINDOW)
                    {
                        let mut args = json!({"time":stamp(e.at),"count":count,"ip":e.ip});
                        let key = if window.invalid > 0 {
                            args["invalid"] = json!(window.invalid);
                            "server.ssh_watch.invalid"
                        } else {
                            "server.ssh_watch.failures"
                        };
                        notices.push(Notice {
                            since: window.attempts[0].0,
                            ..Notice::new(e.at, Text { key, args })
                        });
                    }
                }
            }
        } else if !baseline && self.journal != Some(false) && logins {
            notices.push(Notice::new(
                clock,
                Text {
                    key: "server.ssh_watch.offline",
                    args: json!({"time":stamp(clock)}),
                },
            ));
        }
        self.partial = logins && sample.partial;
        self.journal = logins.then_some(sample.journal.is_some());
        // Never advance the failed side simply because the other side
        // responded. Re-reading the overlap is safe through seen and sent.
        self.journal_through = Some(
            if baseline || (sample.journal.is_some() && (!sample.partial || since < floor)) {
                clock
            } else {
                since
            },
        );
        if self.settings.expiry {
            self.keys = Some(sample.keys.is_some());
            self.keys_through = Some(if baseline || sample.keys.is_some() {
                clock
            } else {
                keys_since
            });
            if !baseline && let Some(entries) = sample.keys {
                for (user, id, expires) in entries {
                    if !crate::ssh_access::valid_login(&user)
                        || expires == 0
                        || expires > clock + DAY
                        || expires < keys_since.max(floor)
                    {
                        continue;
                    }
                    let expired = expires <= clock;
                    if self.emit(format!("key:{id}:{expired}"), clock, DAY * 2) {
                        let key = if expired {
                            "server.ssh_watch.expired"
                        } else {
                            "server.ssh_watch.expires"
                        };
                        notices.push(Notice {
                            since: expires.min(clock),
                            ..Notice::new(
                                expires,
                                Text {
                                    key,
                                    args: json!({"time":stamp(expires),"user":user}),
                                },
                            )
                        });
                    }
                }
            }
        }
        bound(&mut self.seen, clock - 30 * DAY);
        bound(&mut self.sent, clock - 2 * DAY);
        self.checked = clock;
        notices
    }
}

async fn read_sample(
    node: &Node,
    fleet: &Fleet,
    id: &str,
    since: i64,
    settings: &Settings,
) -> Result<Snapshot> {
    let query = json!({"since":since,"journal":settings.logins(),"keys":settings.expiry,
        "login_names":settings.all_logins,"failure_details":settings.failures,
        "auth_method":settings.external && (settings.all_logins || settings.new_ip || settings.root)});
    let raw = if id == "local" {
        node.call("ssh-protection-sample", query).await?
    } else {
        fleet.call(id, "ssh-protection-sample", &query).await?
    };
    let reading: Snapshot = serde_json::from_value(raw)
        .map_err(|error| crate::language::Msg("server.ssh.protection_status").because(error))?;
    ensure!(
        reading.at.abs_diff(now()) <= 300
            && reading.journal.as_ref().is_none_or(|v| v.len() <= 1024)
            && reading.keys.as_ref().is_none_or(|v| v.len() <= 1024),
        crate::language::Msg("server.ssh.agent_state")
    );
    Ok(reading)
}

// The full owner inbox needs only the choices and last reading. Do not send
// cooldowns, remembered addresses, recipients or a write revision, or make
// the bell contact an executor. Omit nodes that have left this panel.
pub(crate) fn inbox_watches(db: &rusqlite::Connection) -> Result<Value> {
    let mut statement = db.prepare(
        "SELECT substr(w.k,11),
            json_extract(w.v,'$.settings.enabled') IS 1,
            json_extract(w.v,'$.settings.all_logins') IS 1,
            json_extract(w.v,'$.settings.new_ip') IS 1,
            json_extract(w.v,'$.settings.root') IS 1,
            json_extract(w.v,'$.settings.failures') IS 1,
            json_extract(w.v,'$.settings.expiry') IS 1,
            json_extract(w.v,'$.settings.external') IS 1,
            json_extract(w.v,'$.journal'),
            json_extract(w.v,'$.keys'),
            json_extract(w.v,'$.unavailable') IS 1,
            json_extract(w.v,'$.partial') IS 1,
            json_extract(w.v,'$.checked')
         FROM kv w WHERE w.k GLOB 'ssh-watch:*'
         AND (w.k='ssh-watch:local' OR EXISTS(
             SELECT 1 FROM kv d WHERE d.k='device:'||substr(w.k,11)))",
    )?;
    let mut rows = statement.query([])?;
    let mut watches = json!({});
    while let Some(row) = rows.next()? {
        let id = row.get::<_, String>(0)?;
        if id == "local" || Uuid::parse_str(&id).is_ok() {
            watches[id] = json!({
                "enabled":row.get::<_,bool>(1)?, "all_logins":row.get::<_,bool>(2)?,
                "new_ip":row.get::<_,bool>(3)?, "root":row.get::<_,bool>(4)?,
                "failures":row.get::<_,bool>(5)?, "expiry":row.get::<_,bool>(6)?,
                "external":row.get::<_,bool>(7)?, "journal":row.get::<_,Option<bool>>(8)?,
                "keys":row.get::<_,Option<bool>>(9)?, "unavailable":row.get::<_,bool>(10)?,
                "partial":row.get::<_,bool>(11)?, "checked":row.get::<_,Option<i64>>(12)?
            });
        }
    }
    Ok(watches)
}

async fn routes(db: &Store, id: &str) -> Result<usize> {
    let node = id.to_owned();
    db.run(move |db| Ok(crate::notify::live_routes(db, &node, "urgent")?.len()))
        .await
}

pub(crate) async fn alerts(
    node: &Node,
    fleet: &Fleet,
    action: &str,
    data: &Value,
) -> Result<Value> {
    let id = text(data, "node")?;
    ensure!(
        id == "local" || Uuid::parse_str(id).is_ok(),
        crate::language::Msg("server.account.server")
    );
    let key = format!("{PREFIX}{id}");
    let count = routes(&node.db, id).await?;
    if action == "ssh-alerts" {
        return Ok(node
            .db
            .load::<Watch>(&key)
            .await?
            .unwrap_or_else(|| Watch {
                node: id.into(),
                ..Default::default()
            })
            .visible(count));
    }
    ensure!(
        action == "ssh-alerts-save" && data["confirm"] == true,
        crate::language::Msg("server.ssh.alert_confirm")
    );
    let settings: Settings = serde_json::from_value(data["settings"].clone())
        .map_err(|error| crate::language::Msg("server.ssh.alert_options").because(error))?;
    let baseline = if settings.enabled {
        ensure!(
            settings.logins() || settings.expiry,
            crate::language::Msg("server.ssh.alert_events")
        );
        ensure!(
            !settings.external || count > 0,
            crate::language::Msg("server.ssh.alert_destination")
        );
        Some(read_sample(node, fleet, id, now() - DAY, &settings).await?)
    } else {
        None
    };
    let _hold = COMMIT.lock().await;
    let old = node.db.load::<Watch>(&key).await?.unwrap_or_default();
    ensure!(
        data["revision"] == json!(old.revision),
        crate::language::Msg("server.ssh.alert_changed")
    );
    let watch = old.configured(id, settings, baseline);
    let record = Store::text_writer(
        "ssh-admin",
        Some((id, "owner", "done")),
        if watch.settings.enabled {
            Msg("server.ssh_watch.enabled")
        } else {
            Msg("server.ssh_watch.disabled")
        }
        .into(),
        Value::Null,
    );
    let result = node
        .db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            ensure!(
                watch.node == "local"
                    || crate::store::get::<Value>(&tx, &format!("device:{}", watch.node))?
                        .is_some(),
                crate::language::Msg("server.ssh.agent_gone")
            );
            let current = crate::notify::live_routes(&tx, &watch.node, "urgent")?.len();
            ensure!(
                !watch.settings.enabled || !watch.settings.external || current > 0,
                crate::language::Msg("server.ssh.destinations")
            );
            crate::store::put(&tx, &key, &watch)?;
            record(&tx)?;
            tx.commit()?;
            Ok(watch.visible(current))
        })
        .await?;
    WAKE.notify_one();
    Ok(result)
}

// The local log stores English evidence plus a bounded tree of typed
// messages. Eight leaves plus each timestamp fit the shared nesting limit.
fn inbox_batch(rows: &[&Text], first: bool) -> Text {
    if let [row] = rows {
        return if first {
            Text {
                key: "server.ssh_watch.record",
                args: json!({"line":row}),
            }
        } else {
            (*row).clone()
        };
    }
    let (left, right) = rows.split_at(rows.len() / 2);
    Text {
        key: if first {
            "server.ssh_watch.records"
        } else {
            "server.ssh_watch.join"
        },
        args: json!({"first":inbox_batch(left,false),"rest":inbox_batch(right,false)}),
    }
}
fn inbox_batches(rows: &[Notice]) -> Result<Vec<Text>> {
    let mut result = Vec::new();
    let mut batch = Vec::new();
    let prefix = "SSH · ".chars().count();
    let mut used = prefix;
    for row in rows {
        let row = &row.line;
        let size = row.english().chars().count();
        ensure!(size + prefix <= 640, Msg("server.ssh.alert_line"));
        if batch.len() == 8 || (!batch.is_empty() && used + size > 640) {
            result.push(inbox_batch(&batch, true));
            batch.clear();
            used = prefix;
        }
        batch.push(row);
        used += size + 1;
    }
    if !batch.is_empty() {
        result.push(inbox_batch(&batch, true));
    }
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Login,
    Failures,
    Journal,
    Keys,
}

impl Notice {
    fn section(&self) -> Section {
        match self.line.key {
            "server.ssh_watch.invalid" | "server.ssh_watch.failures" => Section::Failures,
            "server.ssh_watch.expired" | "server.ssh_watch.expires" => Section::Keys,
            "server.ssh_watch.lost" | "server.ssh_watch.partial" | "server.ssh_watch.offline" => {
                Section::Journal
            }
            _ => Section::Login,
        }
    }

    fn details(&self, language: Language, clock: &DisplayClock) -> String {
        let args = &self.line.args;
        let mut lines = Vec::new();
        let time = clock.at(self.at);
        match self.section() {
            Section::Login => {
                let root = matches!(
                    self.line.key,
                    "server.ssh_watch.root" | "server.ssh_watch.root_new"
                );
                let fresh = matches!(
                    self.line.key,
                    "server.ssh_watch.root_new"
                        | "server.ssh_watch.new"
                        | "server.ssh_watch.new_named"
                );
                // Account names only enter the inbox arguments if the
                // corresponding subscription already allows them.
                if let Some(user) = root.then_some("root").or_else(|| args["user"].as_str()) {
                    lines.push(language.format("delivery.user", &json!({"value":user})));
                }
                let source = if fresh {
                    "delivery.ssh_new"
                } else {
                    "delivery.ssh_source"
                };
                lines.push(language.format(source, &json!({"value":args["ip"]})));
                if let Some(method) = self.method {
                    let label = match method {
                        LoginMethod::Publickey => "delivery.ssh_key",
                        LoginMethod::Password => "server.trace.password",
                        LoginMethod::KeyboardInteractive => "delivery.ssh_interactive",
                    };
                    lines.push(language.format(
                        "delivery.ssh_method",
                        &json!({"value":language.format(label, &json!({}))}),
                    ));
                }
            }
            Section::Failures => {
                lines.push(language.format("delivery.ssh_source", &json!({"value":args["ip"]})));
                lines.push(language.format("delivery.ssh_count", &json!({"count":args["count"]})));
                if let Some(invalid) = args.get("invalid") {
                    lines.push(language.format("delivery.ssh_invalid", &json!({"count":invalid})));
                }
            }
            Section::Journal | Section::Keys => {
                let mut line = self.line.clone();
                line.args["time"] = json!(time);
                return line.render(language);
            }
        }
        lines.push(language.format("delivery.when", &json!({"value":time.render(language)})));
        lines.join("\n")
    }
}

// Keep each event intact and preserve order within each kind of alert. One
// heading and one next step per packet keep repeated logins compact without
// mixing a failed attempt with a successful sign-in. Count events, not lines.
fn packets(
    rows: &[Notice],
    since: i64,
    server: &str,
    language: Language,
    clock: &DisplayClock,
    link: Option<&str>,
) -> Result<Vec<SshPacket>> {
    const LIMIT: usize = 1500;
    let server = language.format("delivery.server", &json!({"value":server}));
    let mut result = Vec::new();
    for section in [
        Section::Login,
        Section::Failures,
        Section::Journal,
        Section::Keys,
    ] {
        let mut selected = rows
            .iter()
            .filter(|row| row.since >= since && row.section() == section)
            .peekable();
        if selected.peek().is_none() {
            continue;
        }
        let (heading, hint) = match section {
            Section::Login => ("delivery.ssh_login", "delivery.ssh_review"),
            Section::Failures => ("delivery.ssh_failures", "delivery.ssh_check"),
            Section::Journal => ("delivery.ssh_journal", "delivery.ssh_verify"),
            Section::Keys => ("delivery.ssh_keys", "delivery.ssh_renew"),
        };
        let header = format!("{}\n{server}", language.format(heading, &json!({})));
        let mut footer = format!("\n\n{}", language.format(hint, &json!({})));
        if let Some(url) = link
            && matches!(section, Section::Login | Section::Failures)
        {
            footer.push_str(&format!(
                "\n{}\n{url}",
                language.format("delivery.ssh_open", &json!({}))
            ));
        }
        let fixed = header.encode_utf16().count() + footer.encode_utf16().count();
        let mut used = fixed;
        let mut body = header.clone();
        let mut events = 0;
        for notice in selected {
            let detail = notice.details(language, clock);
            let length = 2 + detail.encode_utf16().count();
            ensure!(fixed + length <= LIMIT, Msg("server.ssh.alert_line"));
            if used + length > LIMIT {
                result.push(SshPacket {
                    text: body + &footer,
                    events,
                });
                body = header.clone();
                used = fixed;
                events = 0;
            }
            body.push_str("\n\n");
            body.push_str(&detail);
            used += length;
            events += 1;
        }
        result.push(SshPacket {
            text: body + &footer,
            events,
        });
    }
    Ok(result)
}

async fn commit(
    db: &Store,
    notify: &Notifications,
    watch: &Watch,
    started: i64,
    reading: Result<Snapshot>,
    name: &str,
) -> Result<()> {
    let _hold = COMMIT.lock().await;
    let key = format!("{PREFIX}{}", watch.node);
    let Some(mut live) = db.load::<Watch>(&key).await? else {
        return Ok(());
    };
    if live.revision != watch.revision || !live.settings.enabled {
        return Ok(());
    }
    live.polled = now();
    let snapshot = match reading {
        Ok(value) if value.at > live.checked => value,
        Ok(_) => return db.save(&key, &live).await,
        Err(_) => {
            live.unavailable = true;
            return db.save(&key, &live).await;
        }
    };
    let checked = live.checked;
    let rows = live.collect(snapshot, false);
    if rows.is_empty() {
        return db.save(&key, &live).await;
    }
    let local = inbox_batches(&rows)?;
    let server = name
        .chars()
        .filter(|c| !c.is_control())
        .take(255)
        .collect::<String>();
    // The sample clock is captured before the journal read. Estimating
    // skew at commit time would expose earlier logins to recipients added
    // while the read was outstanding. Request start is the safe bound.
    let offset = if live.node == "local" {
        0
    } else {
        live.checked.saturating_sub(started)
    };
    // A cancelled poll or a failed write halfway through the burst must
    // commit all of the messages and the cursor together, or none of them.
    let destinations = db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            let device = format!("device:{}", live.node);
            if live.node != "local" && crate::store::get::<Value>(&tx, &device)?.is_none() {
                return Ok(Vec::new());
            }
            let current = crate::store::get::<Watch>(&tx, &key)?;
            if !current.is_some_and(|w| {
                w.revision == live.revision && w.settings.enabled && w.checked == checked
            }) {
                return Ok(Vec::new());
            }
            let (channels, full) = if live.settings.external {
                let link = crate::access::notification_domain(&tx)
                    .filter(|_| {
                        live.node == "local"
                            || Uuid::parse_str(&live.node)
                                .is_ok_and(|id| id.to_string() == live.node)
                    })
                    .map(|host| format!("https://{host}/#security/{}", live.node));
                Notifications::enqueue_ssh_localized(&tx, &live.node, |from, language, clock| {
                    let since = live.starts.external.max(from.saturating_add(offset));
                    packets(&rows, since, &server, language, clock, link.as_deref())
                })?
            } else {
                (Vec::new(), false)
            };
            let record = |message| {
                let subject = Some((live.node.as_str(), "ssh", "done"));
                Store::text_writer("security", subject, message, Value::Null)(&tx)
            };
            for message in local {
                record(message)?;
            }
            if full {
                record(Text {
                    key: "server.ssh_watch.full",
                    args: json!({"time":stamp(live.checked)}),
                })?;
            }
            crate::store::put(&tx, &key, &live)?;
            tx.commit()?;
            Ok(channels)
        })
        .await?;
    for destination in destinations {
        notify.signal(&destination);
    }
    Ok(())
}

async fn tick(node: &Node, fleet: &Fleet, notify: &Notifications) -> Result<i64> {
    let Ok(_hold) = TICK.try_lock() else {
        return Ok(CHECK);
    };
    let clock = now();
    let mut pause = IDLE;
    let work = node
        .db
        .list::<Watch>(PREFIX)
        .await?
        .into_iter()
        .filter(|w| w.settings.enabled)
        .filter(|w| {
            let delay = w.interval();
            let elapsed = clock.saturating_sub(w.polled);
            let due = elapsed < 0 || elapsed >= delay;
            pause = pause.min(if due { delay } else { delay - elapsed });
            due
        })
        .collect::<Vec<_>>();
    if work.is_empty() {
        return Ok(pause);
    }
    let servers = fleet.nodes(node).await?;
    let servers = &servers;
    // A disconnected remote must not queue every healthy server behind
    // its timeout. Keep the existing limit on one sample per active watch.
    futures_util::stream::iter(work)
        .for_each_concurrent(4, |watch| async move {
            let Some(server) = servers
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["id"] == watch.node)
            else {
                return;
            };
            let name = server["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| server["snapshot"]["host"]["name"].as_str())
                .unwrap_or(&watch.node);
            let started = now();
            let sample = tokio::time::timeout(
                Duration::from_secs(12),
                read_sample(node, fleet, &watch.node, watch.since(), &watch.settings),
            )
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!(crate::language::Msg("server.ssh.delayed"))));
            if let Err(e) = commit(&node.db, notify, &watch, started, sample, name).await {
                crate::trace::Trace::failure("ssh-alerts", &e);
            }
        })
        .await;
    Ok(pause)
}

pub(crate) async fn monitor(node: &Node, fleet: &Fleet, notify: &Notifications) {
    // Let the local executor and agent links become ready on startup.
    // An owner enabling a watch always wakes a previously idle monitor.
    let mut pause = 5;
    loop {
        tokio::select! {
            _=WAKE.notified()=>{},
            _=tokio::time::sleep(Duration::from_secs(pause))=>{},
        }
        pause = tick(node, fleet, notify).await.unwrap_or(IDLE) as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn watch() -> Watch {
        Watch {
            node: "local".into(),
            revision: Uuid::new_v4(),
            settings: Settings {
                enabled: true,
                external: true,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn sample(at: i64, ip: &str, accepted: bool, root: bool) -> Snapshot {
        let item = Event {
            at,
            ip: ip.parse().unwrap(),
            accepted,
            invalid: false,
            root,
            login: None,
            method: None,
        };
        Snapshot {
            at,
            journal: Some(vec![item; 5]),
            partial: false,
            keys: Some(vec![]),
        }
    }

    #[tokio::test]
    async fn ssh_clock_and_sign_in_details_are_local_to_each_destination_and_viewer() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("alerts.db"))?;
        let node = Node::new(db.clone(), dir.path().into(), None);
        let notify = Notifications::default();
        let mut current = watch();
        current.settings.all_logins = true;
        current.settings.new_ip = false;
        let time = 1_730_012_345;
        current.checked = time - 10;
        db.save("ssh-watch:local", &current).await?;
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true},"telegram":{"enabled":true}},
            "rules":{"local":{"routes":{"urgent":["mail","telegram"]}}}}),
        )
        .await?;
        for (id, tag) in [("mail", "de"), ("telegram", "ru")] {
            let channels = notify.call(&node, "channels", json!({})).await?;
            notify
                .call(
                    &node,
                    "channel-set",
                    json!({"channel":id,"config":{"language":tag,
                "language_revision":channels["channels"][id]["language_revision"]}}),
                )
                .await?;
        }
        db.save("access", &json!({"mode":"domain","domain":"panel.example.org","pending":"candidate.example.org"})).await?;
        let pref_key = "destination-language:telegram";
        let mut pref = db.load::<Value>(pref_key).await?.unwrap();
        pref["timezone"] = json!("Europe/Moscow");
        db.save(pref_key, &pref).await?;
        let mut observation = sample(time, "192.0.2.54", true, false);
        let mut item = observation.journal.as_ref().unwrap()[0].clone();
        item.login = Some("alice".into());
        item.method = Some(LoginMethod::Publickey);
        observation.journal = Some(vec![item; 8]);
        commit(&db, &notify, &current, time, Ok(observation), "Köln · Ж").await?;
        let rows = db.events(Some("security".into()), 20).await?;
        assert_eq!(rows.len(), 1);
        let event = Text::from_server(&rows[0]["presentation"]).unwrap();
        assert_eq!(event.english(), rows[0]["message"]);
        let deliveries = notify.call(&node, "deliveries", json!({})).await?;
        assert_eq!(deliveries.as_array().unwrap().len(), 2);
        for (tag, word) in [("de", "Erfolgreiche Anmeldung"), ("ru", "Успешный вход")] {
            let language = crate::language::resolve("panel", tag);
            let line = event.render(language);
            assert_eq!(line.matches(word).count(), 8);
            assert_eq!(line.matches("alice · 192.0.2.54").count(), 8);
            assert_eq!(line.matches("27.10.2024").count(), 8);
            let delivery = deliveries
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["language"] == tag)
                .unwrap();
            let body = field(delivery, "message");
            let (title, account, method, stamp, step) = if tag == "ru" {
                (
                    "Успешный вход по SSH",
                    "Пользователь  alice",
                    "Способ входа  SSH-ключ",
                    "27.10.2024 09:59:05 · Europe/Moscow (UTC+03:00)",
                    "Журнал → Входы и действия",
                )
            } else {
                (
                    "Erfolgreiche SSH-Anmeldung",
                    "Benutzer  alice",
                    "Anmeldeverfahren  SSH-Schlüssel",
                    "27.10.2024 06:59:05 UTC",
                    "Protokoll → Anmeldungen und Aktionen",
                )
            };
            assert!(body.starts_with(title));
            for value in [account, method, "192.0.2.54", stamp] {
                assert_eq!(body.matches(value).count(), 8, "{body}");
            }
            for value in [
                "Köln · Ж",
                step,
                "https://panel.example.org/#security/local",
            ] {
                assert_eq!(body.matches(value).count(), 1, "{body}");
            }
            assert!(!body.contains("candidate"));
        }
        Ok(())
    }

    #[test]
    fn repeated_local_hour_distinguishes_ssh_instants_without_disclosing_accounts() -> Result<()> {
        let time = 1_729_989_000;
        let mut current = watch();
        current.checked = time - 10;
        current.settings.root = false;
        let mut observation = sample(time, "192.0.2.54", true, true);
        let mut item = observation.journal.as_ref().unwrap()[0].clone();
        item.login = Some("root".into());
        item.method = Some(LoginMethod::KeyboardInteractive);
        observation.journal = Some(vec![item.clone()]);
        let mut rows = current.collect(observation, false);
        item.at += 3600;
        item.ip = "192.0.2.55".parse()?;
        item.login = Some("private-name".into());
        item.root = false;
        item.method = Some(LoginMethod::Password);
        let mut later = sample(item.at, "192.0.2.55", true, false);
        later.journal = Some(vec![item]);
        rows.extend(current.collect(later, false));
        let out = packets(
            &rows,
            time,
            "edge",
            crate::language::resolve("mail", "en"),
            &DisplayClock::new("Europe/Berlin"),
            None,
        )?;
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].events, 2);
        let text = &out[0].text;
        for value in [
            "02:30:00 · Europe/Berlin (UTC+02:00)",
            "02:30:00 · Europe/Berlin (UTC+01:00)",
            "Authentication  Keyboard-interactive",
            "Authentication  Password",
            "192.0.2.54",
            "192.0.2.55",
        ] {
            assert_eq!(text.matches(value).count(), 1, "{text}");
        }
        assert!(!text.contains("root") && !text.contains("private-name"));
        Ok(())
    }

    #[test]
    fn every_login_is_opt_in_and_counts_two_sessions_within_a_second() -> Result<()> {
        let at = now();
        let mut state = watch();
        state.settings.all_logins = true;
        state.settings.root = false;
        state.settings.new_ip = false;
        state.settings.failures = false;
        assert!(state.settings.logins());
        let mut baseline = sample(at, "192.0.2.1", true, false);
        baseline.journal.as_mut().unwrap().truncate(1);
        state = Watch::default().configured("local", state.settings, Some(baseline));
        let mut another = sample(at, "192.0.2.1", true, false);
        another.at += 1;
        another.journal.as_mut().unwrap().truncate(3);
        assert_eq!(state.collect(another, false).len(), 2);
        let mut resumed: Watch = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
        let mut next = sample(at + 2, "192.0.2.1", true, true);
        next.journal.as_mut().unwrap().truncate(1);
        assert!(
            resumed.collect(next, false)[0]
                .line
                .english()
                .contains("root")
        );
        let mut duplicate = sample(at + 2, "192.0.2.1", true, true);
        duplicate.at += 1;
        duplicate.journal.as_mut().unwrap().truncate(1);
        assert!(resumed.collect(duplicate, false).is_empty());
        assert!(!serde_json::to_string(&resumed)?.contains("192.0.2"));
        Ok(())
    }

    #[test]
    fn polling_keeps_idle_servers_quiet_and_restores_old_watch_cursors() -> Result<()> {
        let at = now();
        let mut state = watch();
        state.checked = at;
        assert_eq!(state.interval(), CHECK);
        assert_eq!(state.since(), at - WINDOW);
        state.settings.root = false;
        state.settings.new_ip = false;
        state.settings.failures = false;
        assert_eq!(state.interval(), IDLE);
        assert_eq!(state.since(), at);
        // A v0.18 rc.1 watch uses the last poll as a conservative starting
        // point. It must not be discarded during an upgrade.
        let mut old = serde_json::to_value(watch())?;
        let obj = old.as_object_mut().unwrap();
        for field in ["journal_through", "keys_through", "polled", "gap"] {
            obj.remove(field);
        }
        old["checked"] = json!(at);
        let mut upgraded: Watch = serde_json::from_value(old)?;
        assert_eq!(upgraded.since(), at - WINDOW);
        upgraded.collect(
            Snapshot {
                at: at + 750,
                journal: None,
                keys: Some(vec![]),
                partial: false,
            },
            false,
        );
        assert_eq!(upgraded.since(), at - WINDOW);
        upgraded.collect(
            Snapshot {
                at: at + 1500,
                journal: Some(vec![]),
                keys: None,
                partial: false,
            },
            false,
        );
        assert_eq!(upgraded.since(), at + 750);
        Ok(())
    }

    #[tokio::test]
    async fn idle_watch_never_samples_a_disabled_node_or_waits_a_minute_after_enable() -> Result<()>
    {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let dir = tempfile::tempdir()?;
        let node = Node::new(db.clone(), dir.path().to_owned(), None);
        let fleet = Fleet::new(db.clone());
        let notify = Notifications::default();
        let mut state = watch();
        state.settings.enabled = false;
        db.save("ssh-watch:local", &state).await?;
        assert_eq!(tick(&node, &fleet, &notify).await?, IDLE);
        assert!(
            !db.load::<Watch>("ssh-watch:local")
                .await?
                .unwrap()
                .unavailable
        );
        state.settings.enabled = true;
        state.polled = now();
        db.save("ssh-watch:local", &state).await?;
        assert!(tick(&node, &fleet, &notify).await? <= CHECK);
        assert!(db.events(None, 10).await?.is_empty());
        Ok(())
    }

    #[test]
    fn resaving_enabled_sources_never_consumes_the_unread_window() -> Result<()> {
        let at = now() - 180;
        for (miss_log, miss_keys) in [(true, true), (false, true), (true, false)] {
            for restored_in_form in [false, true] {
                let mut state = watch();
                state.settings.failures = false;
                state.settings.external = false;
                let mut start = sample(at, "192.0.2.1", true, false);
                start.journal.as_mut().unwrap().truncate(1);
                state.collect(start, true);
                let key = Uuid::new_v4();
                let reading = |clock, log, keys| Snapshot {
                    at: clock,
                    journal: if log {
                        Some(vec![
                            Event {
                                at: at + 10,
                                ip: "192.0.2.10".parse().unwrap(),
                                root: false,
                                accepted: true,
                                invalid: false,
                                login: Some("demo".into()),
                                method: None,
                            },
                            Event {
                                at: at + 12,
                                ip: "192.0.2.1".parse().unwrap(),
                                root: false,
                                accepted: true,
                                invalid: false,
                                login: Some("demo".into()),
                                method: None,
                            },
                        ])
                    } else {
                        None
                    },
                    keys: if keys {
                        Some(vec![("demo".into(), key, at + 15)])
                    } else {
                        None
                    },
                    partial: false,
                };
                let mut notices = state.collect(reading(at + 30, !miss_log, !miss_keys), false);
                state.gap = at - 20;
                let last = (state.journal_through, state.keys_through);
                let baseline = || {
                    reading(
                        at + 80,
                        restored_in_form || !miss_log,
                        restored_in_form || !miss_keys,
                    )
                };
                let same = state.settings.clone();
                state = state.configured("local", same, Some(baseline()));
                let extended = Settings {
                    all_logins: true,
                    failures: true,
                    external: true,
                    ..state.settings.clone()
                };
                state = state.configured("local", extended, Some(baseline()));
                let mut state: Watch = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
                assert_eq!((state.journal_through, state.keys_through), last);
                assert_eq!(state.gap, at - 20);
                assert_eq!(state.starts.external, at + 81);
                let mut restored = reading(at + 120, true, true);
                restored
                    .journal
                    .as_mut()
                    .unwrap()
                    .extend(sample(at + 25, "192.0.2.42", false, false).journal.unwrap());
                notices.extend(state.collect(restored, false));
                assert!(
                    state
                        .collect(reading(at + 121, true, true), false)
                        .is_empty()
                );
                assert_eq!(
                    notices
                        .iter()
                        .filter(|s| s.line.english().contains("192.0.2.10"))
                        .count(),
                    1
                );
                assert_eq!(
                    notices
                        .iter()
                        .filter(|s| s.line.english().contains("expired"))
                        .count(),
                    1
                );
                assert!(
                    !notices
                        .iter()
                        .any(|s| s.line.english().contains("Successful sign-in")
                            || s.line.english().contains("Sign-in failures")
                            || s.line.english().contains("demo · 192"))
                );
                assert!(
                    packets(
                        &notices,
                        state.starts.external,
                        "test",
                        crate::language::resolve("mail", "en"),
                        &DisplayClock::new(""),
                        None,
                    )?
                    .is_empty()
                );
                assert_eq!(
                    state
                        .collect(sample(at + 122, "192.0.2.42", false, false), false)
                        .len(),
                    1
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn changing_all_logins_never_replays_a_root_login_to_the_inbox_or_routes() -> Result<()> {
        let notify = Notifications::default();
        let at = now() - 2 * WINDOW;
        for all in [true, false] {
            for partial in [false, true] {
                let db = Store::open(std::path::Path::new(":memory:"))?;
                let mut watch = watch();
                watch.checked = at - 10;
                watch.settings.new_ip = false;
                watch.settings.all_logins = all;
                let reading = |clock, when, names, count| {
                    let mut data = sample(when, "192.0.2.3", true, true);
                    data.at = clock;
                    data.partial = partial;
                    let entries = data.journal.as_mut().unwrap();
                    entries.truncate(count);
                    for event in entries {
                        if names {
                            event.login = Some("root".into());
                        }
                    }
                    data
                };
                let routes = |list: Vec<&str>| {
                    json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
                    "rules":{"local":{"routes":{"urgent":list}}}})
                };
                db.save("channels", &routes(vec!["mail"])).await?;
                db.save("ssh-watch:local", &watch).await?;
                commit(&db, &notify, &watch, at, Ok(reading(at, at, all, 1)), "Lab").await?;
                let before = db.events(None, 10).await?;
                assert_eq!(
                    field(&before[0], "message")
                        .matches("Sign-in as root")
                        .count(),
                    1
                );
                let saved: Watch = db.load("ssh-watch:local").await?.unwrap();
                let next = Settings {
                    all_logins: !all,
                    ..saved.settings.clone()
                };
                watch = saved.configured("local", next, Some(reading(at + 1, at, !all, 1)));
                db.save("ssh-watch:local", &watch).await?;
                db.save("channels", &routes(vec!["mail", "webhook"]))
                    .await?;
                db.save(
                    "notify-destination:urgent:webhook:local",
                    &json!({
                    "id":Uuid::new_v4(),"since":at+2}),
                )
                .await?;
                commit(
                    &db,
                    &notify,
                    &watch,
                    at + 2,
                    Ok(reading(at + 2, at, !all, 1)),
                    "Lab",
                )
                .await?;
                assert_eq!(
                    db.events(None, 10).await?,
                    before,
                    "all={all} partial={partial}"
                );
                // Root-only grouping expires normally. All-logins delivers
                // even separate sessions from the same IP in the same second.
                let next = if all { at + WINDOW } else { at + 3 };
                commit(
                    &db,
                    &notify,
                    &watch,
                    next,
                    Ok(reading(next, next, !all, 2)),
                    "Lab",
                )
                .await?;
                db.run(move |db| {
                    let text = |channel: &str| {
                        db.query_row(
                            "SELECT group_concat(message) FROM deliveries WHERE channel=?1",
                            [channel],
                            |row| row.get::<_, String>(0),
                        )
                    };
                    let count = if all { 1 } else { 2 };
                    assert_eq!(text("mail")?.matches("User  root").count(), 1 + count);
                    let new = text("webhook")?;
                    assert_eq!(new.matches("User  root").count(), count);
                    assert_eq!(new.matches(&timestamp(next)).count(), count);
                    assert!(!new.contains(&timestamp(at)));
                    Ok(())
                })
                .await?;
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn changing_recipient_while_a_remote_or_local_journal_read_is_delayed() -> Result<()> {
        let notify = Notifications::default();
        let started = now() - 60;
        for (remote, skew) in [(false, 0), (true, 0), (true, -120), (true, 120)] {
            let db = Store::open(std::path::Path::new(":memory:"))?;
            let mut current = watch();
            if remote {
                current.node = Uuid::new_v4().simple().to_string();
                db.save(
                    &format!("device:{}", current.node),
                    &json!({"id":current.node}),
                )
                .await?;
            }
            let id = current.node.as_str();
            current.checked = started - 20 + skew;
            db.save(&format!("{PREFIX}{id}"), &current).await?;
            db.save(
                "channels",
                &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
                "rules":{id:{"routes":{"urgent":["mail","webhook"]}}}}),
            )
            .await?;
            let mut old = sample(started - 4 + skew, "192.0.2.100", true, false);
            old.at = started + skew;
            // A new recipient subscribed three seconds after the query was
            // sent. Its first permitted full second is started + 4.
            db.save(
                &format!("notify-destination:urgent:webhook:{id}"),
                &json!({
                "id":Uuid::new_v4(),"since":started+4}),
            )
            .await?;
            commit(&db, &notify, &current, started, Ok(old), "Lab").await?;
            let late = sample(started + 30 + skew, "192.0.2.101", true, false);
            commit(&db, &notify, &current, started + 30, Ok(late), "Lab").await?;
            db.run(|db|{
                for channel in ["mail","webhook"] {
                    for ip in ["192.0.2.100","192.0.2.101"] {
                        let count:i64=db.query_row("SELECT count(*) FROM deliveries WHERE channel=?1 AND instr(message,?2)>0",rusqlite::params![channel,ip],|r|r.get(0))?;
                        assert_eq!(count,i64::from(channel=="mail" || ip=="192.0.2.101"));
                    }
                }
                Ok(())
            }).await?;
        }
        Ok(())
    }

    #[test]
    fn delayed_failure_windows_match_separate_reads_and_respect_external_start() -> Result<()> {
        let base = now() - 3 * WINDOW;
        let mut initial = watch();
        initial.checked = base;
        let attempts = |start: i64| {
            (0..6).map(move |offset| Event {
                at: start + offset,
                ip: "192.0.2.20".parse().unwrap(),
                accepted: false,
                invalid: offset % 2 == 0,
                root: false,
                login: None,
                method: None,
            })
        };
        let snapshot = |at, journal| Snapshot {
            at,
            journal,
            keys: None,
            partial: false,
        };
        let first = base + 60;
        let second = first + 2 * WINDOW;
        let mut regular = initial.clone();
        let mut expected =
            regular.collect(snapshot(first + 10, Some(attempts(first).collect())), false);
        expected.extend(regular.collect(
            snapshot(second + 10, Some(attempts(second).collect())),
            false,
        ));
        assert_eq!(expected.len(), 2);
        assert_eq!(expected[0].since, first);
        assert_eq!(expected[1].since, second);

        initial.collect(snapshot(base + 100, None), false);
        let mut delayed: Watch = serde_json::from_slice(&serde_json::to_vec(&initial)?)?;
        let batch = || Some(attempts(second).chain(attempts(first)).collect());
        let lines = delayed.collect(snapshot(second + 10, batch()), false);
        assert_eq!(json!(lines), json!(expected));
        assert!(lines.iter().all(|row| row.line.english().contains("— 3")));
        let external = packets(
            &lines,
            first + 1,
            "demo",
            crate::language::resolve("mail", "en"),
            &DisplayClock::new(""),
            None,
        )?;
        assert_eq!(external.len(), 1);
        assert_eq!(external[0].events, 1);
        assert_eq!(
            external[0].text,
            format!(
                "Repeated SSH sign-in failures\nServer  demo\n\nSource IP  192.0.2.20\nFailures in 10 minutes  5\nOf these, unknown user before authentication  3\nTime  {}\n\nReview Log → Sign-ins and actions. Check SSH protection for this IP and the active port.",
                timestamp(second + 4)
            )
        );
        assert!(
            delayed
                .collect(snapshot(second + 20, batch()), false)
                .is_empty()
        );
        assert_eq!(delayed.journal_through, Some(second + 20));
        assert!(!delayed.partial && delayed.gap == 0);
        Ok(())
    }

    #[test]
    fn failure_window_correlates_invalid_reports_from_before_the_poll_boundary() {
        let base = now() - 700;
        let mut current = watch();
        current.checked = base + 610;
        let since = current.since();
        let clock = base + 620;
        let start = journal_start(since, clock);
        assert!(start <= base && start >= clock - DAY);
        let mut lines = Vec::new();
        for n in 0..5 {
            let port = 50000 + n;
            let mut add = |at: i64, msg: String| {
                if at >= start {
                    lines.push(json!({"_COMM":"sshd","_SYSTEMD_UNIT":"ssh.service","_BOOT_ID":"1".repeat(32),
                        "_PID":(500+n).to_string(),"__REALTIME_TIMESTAMP":(at*1_000_000).to_string(),"MESSAGE":msg}).to_string());
                }
            };
            add(
                if n == 4 { base + 615 } else { base },
                format!("Invalid user example from 192.0.2.91 port {port}"),
            );
            add(
                if n == 4 { clock } else { base + 30 },
                format!(
                    "Connection closed by invalid user example 192.0.2.91 port {port} [preauth]"
                ),
            );
        }
        lines.reverse();
        let (events, partial) = observations(lines.join("\n").as_bytes(), false);
        assert_eq!(events.len(), 5);
        let notices = current.collect(
            Snapshot {
                at: clock,
                journal: Some(events),
                partial,
                keys: None,
            },
            false,
        );
        assert_eq!(notices.len(), 1);
        assert!(notices[0].line.english().contains("— 5"));
    }

    #[tokio::test]
    async fn completed_unknown_users_reach_only_the_subscribed_node_and_channel() -> Result<()> {
        use axum::{Json, Router, routing::post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = format!("http://{}/fixture", listener.local_addr()?);
        let (sender, mut receiver) = tokio::sync::mpsc::channel::<Value>(2);
        let app = Router::new().route(
            "/fixture",
            post(move |Json(body): Json<Value>| {
                let sender = sender.clone();
                async move {
                    sender.send(body).await.unwrap();
                    Json(json!({"ok":true}))
                }
            }),
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = Notifications::default();
        let mut current = watch();
        let at = now() - 180;
        current.checked = at;
        current.node = Uuid::new_v4().simple().to_string();
        let id = current.node.as_str();
        db.save(&format!("device:{id}"), &json!({"id":id})).await?;
        db.save(&format!("{PREFIX}{id}"), &current).await?;
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true,"secret":endpoint}},
           "rules":{id:{"routes":{"urgent":["webhook"]}},"local":{"routes":{"urgent":["mail"]}}}}),
        )
        .await?;
        let mut lines = Vec::new();
        for i in 1..=6 {
            let ip = if i == 5 { "192.0.2.56" } else { "192.0.2.55" };
            let port = 41110 + i;
            let mut add = |message: String| {
                lines.push(
                    json!({"_COMM":"sshd","_SYSTEMD_UNIT":"ssh@fixture.service","_BOOT_ID":"1".repeat(32),
                "_PID":(500+i).to_string(),"__REALTIME_TIMESTAMP":((at+i)*1_000_000).to_string(),
                "MESSAGE":message})
                    .to_string(),
                )
            };
            add(format!(
                "Invalid user private-fixture from {ip} port {port}"
            ));
            add(format!(
                "Disconnected from invalid user private-fixture {ip} port {port} [preauth]"
            ));
            let raw = lines
                .iter()
                .rev()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            let (events, partial) = observations(raw.as_bytes(), true);
            for tick in [i, i + 1] {
                commit(
                    &db,
                    &notify,
                    &current,
                    at + tick,
                    Ok(Snapshot {
                        at: at + tick,
                        journal: Some(events.clone()),
                        partial,
                        keys: Some(vec![]),
                    }),
                    "Test edge",
                )
                .await?;
            }
            assert_eq!(db.events(None, 10).await?.len(), usize::from(i == 6));
        }
        let rows = db.events(None, 10).await?;
        assert_eq!(rows[0]["target"], id);
        assert_eq!(rows[0]["actor"], "ssh");
        let body = field(&rows[0], "message");
        assert!(
            body.contains("unknown user before authentication")
                && body.contains("192.0.2.55")
                && body.contains("— 5")
        );
        assert!(!body.contains("private-fixture") && !body.contains("192.0.2.56"));
        db.run(|db| {
            let (n, dest, text): (i64, String, String) = db.query_row(
                "SELECT count(*),channel,message FROM deliveries",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            assert_eq!((n, dest.as_str()), (1, "webhook"));
            assert!(
                text.contains("Test edge")
                    && text.contains("192.0.2.55")
                    && !text.contains("private-fixture")
            );
            Ok(())
        })
        .await?;
        let home = tempfile::tempdir()?;
        let node = Node::new(db.clone(), home.path().into(), None);
        let sender = tokio::spawn(notify.run(node, Fleet::new(db.clone())));
        let delivered = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await?
            .context("No webhook")?;
        let text = field(&delivered, "message");
        assert!(
            text.contains("Test edge")
                && text.contains("192.0.2.55")
                && text.contains("unknown user before authentication")
        );
        assert!(
            !delivered.to_string().contains("private-fixture")
                && !delivered.to_string().contains("MESSAGE")
        );
        sender.abort();
        server.abort();
        Ok(())
    }

    #[test]
    fn recovery_reads_each_source_from_its_own_last_good_observation() {
        let at = now();
        let key = Uuid::new_v4();
        for (miss_log, miss_keys) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut state = watch();
            let event = Event {
                at: at + 30,
                invalid: false,
                ip: "192.0.2.31".parse().unwrap(),
                accepted: true,
                root: false,
                login: None,
                method: None,
            };
            let expired = ("testuser".to_owned(), key, at + 30);
            let base = Snapshot {
                at,
                journal: Some(vec![]),
                keys: Some(vec![]),
                partial: false,
            };
            assert!(state.collect(base, true).is_empty());
            let during = Snapshot {
                at: at + 60,
                journal: (!miss_log).then(|| vec![event.clone()]),
                keys: (!miss_keys).then(|| vec![expired.clone()]),
                partial: false,
            };
            let mut notices = state.collect(during, false);
            let mut restored: Watch =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            let late = |n| Snapshot {
                at: at + n,
                journal: Some(vec![event.clone()]),
                keys: Some(vec![expired.clone()]),
                partial: false,
            };
            notices.extend(restored.collect(late(120), false));
            assert!(restored.collect(late(180), false).is_empty());
            assert_eq!(
                notices
                    .iter()
                    .filter(|s| s.line.english().contains("192.0.2.31"))
                    .count(),
                1,
                "{miss_log}/{miss_keys}: {notices:?}"
            );
            assert_eq!(
                notices
                    .iter()
                    .filter(|s| s.line.english().contains("expired"))
                    .count(),
                1,
                "{miss_log}/{miss_keys}: {notices:?}"
            );
            assert!(
                restored
                    .collect(sample(at + 240, "192.0.2.31", true, false), false)
                    .is_empty()
            );
        }
    }

    #[test]
    fn old_delayed_records_are_counted_once_and_a_lost_window_is_visible() {
        let at = now() - 2 * DAY;
        let mut state = watch();
        let empty = |at| Snapshot {
            at,
            journal: Some(vec![]),
            keys: Some(vec![]),
            partial: false,
        };
        assert!(state.collect(empty(at), true).is_empty());
        let broken = Snapshot {
            at: at + 2 * WINDOW,
            ..Default::default()
        };
        assert_eq!(state.collect(broken, false).len(), 1);
        let mut old = sample(at + 80, "192.0.2.4", false, false);
        old.at = at + 3 * WINDOW;
        let events = state.collect(old, false);
        assert_eq!(events.len(), 1);
        assert!(
            events[0].line.english().contains("Sign-in failures")
                && events[0].line.english().contains(&timestamp(at + 80))
        );
        let mut part = sample(at + 3 * WINDOW + 5, "192.0.2.3", true, true);
        part.partial = true;
        let partial = state.collect(part, false);
        assert!(partial.iter().any(|s| s.line.english().contains("part of")));
        assert_eq!(
            partial
                .iter()
                .filter(|s| s.line.english().contains("root"))
                .count(),
            1
        );
        let mut full = sample(at + 3 * WINDOW + 5, "192.0.2.3", true, true);
        full.journal.as_mut().unwrap().push(Event {
            at: at + 3 * WINDOW + 1,
            invalid: false,
            ip: "192.0.2.7".parse().unwrap(),
            accepted: true,
            root: false,
            login: None,
            method: None,
        });
        full.at += 5;
        let recovered = state.collect(full, false);
        assert_eq!(recovered.len(), 1, "{recovered:?}");
        assert!(recovered[0].line.english().contains("192.0.2.7"));
        let lost = state.collect(empty(at + 2 * DAY), false);
        assert_eq!(lost.len(), 1);
        assert!(lost[0].line.english().contains("last 24 hours"));
        assert!(state.collect(empty(at + 2 * DAY + 5), false).is_empty());
    }

    #[test]
    fn new_addresses_root_and_repeated_denials_are_grouped_without_raw_logs() {
        let start = now();
        let mut state = watch();
        assert!(
            state
                .collect(sample(start, "192.0.2.1", true, false), true)
                .is_empty()
        );
        assert!(
            state
                .collect(sample(start + 1, "192.0.2.1", true, false), false)
                .is_empty()
        );
        let next = state.collect(sample(start + 2, "192.0.2.2", true, false), false);
        assert!(
            next.len() == 1
                && next[0].line.english().contains("a new address")
                && next[0].line.english().contains("UTC")
        );
        let root = state.collect(sample(start + 3, "192.0.2.2", true, true), false);
        assert!(root.len() == 1 && root[0].line.english().contains("root"));
        assert!(
            state
                .collect(sample(start + 4, "192.0.2.2", true, true), false)
                .is_empty()
        );
        let failures = state.collect(sample(start + 5, "192.0.2.3", false, false), false);
        assert!(
            failures.len() == 1
                && failures[0].line.english().contains("192.0.2.3")
                && failures[0].line.english().contains("5")
        );
        assert!(
            state
                .collect(sample(start + 6, "192.0.2.3", false, false), false)
                .is_empty()
        );
        assert_eq!(
            state
                .collect(sample(start + 606, "192.0.2.3", false, false), false)
                .len(),
            1
        );
        assert!(!serde_json::to_string(&state).unwrap().contains("192.0.2"));
    }

    #[test]
    fn missing_journal_is_not_zero_events_and_expiry_reminders_are_not_repeated() {
        let mut state = watch();
        let start = now();
        let key = Uuid::new_v4();
        let reading = |n: i64| Snapshot {
            at: start + n,
            journal: None,
            partial: false,
            keys: Some(vec![
                ("anna".into(), key, start + 300),
                ("private-key".into(), Uuid::nil(), 0),
            ]),
        };
        let both = state.collect(reading(0), false);
        assert_eq!(both.len(), 2);
        assert!(
            both[0].line.english().contains("unavailable")
                && both[1].line.english().contains("anna")
                && both[1].line.english().contains("expires")
        );
        assert_eq!(state.journal, Some(false));
        assert!(state.collect(reading(12), false).is_empty());
        let expired = state.collect(reading(301), false);
        assert_eq!(expired.len(), 1);
        assert!(expired[0].line.english().contains("expired"));
        assert!(state.collect(reading(360), false).is_empty());
        assert!(
            state
                .collect(
                    Snapshot {
                        at: start + 400,
                        journal: Some(vec![]),
                        ..Default::default()
                    },
                    false
                )
                .is_empty()
        );
        assert_eq!(state.journal, Some(true));
        assert_eq!(state.keys, Some(false));
        let mut crowded = (0..HISTORY + 4)
            .map(|n| (n.to_string(), n as i64))
            .collect();
        bound(&mut crowded, 0);
        assert_eq!(crowded.len(), HISTORY);
        assert!(!crowded.contains_key("0"));
    }

    #[tokio::test]
    async fn all_logins_keep_complete_lines_for_each_recipient_and_commit_once() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = Notifications::default();
        let mut current = watch();
        current.settings.all_logins = true;
        current.settings.new_ip = false;
        current.settings.root = false;
        let at = now();
        current.checked = at - 10;
        db.save("ssh-watch:local", &current).await?;
        db.save("channels",&json!({"channels":{"webhook":{"enabled":true},"telegram":{"enabled":true},"mail":{"enabled":false}},
            "rules":{"local":{"routes":{"urgent":["telegram","webhook","mail"]}}}})).await?;
        let host = "ТестовыйСервер".repeat(4);
        let ip = "2001:db8:aaaa:bbbb:cccc:dddd:eeee:1234";
        let names = (0..23)
            .map(|i| format!("user{i:02}{}", "a".repeat(58)))
            .collect::<Vec<_>>();
        let entries = |clock| Snapshot {
            at: clock,
            partial: false,
            keys: Some(vec![]),
            journal: Some(
                names
                    .iter()
                    .map(|name| Event {
                        at,
                        invalid: false,
                        ip: ip.parse().unwrap(),
                        root: false,
                        accepted: true,
                        login: Some(name.clone()),
                        method: None,
                    })
                    .collect(),
            ),
        };
        let read = async || {
            db.run(|db| {
                let mut query = db.prepare("SELECT channel,message FROM deliveries ORDER BY id")?;
                Ok(query
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
        };
        for table in ["deliveries", "events"] {
            db.run(move |db| {
                db.execute_batch(&format!(
                    "CREATE TRIGGER reject_late_report BEFORE INSERT ON {table}
                     WHEN (SELECT count(*) FROM {table})>0
                     BEGIN SELECT raise(ABORT,'fixture partial write');END;"
                ))?;
                Ok(())
            })
            .await?;
            assert!(
                commit(&db, &notify, &current, at, Ok(entries(at)), &host)
                    .await
                    .is_err()
            );
            assert!(read().await?.is_empty());
            assert!(db.events(None, 99).await?.is_empty());
            assert_eq!(
                db.load::<Watch>("ssh-watch:local").await?.unwrap().checked,
                current.checked
            );
            db.run(|db| Ok(db.execute_batch("DROP TRIGGER reject_late_report")?))
                .await?;
        }
        commit(&db, &notify, &current, at, Ok(entries(at)), &host).await?;
        let saved = read().await?;
        let notices = db.events(None, 99).await?;
        assert!(notices.len() > 1 && saved.len() > 2);
        assert!(notices.iter().all(|v| v["actor"] == "ssh"
            && v["target"] == "local"
            && v["message"].as_str().unwrap().chars().count() <= 640));
        let body = notices
            .iter()
            .map(|v| v["message"].as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!body.contains(&host));
        assert!(saved.iter().all(|(destination, line)| destination != "mail"
            && line.contains(&host)
            && line.chars().count() <= 1500));
        for name in &names {
            let line = format!(" · {name} · {ip}");
            assert_eq!(body.matches(&line).count(), 1);
            let line = format!("User  {name}\nSource IP  {ip}");
            for dest in ["webhook", "telegram"] {
                assert_eq!(
                    saved
                        .iter()
                        .filter(|(k, text)| k == dest && text.contains(&line))
                        .count(),
                    1
                );
            }
        }
        // A restart and another poll can include the same boundary second.
        let prior = db.load::<Watch>("ssh-watch:local").await?.unwrap();
        commit(&db, &notify, &prior, at + 5, Ok(entries(at + 5)), &host).await?;
        assert_eq!(db.events(None, 99).await?, notices);
        assert_eq!(read().await?, saved);
        Ok(())
    }

    #[tokio::test]
    async fn ssh_bursts_leave_existing_alerts_intact_and_ignore_retired_nodes() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = Notifications::default();
        let mut current = watch();
        current.settings.all_logins = true;
        let at = now();
        current.checked = at - 10;
        db.save("ssh-watch:local", &current).await?;
        let remote = Uuid::new_v4().to_string();
        db.save("channels",&json!({"channels":{"webhook":{"enabled":true}},
            "rules":{"local":{"routes":{"urgent":["webhook"]}},&remote:{"routes":{"urgent":["webhook"]}}}})).await?;
        db.run(|db|{
            for i in 0..64{
                db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(1,'webhook','local',?1,'waiting',1,0)",[format!("other-{i}")])?;
            }
            Ok(())
        }).await?;
        let item = sample(at, "192.0.2.1", true, false);
        commit(&db, &notify, &current, at, Ok(item), "Lab").await?;
        let deferred = async || {
            db.run(|db| {
                let mut rows = db
                    .prepare("SELECT message FROM deliveries WHERE state='deferred' ORDER BY id")?;
                Ok(rows
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
        };
        let scheduled = deferred().await?;
        assert_eq!(scheduled.len(), 1);
        assert_eq!(scheduled[0].matches("192.0.2.1").count(), 5);
        db.run(|db|{
            for i in 1..64{
                db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(1,'webhook','local',?1,'deferred',1,0)",[format!("previous-{i}")])?;
                crate::store::put(db,&format!("incident-topic:{}",db.last_insert_rowid()),&"urgent")?;
            }
            Ok(())
        }).await?;
        let before = deferred().await?;
        commit(
            &db,
            &notify,
            &current,
            at + 1,
            Ok(sample(at + 1, "192.0.2.7", true, false)),
            "Lab",
        )
        .await?;
        assert_eq!(deferred().await?, before);
        let events = db.events(None, 99).await?;
        assert!(
            events
                .iter()
                .any(|e| field(e, "message").contains("Urgent notification queue full"))
        );
        assert!(
            events
                .iter()
                .any(|e| field(e, "message").matches("192.0.2.7").count() == 5)
        );
        current.node = remote.clone();
        db.save(&format!("ssh-watch:{remote}"), &current).await?;
        commit(
            &db,
            &notify,
            &current,
            at + 2,
            Ok(sample(at + 2, "192.0.2.9", true, false)),
            "Detached",
        )
        .await?;
        assert_eq!(db.events(None, 99).await?, events);
        assert_eq!(deferred().await?, before);
        Ok(())
    }

    #[tokio::test]
    async fn inbox_and_configured_channels_share_a_batch_and_honor_disable_during_fetch()
    -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = Notifications::default();
        let current = watch();
        let key = format!("{PREFIX}local");
        db.save(&key, &current).await?;
        db.save(
            "channels",
            &json!({"channels":{"webhook":{"enabled":true}},
            "rules":{"local":{"routes":{"urgent":["webhook"]}}}}),
        )
        .await?;
        assert_eq!(routes(&db, "local").await?, 1);
        let at = now();
        let send = || {
            commit(
                &db,
                &notify,
                &current,
                at,
                Ok(sample(at, "192.0.2.8", true, true)),
                "test-node",
            )
        };
        send().await?;
        send().await?;
        let events = db.events(None, 30).await?;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["target"], "local");
        assert_eq!(events[0]["actor"], "ssh");
        let line = events[0]["message"].as_str().unwrap();
        assert_eq!(
            line,
            format!(
                "SSH · {} · Sign-in as root from a new address · 192.0.2.8",
                timestamp(at)
            )
        );
        assert!(!line.contains("test-node"));
        assert_eq!(timestamp(1730012345).len(), 23);
        let mut disabled = watch();
        disabled.settings.enabled = false;
        db.save(&key, &disabled).await?;
        commit(
            &db,
            &notify,
            &current,
            at + 60,
            Ok(sample(at + 60, "192.0.2.10", true, true)),
            "test-node",
        )
        .await?;
        assert_eq!(db.events(None, 30).await?.len(), 1);
        let (count,body):(i64,String)=db.run(|c|Ok(c.query_row(
            "SELECT count(*), message FROM deliveries WHERE node='local' AND channel='webhook' AND state='waiting'",
            [], |r|Ok((r.get(0)?,r.get(1)?)))?)).await?;
        assert_eq!(count, 1);
        assert!(
            body.contains("192.0.2.8")
                && body.contains("test-node")
                && body.contains("User  root")
                && body.contains("New source IP")
                && body.contains("Log → Sign-ins and actions")
                && !body.contains("Authentication")
                && !body.contains("https://")
                && !body.contains("192.0.2.10")
        );
        Ok(())
    }
}
