//! Optional SSH summaries on the hub. Storage contains only settings,
//! bounded cooldowns and remembered IP digests. Never persist journal lines.
use super::*;
use crate::store::Store;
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

fn timestamp(at: i64) -> String {
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(at) else {
        return "Время неизвестно".into();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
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

    fn collect(&mut self, mut sample: Snapshot, baseline: bool) -> Vec<String> {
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
            notices.push(format!("{} · Доступны только последние сутки. Более ранние события SSH за время сбоя могли быть пропущены",timestamp(clock)));
        }
        if !baseline && logins && sample.partial && !self.partial {
            self.gap = clock;
            notices.push(format!(
                "{} · Получена только часть журнала SSH. Сверьте события на сервере",
                timestamp(clock)
            ));
        }
        self.unavailable = false;
        if logins && let Some(ref mut events) = sample.journal {
            let mut denied = BTreeMap::<IpAddr, (usize, i64)>::new();
            let mut windows = BTreeMap::<IpAddr, VecDeque<i64>>::new();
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
                    if self.settings.all_logins {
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
                    let root = e.root
                        && (self.settings.all_logins
                            || self.settings.root
                                && self.emit(format!("root:{addr}"), e.at, WINDOW));
                    let new = fresh && self.settings.new_ip;
                    if new || root || self.settings.all_logins {
                        let why = match (root, new) {
                            (true, true) => "Вход root с нового адреса",
                            (true, false) => "Вход root",
                            (false, true) => "Вход с нового адреса",
                            (false, false) => "Успешный вход",
                        };
                        let account = e
                            .login
                            .as_deref()
                            .filter(|name| {
                                self.settings.all_logins
                                    && !e.root
                                    && crate::ssh_access::valid_login(name)
                            })
                            .map(|name| format!(" · {name}"))
                            .unwrap_or_default();
                        notices.push(format!("{} · {why}{account} · {}", timestamp(e.at), e.ip));
                    }
                } else if self.settings.failures
                    && !baseline
                    && e.at >= since.saturating_sub(WINDOW)
                {
                    let window = windows.entry(e.ip).or_default();
                    while window.front().is_some_and(|at| *at < e.at - WINDOW) {
                        window.pop_front();
                    }
                    window.push_back(e.at);
                    if window.len() >= 5 && e.at >= since {
                        denied.insert(e.ip, (window.len(), e.at));
                    }
                }
            }
            for (ip, (count, last)) in denied {
                if self.emit(format!("failed:{}", digest(ip.to_string())), last, WINDOW) {
                    notices.push(format!(
                        "{} · Отказов за 10 мин · {count} · {ip}",
                        timestamp(last)
                    ));
                }
            }
        } else if !baseline && self.journal != Some(false) && logins {
            notices.push(format!(
                "{} · Журнал SSH недоступен. Входы пока не проверяются",
                timestamp(clock)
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
                        let state = if expired {
                            "истёк"
                        } else {
                            "истекает"
                        };
                        notices.push(format!(
                            "{} · Срок ключа пользователя {user} {state}",
                            timestamp(expires)
                        ));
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
    let query = json!({"since":since,"journal":settings.logins(),"keys":settings.expiry,"login_names":settings.all_logins});
    let raw = if id == "local" {
        node.call("ssh-protection-sample", query).await?
    } else {
        fleet.call(id, "ssh-protection-sample", &query).await?
    };
    let reading: Snapshot =
        serde_json::from_value(raw).context("Не удалось разобрать состояние защиты SSH")?;
    ensure!(
        reading.at.abs_diff(now()) <= 300
            && reading.journal.as_ref().is_none_or(|v| v.len() <= 1024)
            && reading.keys.as_ref().is_none_or(|v| v.len() <= 1024),
        "Сверьте время и состояние агента"
    );
    Ok(reading)
}

async fn routes(db: &Store, id: &str) -> Result<usize> {
    let config = db.load::<Value>("channels").await?.unwrap_or_default();
    Ok(config["rules"][id]["routes"]["urgent"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|dest| config["channels"][*dest]["enabled"] == true)
        .count())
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
        "Выберите сервер"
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
        "Подтвердите выбор уведомлений SSH"
    );
    let settings: Settings = serde_json::from_value(data["settings"].clone())
        .context("Проверьте параметры уведомлений SSH")?;
    let baseline = if settings.enabled {
        ensure!(
            settings.logins() || settings.expiry,
            "Выберите хотя бы одно событие SSH"
        );
        ensure!(
            !settings.external || count > 0,
            "Для внешней отправки выберите получателя срочных сообщений в интеграциях"
        );
        Some(read_sample(node, fleet, id, now() - DAY, &settings).await?)
    } else {
        None
    };
    let _hold = COMMIT.lock().await;
    let old = node.db.load::<Watch>(&key).await?.unwrap_or_default();
    ensure!(
        data["revision"] == json!(old.revision),
        "Настройки изменились. Откройте защиту SSH заново"
    );
    let mut watch = Watch {
        node: id.into(),
        settings,
        revision: Uuid::new_v4(),
        ..Default::default()
    };
    if let Some(snapshot) = baseline {
        watch.seen = old.seen;
        watch.sent = old.sent;
        watch.collect(snapshot, true);
        watch.polled = now();
    }
    node.db.save(&key, &watch).await?;
    WAKE.notify_one();
    node.db
        .record(
            "ssh-admin",
            Some((id, "owner", "done")),
            if watch.settings.enabled {
                "Настроены уведомления SSH"
            } else {
                "Уведомления SSH отключены"
            },
        )
        .await?;
    Ok(watch.visible(count))
}

// Keep each event intact. The journal and outbound transports have distinct
// character limits, including the prefix and every joining newline.
fn packets(rows: &[String], prefix: &str, limit: usize) -> Result<Vec<String>> {
    let head = prefix.chars().count();
    let mut result = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for row in rows {
        let length = row.chars().count();
        ensure!(
            head + length <= limit,
            "Строка уведомления SSH слишком длинная"
        );
        if !current.is_empty() && used + 1 + length > limit {
            result.push(std::mem::take(&mut current));
        }
        if current.is_empty() {
            current.push_str(prefix);
            used = head;
        } else {
            current.push('\n');
            used += 1;
        }
        current.push_str(row);
        used += length;
    }
    if !current.is_empty() {
        result.push(current);
    }
    Ok(result)
}

async fn commit(
    db: &Store,
    notify: &Notifications,
    watch: &Watch,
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
    let local = packets(&rows, "SSH · ", 640)?;
    let external = if live.settings.external {
        let server = name
            .chars()
            .filter(|c| !c.is_control())
            .take(72)
            .collect::<String>();
        packets(&rows, &format!("SSH · {server} · "), 1500)?
    } else {
        Vec::new()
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
            let (channels, full) = Notifications::enqueue_ssh(&tx, &live.node, &external)?;
            let record = |message| {
                let subject = Some((live.node.as_str(), "ssh", "done"));
                Store::event_writer("security", subject, message, Value::Null)(&tx)
            };
            for message in local {
                record(message)?;
            }
            if full {
                let warning = "Очередь срочных сообщений заполнена. Часть событий не отправлена в интеграции. Сверьте входы в журнале панели.";
                record(format!("SSH · {} · {warning}", timestamp(live.checked)))?;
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
            let sample = tokio::time::timeout(
                Duration::from_secs(12),
                read_sample(node, fleet, &watch.node, watch.since(), &watch.settings),
            )
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Проверка SSH задерживается")));
            if let Err(e) = commit(&node.db, notify, &watch, sample, name).await {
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
            root,
            login: None,
        };
        Snapshot {
            at,
            journal: Some(vec![item; 5]),
            partial: false,
            keys: Some(vec![]),
        }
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
        assert!(state.collect(baseline, true).is_empty());
        let mut another = sample(at, "192.0.2.1", true, false);
        another.at += 1;
        another.journal.as_mut().unwrap().truncate(3);
        assert_eq!(state.collect(another, false).len(), 2);
        let mut resumed: Watch = serde_json::from_slice(&serde_json::to_vec(&state)?)?;
        let mut next = sample(at + 2, "192.0.2.1", true, true);
        next.journal.as_mut().unwrap().truncate(1);
        assert!(resumed.collect(next, false)[0].contains("root"));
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
    fn recovery_reads_each_source_from_its_own_last_good_observation() {
        let at = now();
        let key = Uuid::new_v4();
        for (miss_log, miss_keys) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut state = watch();
            let event = Event {
                at: at + 30,
                ip: "192.0.2.31".parse().unwrap(),
                accepted: true,
                root: false,
                login: None,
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
                notices.iter().filter(|s| s.contains("192.0.2.31")).count(),
                1,
                "{miss_log}/{miss_keys}: {notices:?}"
            );
            assert_eq!(
                notices.iter().filter(|s| s.contains("истёк")).count(),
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
        assert!(events[0].contains("Отказов") && events[0].contains(&timestamp(at + 80)));
        let mut part = sample(at + 3 * WINDOW + 5, "192.0.2.3", true, true);
        part.partial = true;
        let partial = state.collect(part, false);
        assert!(partial.iter().any(|s| s.contains("часть")));
        assert_eq!(partial.iter().filter(|s| s.contains("root")).count(), 1);
        let mut full = sample(at + 3 * WINDOW + 5, "192.0.2.3", true, true);
        full.journal.as_mut().unwrap().push(Event {
            at: at + 3 * WINDOW + 1,
            ip: "192.0.2.7".parse().unwrap(),
            accepted: true,
            root: false,
            login: None,
        });
        full.at += 5;
        let recovered = state.collect(full, false);
        assert_eq!(recovered.len(), 1, "{recovered:?}");
        assert!(recovered[0].contains("192.0.2.7"));
        let lost = state.collect(empty(at + 2 * DAY), false);
        assert_eq!(lost.len(), 1);
        assert!(lost[0].contains("сутки"));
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
        assert!(next.len() == 1 && next[0].contains("нового адреса") && next[0].contains("UTC"));
        let root = state.collect(sample(start + 3, "192.0.2.2", true, true), false);
        assert!(root.len() == 1 && root[0].contains("root"));
        assert!(
            state
                .collect(sample(start + 4, "192.0.2.2", true, true), false)
                .is_empty()
        );
        let failures = state.collect(sample(start + 5, "192.0.2.3", false, false), false);
        assert!(
            failures.len() == 1 && failures[0].contains("192.0.2.3") && failures[0].contains("5")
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
            both[0].contains("недоступен")
                && both[1].contains("anna")
                && both[1].contains("истекает")
        );
        assert_eq!(state.journal, Some(false));
        assert!(state.collect(reading(12), false).is_empty());
        let expired = state.collect(reading(301), false);
        assert_eq!(expired.len(), 1);
        assert!(expired[0].contains("истёк"));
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
                        ip: ip.parse().unwrap(),
                        root: false,
                        accepted: true,
                        login: Some(name.clone()),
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
                commit(&db, &notify, &current, Ok(entries(at)), &host)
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
        commit(&db, &notify, &current, Ok(entries(at)), &host).await?;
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
        commit(&db, &notify, &prior, Ok(entries(at + 5)), &host).await?;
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
        commit(&db, &notify, &current, Ok(item), "Lab").await?;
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
            Ok(sample(at + 1, "192.0.2.7", true, false)),
            "Lab",
        )
        .await?;
        assert_eq!(deferred().await?, before);
        let events = db.events(None, 99).await?;
        assert!(
            events
                .iter()
                .any(|e| field(e, "message").contains("Очередь срочных сообщений заполнена"))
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
                "SSH · {} · Вход root с нового адреса · 192.0.2.8",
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
                && !body.contains("192.0.2.10")
        );
        Ok(())
    }
}
