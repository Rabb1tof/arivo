//! Optional SSH summaries on the hub. Storage contains only settings,
//! bounded cooldowns and remembered IP digests. Never persist journal lines.
use super::*;
use crate::store::Store;
use tokio::sync::Mutex;

const PREFIX: &str = "ssh-watch:";
const DAY: i64 = 86400;
const WINDOW: i64 = 600;
const HISTORY: usize = 4096;
static COMMIT: Mutex<()> = Mutex::const_new(());
static TICK: Mutex<()> = Mutex::const_new(());

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Settings {
    enabled: bool,
    external: bool,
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
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute()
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

impl Watch {
    fn visible(&self, routes: usize) -> Value {
        json!({"node":self.node,"settings":self.settings,"revision":self.revision,"routes":routes,
            "checked":self.checked,"unavailable":self.unavailable,"journal":self.journal,
            "keys":self.keys,"partial":self.partial})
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
        let since = self.checked.min(clock);
        self.unavailable = false;
        if let Some(ref mut events) = sample.journal {
            let mut denied = BTreeMap::<IpAddr, (usize, i64)>::new();
            events.sort_by_key(|e| e.at);
            for e in events
                .iter()
                .filter(|e| e.at > 0 && e.at <= clock && e.at >= clock - DAY)
            {
                if e.accepted {
                    let addr = digest(e.ip.to_canonical().to_string());
                    let fresh = self.seen.insert(addr.clone(), e.at).is_none();
                    if baseline || e.at < since {
                        continue;
                    }
                    let root = e.root
                        && self.settings.root
                        && self.emit(format!("root:{addr}"), e.at, WINDOW);
                    let new = fresh && self.settings.new_ip;
                    if new || root {
                        let why = match (root, new) {
                            (true, true) => "Вход root с нового адреса",
                            (true, false) => "Вход root",
                            _ => "Вход с нового адреса",
                        };
                        notices.push(format!("{} · {why} · {}", timestamp(e.at), e.ip));
                    }
                } else if e.at >= clock - WINDOW {
                    let group = denied.entry(e.ip).or_default();
                    group.0 += 1;
                    group.1 = e.at;
                }
            }
            if self.settings.failures && !baseline {
                for (ip, (count, last)) in denied {
                    if count >= 5
                        && last >= since
                        && self.emit(format!("failed:{}", digest(ip.to_string())), last, WINDOW)
                    {
                        notices.push(format!(
                            "{} · Отказов за 10 мин · {count} · {ip}",
                            timestamp(last)
                        ));
                    }
                }
            }
        } else if !baseline
            && self.journal != Some(false)
            && (self.settings.new_ip || self.settings.root || self.settings.failures)
        {
            notices.push(format!(
                "{} · Журнал SSH недоступен. Входы пока не проверяются",
                timestamp(clock)
            ));
        }
        self.partial = sample.partial;
        self.journal = Some(sample.journal.is_some());
        if self.settings.expiry {
            self.keys = Some(sample.keys.is_some());
            if !baseline && let Some(entries) = sample.keys {
                for (user, id, expires) in entries {
                    if !crate::ssh_access::valid_login(&user)
                        || expires == 0
                        || expires > clock + DAY
                        || expires < since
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
    keys: bool,
) -> Result<Snapshot> {
    let query = json!({"since":since,"keys":keys});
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
            settings.new_ip || settings.root || settings.failures || settings.expiry,
            "Выберите хотя бы одно событие SSH"
        );
        ensure!(
            !settings.external || count > 0,
            "Для внешней отправки выберите получателя срочных сообщений в интеграциях"
        );
        Some(read_sample(node, fleet, id, now() - DAY, settings.expiry).await?)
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
    }
    node.db.save(&key, &watch).await?;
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
    let snapshot = match reading {
        Ok(value) if value.at > live.checked => value,
        Ok(_) => return Ok(()),
        Err(_) => {
            live.unavailable = true;
            return db.save(&key, &live).await;
        }
    };
    let rows = live.collect(snapshot, false);
    if !rows.is_empty() {
        let mut message = format!(
            "SSH · {} · {}",
            name.chars()
                .filter(|c| !c.is_control())
                .take(72)
                .collect::<String>(),
            rows.iter().take(6).cloned().collect::<Vec<_>>().join("\n")
        );
        if rows.len() > 6 {
            message.push_str(&format!("\nЕщё событий · {}", rows.len() - 6));
        }
        if live.settings.external {
            notify
                .scheduled(
                    db,
                    &watch.node,
                    "urgent",
                    format!("ssh-report:{}", watch.node),
                    json!(digest(&message)),
                    message.clone(),
                )
                .await?;
        }
        db.record("security", Some((&watch.node, "ssh", "done")), message)
            .await?;
    }
    db.save(&key, &live).await
}

pub(crate) async fn tick(node: &Node, fleet: &Fleet, notify: &Notifications) -> Result<()> {
    let Ok(_hold) = TICK.try_lock() else {
        return Ok(());
    };
    let work = node
        .db
        .list::<Watch>(PREFIX)
        .await?
        .into_iter()
        .filter(|w| w.settings.enabled && w.checked <= now() - 45)
        .collect::<Vec<_>>();
    if work.is_empty() {
        return Ok(());
    }
    let servers = fleet.nodes(node).await?;
    for watch in work {
        let Some(server) = servers
            .as_array()
            .into_iter()
            .flatten()
            .find(|v| v["id"] == watch.node)
        else {
            continue;
        };
        let name = server["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| server["snapshot"]["host"]["name"].as_str())
            .unwrap_or(&watch.node);
        let sample = tokio::time::timeout(
            Duration::from_secs(12),
            read_sample(
                node,
                fleet,
                &watch.node,
                watch.checked.min(now() - WINDOW),
                watch.settings.expiry,
            ),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Проверка SSH задерживается")));
        if let Err(e) = commit(&node.db, notify, &watch, sample, name).await {
            crate::trace::Trace::failure("ssh-alerts", &e);
        }
    }
    Ok(())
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
        };
        Snapshot {
            at,
            journal: Some(vec![item; 5]),
            partial: false,
            keys: Some(vec![]),
        }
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
