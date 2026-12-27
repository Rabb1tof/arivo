//! Hub schedule. A missing observer never counts as a failed site request.
//! A working observer can still check a previously approved destination
//! during a target outage. While online the target must confirm its binding.
use super::{Web, command, target};
use crate::{
    now,
    observation::{Sample, Site},
    util::{field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct Check {
    id: Uuid,
    node: String,
    observer: String,
    site: Site,
    interval: u16,
    threshold: u8,
    paused: bool,
    next: i64,
    last_verified: i64,
    failures: u8,
    down_since: Option<i64>,
    last_restored: Option<i64>,
    last_duration: i64,
    history: VecDeque<Sample>,
    last_run: i64,
    worker: Option<Uuid>,
    boot: Uuid,
}
impl Check {
    fn new(data: &Value, boot: Uuid) -> Result<Self> {
        let interval = data["interval"].as_u64().unwrap_or_default();
        let threshold = data["threshold"].as_u64().unwrap_or_default();
        ensure!(
            matches!(interval, 1 | 5 | 10 | 15 | 30 | 60) && (1..=10).contains(&threshold),
            "Выберите интервал и порог от 1 до 10 ошибок"
        );
        let site: Site = serde_json::from_value(data["site"].clone())
            .context("Выберите опубликованный адрес")?;
        site.validate()?;
        let node = text(data, "node")?.to_owned();
        let observer = text(data, "observer")?.to_owned();
        ensure!(node != observer, "Выберите другой сервер для наблюдения");
        Ok(Self {
            id: Uuid::new_v4(),
            node,
            observer,
            site,
            interval: interval as u16,
            threshold: threshold as u8,
            paused: false,
            next: now() + 60,
            last_verified: now(),
            failures: 0,
            down_since: None,
            last_restored: None,
            last_duration: 0,
            history: VecDeque::new(),
            last_run: 0,
            worker: None,
            boot,
        })
    }
    fn key(&self) -> String {
        format!("availability:{}", self.id)
    }
    fn label(&self) -> String {
        format!(
            "{} · {}:{} · {}",
            self.site.instance,
            self.site.host,
            self.site.port,
            self.site.kind.to_uppercase()
        )
    }
    fn current(&self) -> &'static str {
        if self.paused {
            "paused"
        } else if self.history.is_empty() {
            "waiting"
        } else if self
            .history
            .front()
            .is_none_or(|s| s.ok.is_none() || now() - s.at > i64::from(self.interval) * 120 + 90)
        {
            "unknown"
        } else if self.down_since.is_some() {
            "down"
        } else if self.failures > 0 {
            "warning"
        } else {
            "up"
        }
    }
    fn public(&self, full: bool) -> Value {
        let mut row = json!({"id":self.id,"node":self.node,"observer":self.observer,"site":self.site,
            "interval":self.interval,"threshold":self.threshold,"paused":self.paused,"next":self.next,
            "failures":self.failures,"down_since":self.down_since,"last_restored":self.last_restored,
            "last_duration":self.last_duration,"last":self.history.front(),"state":self.current()});
        if full {
            row["history"] = json!(self.history);
        }
        row
    }
    fn observe(&mut self, point: Sample) -> Option<&'static str> {
        let transition = match point.ok {
            Some(false) => {
                self.failures = self.failures.saturating_add(1);
                if self.failures >= self.threshold && self.down_since.is_none() {
                    self.down_since = Some(
                        self.history
                            .get(self.threshold.saturating_sub(2) as usize)
                            .filter(|r| self.threshold > 1 && r.ok == Some(false))
                            .map(|r| r.at)
                            .unwrap_or(point.at),
                    );
                    Some("down")
                } else {
                    None
                }
            }
            Some(true) => {
                self.failures = 0;
                self.down_since.take().map(|t| {
                    self.last_duration = (point.at - t).max(0);
                    self.last_restored = Some(point.at);
                    "up"
                })
            }
            None => {
                self.failures = 0;
                None
            }
        };
        self.history.push_front(point);
        self.history.truncate(60);
        transition
    }
}
async fn options(s: &Web, node: &str) -> Result<Vec<Site>> {
    let t = target(s, node).await?;
    ensure!(
        t["online"] == true && t["control"] == true,
        "Нужна связь с исполнителем целевого сервера"
    );
    let values = command(s, node, "monitor-sites", json!({}))
        .await
        .context("Не удалось получить адреса. Проверьте версию и разрешение управления узлом")?;
    Ok(serde_json::from_value(values)?)
}
// A snapshot is shared within one scheduling pass. A delayed wave after
// slow measurements must re-confirm the routes before contacting an observer.
type Sites = Arc<Mutex<Option<(tokio::time::Instant, Result<Vec<Site>, String>)>>>;

async fn listed(s: &Web, node: &str, cache: &Sites, check: &mut Check) -> Result<()> {
    let mut snapshot = cache.lock().await;
    if snapshot
        .as_ref()
        .is_none_or(|(ts, _)| ts.elapsed() >= Duration::from_secs(5))
    {
        let rows = options(s, node).await.map_err(|e| e.to_string());
        *snapshot = Some((tokio::time::Instant::now(), rows));
    }
    check.last_verified = 0;
    let (_, items) = snapshot.as_ref().context("Адреса пока не подтверждены")?;
    let items = items.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        check.site.matches(items),
        "Адрес больше не принадлежит инстансу. Создайте проверку заново"
    );
    check.last_verified = now();
    Ok(())
}

async fn collect(s: &Web, check: &mut Check, sites: &Sites) -> Result<Sample> {
    // Invalidate a revoked address even while the observer is offline.
    // Preserve the last confirmation only for an explicitly offline owner.
    let verified = std::mem::take(&mut check.last_verified);
    let owner = target(s, &check.node).await?;
    ensure!(owner["control"] == true, "У цели отключено управление");
    if owner["online"] == true {
        listed(s, owner["id"].as_str().context("Нет узла")?, sites, check).await?;
    } else {
        ensure!(
            verified > 0 && (0..7 * 86400).contains(&now().saturating_sub(verified)),
            "Адрес давно не подтверждён целевым сервером"
        );
        check.last_verified = verified;
    }
    let watcher = target(s, &check.observer).await?;
    ensure!(
        watcher["online"] == true && watcher["control"] == true,
        "Наблюдатель недоступен. Измерения нет"
    );
    let value = command(
        s,
        &check.observer,
        "monitor-observe",
        json!({"site":check.site}),
    )
    .await
    .context("Наблюдатель не подтвердил результат. Проверьте его версию и связь")?;
    let mut point: Sample = serde_json::from_value(value)?;
    point.detail = point.detail.chars().take(180).collect();
    point.at = now();
    Ok(point)
}
async fn observer_slot(s: &Web, observer: &str) -> Result<tokio::sync::OwnedSemaphorePermit> {
    let pool = {
        let mut pools = s.maintenance.probes.lock().await;
        pools.retain(|_, p| Arc::strong_count(p) > 1);
        pools
            .entry(observer.into())
            .or_insert_with(|| Arc::new(Semaphore::new(4)))
            .clone()
    };
    Ok(
        tokio::time::timeout(Duration::from_secs(60), pool.acquire_owned())
            .await
            .context("Наблюдатель перегружен. Измерение пропущено")??,
    )
}
async fn run(s: &Web, id: Uuid, manual: bool, observer: &str, sites: Sites) -> Result<Value> {
    let slot = observer_slot(s, observer).await;
    let key = format!("availability:{id}");
    let db = &s.node.db;
    let token = Uuid::new_v4();
    let mut check = {
        let _hold = s.maintenance.schedule.lock().await;
        let mut c = db.load::<Check>(&key).await?.context("Нет проверки")?;
        ensure!(c.observer == observer, "Наблюдатель изменился");
        if !manual && (c.paused || c.next > now()) {
            return Ok(c.public(false));
        }
        ensure!(
            c.worker.is_none() || c.boot != s.maintenance.boot || now() - c.last_run > 120,
            "Проверка уже запущена"
        );
        c.worker = Some(token);
        c.boot = s.maintenance.boot;
        c.last_run = now();
        c.next = (now() / 60 + i64::from(c.interval)) * 60;
        db.save(&key, &c).await?;
        c
    };
    let point = match slot {
        Ok(_permit) => collect(s, &mut check, &sites).await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| Sample::unknown(&e.to_string()));
    let transition = check.observe(point.clone());
    check.worker = None;
    {
        let _hold = s.maintenance.schedule.lock().await;
        let current = db.load::<Check>(&key).await?.context("Проверка удалена")?;
        ensure!(
            current.worker == Some(token),
            "Состояние проверки изменилось"
        );
        check.paused = current.paused;
        notify(db, &s.notify, &check, &point, transition).await?;
    }
    Ok(check.public(true))
}

async fn notify(
    db: &crate::store::Store,
    channels: &crate::notify::Notifications,
    check: &Check,
    point: &Sample,
    transition: Option<&str>,
) -> Result<()> {
    let id = check.id;
    if let Some(state) = transition {
        let details = if state == "up" {
            format!("Связь восстановлена, простой {} с", check.last_duration)
        } else {
            format!("Нет доступа · {}", point.detail)
        };
        let message = format!(
            "{details} · {} · {} → {}",
            check.label(),
            check.observer,
            check.node
        );
        channels
            .incident(
                db,
                &check.node,
                &format!("probe-{id}"),
                state == "down",
                message.clone(),
                Some((check.key(), serde_json::to_value(check)?)),
            )
            .await?;
        db.record(
            "alert",
            Some((
                &check.node,
                "observer",
                if state == "up" { "done" } else { "failed" },
            )),
            message.clone(),
        )
        .await?;
    } else {
        db.save(&check.key(), check).await?;
        if point.ok.is_none() && check.history.get(1).is_none_or(|v| v.ok.is_some()) {
            db.record(
                "schedule",
                Some((&check.node, "observer", "unknown")),
                format!("Пропуск измерения · {} · {}", check.label(), point.detail),
            )
            .await?;
        }
    }
    Ok(())
}

pub(super) async fn schedules(s: &Web) -> Result<Vec<Value>> {
    let rows = s.node.db.list::<Check>("availability:").await?;
    Ok(rows.iter().map(|c|json!({"id":c.id,"title":c.label(),"targets":[c.node,c.observer],"action":"availability",
        "builtin":"availability","paused":c.paused,"next":[c.next],"cron":format!("Раз в {} мин",c.interval),"zone":"UTC"})).collect())
}
pub(super) async fn kick(s: &Web) -> Result<()> {
    let mut snapshots = BTreeMap::<String, Sites>::new();
    for c in s.node.db.list::<Check>("availability:").await? {
        if !c.paused
            && c.next <= now()
            && (c.worker.is_none() || c.boot != s.maintenance.boot || now() - c.last_run > 120)
        {
            let state = s.clone();
            let sites = snapshots.entry(c.node).or_default().clone();
            tokio::spawn(async move {
                let _ = run(&state, c.id, false, &c.observer, sites).await;
            });
        }
    }
    Ok(())
}

pub(super) async fn call(s: &Web, action: &str, data: &Value) -> Result<Value> {
    let node = text(data, "node")?;
    let db = &s.node.db;
    match action {
        "probe-options" => return Ok(json!({"sites":options(s,node).await?})),
        "probe-list" => {
            let rows = db.list::<Check>("availability:").await?;
            let id = field(data, "id");
            let instance = field(data, "instance");
            let entries = rows
                .iter()
                .filter(|r| {
                    r.node == node
                        && (id.is_empty() || r.id.to_string() == id)
                        && (instance.is_empty() || r.site.instance == instance)
                })
                .map(|r| r.public(!id.is_empty()))
                .collect::<Vec<_>>();
            return Ok(json!({"items":entries}));
        }
        "probe-save" => {
            let value = Check::new(data, s.maintenance.boot)?;
            let observer = target(s, &value.observer).await?;
            ensure!(
                observer["online"] == true && observer["control"] == true,
                "Выберите доступный узел с разрешённым управлением"
            );
            ensure!(
                value.site.matches(&options(s, node).await?),
                "Можно выбрать только опубликованные адреса этого инстанса"
            );
            let _guard = s.maintenance.schedule.lock().await;
            let rows = db.list::<Check>("availability:").await?;
            ensure!(rows.len() < 64, "Достигнут предел в 64 проверки");
            ensure!(
                !rows.iter().any(|r| r.node == value.node
                    && r.observer == value.observer
                    && r.site == value.site),
                "Такая проверка уже есть"
            );
            db.save(&value.key(), &value).await?;
            db.record(
                "schedule",
                Some((node, "owner", "done")),
                format!(
                    "Проверка доступности · {} · {} → {node}",
                    value.label(),
                    value.observer
                ),
            )
            .await?;
            return Ok(value.public(false));
        }
        _ => (),
    }
    let id = Uuid::parse_str(text(data, "id")?)?;
    let key = format!("availability:{id}");
    let guard = s.maintenance.schedule.lock().await;
    let mut existing = db
        .load::<Check>(&key)
        .await?
        .filter(|r| r.node == node && r.observer == field(data, "observer"))
        .context("Выберите цель и наблюдателя этой проверки")?;
    match action {
        "probe-run" => {
            drop(guard);
            run(s, id, true, &existing.observer, Sites::default()).await
        }
        "probe-pause" => {
            existing.paused = data["paused"]
                .as_bool()
                .context("Укажите состояние расписания")?;
            if !existing.paused {
                existing.next = now() + 60;
            }
            db.save(&key, &existing).await?;
            Ok(existing.public(false))
        }
        "probe-delete" => {
            ensure!(data["confirm"] == true, "Подтвердите удаление проверки");
            db.delete(&key).await?;
            Ok(json!({"removed":true}))
        }
        _ => bail!("Неизвестный запрос доступности"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn observers_share_live_publications_and_nine_checks_wait_for_a_slot() -> Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (_dir, s, listener) = super::super::jobs::guards::fixture().await?;
        let site = config()["site"].clone();
        let server = tokio::spawn(async move {
            for sites in [json!([site]), json!([])] {
                let (mut client, _) =
                    tokio::time::timeout(Duration::from_secs(8), listener.accept()).await??;
                let len = client.read_u32().await?;
                let mut packet = vec![0; len as usize];
                client.read_exact(&mut packet).await?;
                let request: Value = serde_json::from_slice(&packet)?;
                assert_eq!(request["op"], "monitor_sites");
                let response = serde_json::to_vec(&json!({"data":sites}))?;
                client.write_u32(response.len() as u32).await?;
                client.write_all(&response).await?;
            }
            Ok::<_, anyhow::Error>(())
        });
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let shared = Sites::default();
        let results = futures_util::future::join_all((0..9).map(|_| async {
            let _slot = observer_slot(&s, "observer").await?;
            let concurrent = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(concurrent, Ordering::SeqCst);
            let mut probe = Check::new(&config(), s.maintenance.boot)?;
            listed(&s, "local", &shared, &mut probe).await?;
            tokio::time::sleep(Duration::from_millis(40)).await;
            active.fetch_sub(1, Ordering::SeqCst);
            Ok::<_, anyhow::Error>(probe)
        }))
        .await;
        let mut probes = results.into_iter().collect::<Result<Vec<_>>>()?;
        assert_eq!(probes.len(), 9);
        assert_eq!(peak.load(Ordering::SeqCst), 4);
        let probe = &mut probes[0];
        assert!(probe.last_verified > 0);
        probe.node = "local".into();
        let revoked = collect(&s, probe, &Sites::default())
            .await
            .err()
            .context("отправлен запрос на отозванный адрес")?;
        assert!(revoked.to_string().contains("Адрес больше не принадлежит"));
        assert_eq!(probe.last_verified, 0);
        server.await??;
        Ok(())
    }

    fn config() -> Value {
        json!({"node":"app","observer":"observer","interval":5,"threshold":2,"site":{"host":"app.example.org","instance":"demo:prod","kind":"https","port":443,"code":200,"expected":null}})
    }
    #[tokio::test]
    async fn one_incident_two_alerts_and_missing_observer_is_not_an_outage() -> Result<()> {
        let db = crate::store::Store::open(std::path::Path::new(":memory:"))?;
        let channels = crate::notify::Notifications::default();
        db.save(
            "channels",
            &json!({"channels":{"webhook":{"enabled":true}},
        "rules":{"app":{"routes":{"urgent":["webhook"]}}}}),
        )
        .await?;
        let mut c = Check::new(&config(), Uuid::new_v4())?;
        let mut notifications = Vec::new();
        for (i, ok) in [
            Some(true),
            Some(false),
            None,
            Some(false),
            Some(false),
            Some(false),
            None,
            Some(true),
            Some(true),
        ]
        .into_iter()
        .enumerate()
        {
            let point = Sample {
                ok,
                at: now() - 400 + i as i64 * 30,
                ..Default::default()
            };
            let edge = c.observe(point.clone());
            notify(&db, &channels, &c, &point, edge).await?;
            if let Some(edge) = edge {
                notifications.push(edge);
            }
            if i == 2 {
                assert!(c.down_since.is_none())
            }
            if i == 6 {
                assert_eq!(c.current(), "unknown");
                assert!(c.down_since.is_some());
            }
            c = serde_json::from_value(json!(c))?;
        }
        assert_eq!(notifications, ["down", "up"]);
        let alarm = db.events(Some("alert".into()), 20).await?;
        assert_eq!(alarm.len(), 2);
        assert!(
            alarm
                .iter()
                .all(|e| field(e, "message").contains("observer → app"))
        );
        assert_eq!(
            db.run(
                |c| Ok(c.query_row("SELECT COUNT(*) FROM deliveries", [], |row| row
                    .get::<_, i64>(0))?)
            )
            .await?,
            2
        );
        assert_eq!(c.last_duration, 120);
        assert!(c.public(true)["history"].is_array());
        Ok(())
    }
    #[test]
    fn only_a_separate_observer_and_known_intervals_are_accepted() {
        let mut v = config();
        v["observer"] = json!("app");
        assert!(Check::new(&v, Uuid::new_v4()).is_err());
        let mut v = config();
        v["interval"] = json!(0);
        assert!(Check::new(&v, Uuid::new_v4()).is_err());
    }
}
