//! Hub schedule. A missing observer never counts as a failed site request.
//! A working observer can still check a previously approved destination
//! during a target outage. While online the target must confirm its binding.
use super::{Web, command, target};
use crate::{
    language::{Msg, Text},
    now,
    observation::{Sample, Site},
    util::{field, text},
};
use anyhow::{Result, bail, ensure};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    former_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    former_observer: Option<String>,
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
    #[serde(default)]
    interrupted: bool,
    #[serde(default)]
    last_interrupted: bool,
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
            crate::language::Msg("server.automation.threshold")
        );
        let site: Site = serde_json::from_value(data["site"].clone())
            .map_err(|e| crate::language::Msg("server.ops.published").because(e))?;
        site.validate()?;
        let node = text(data, "node")?.to_owned();
        let observer = text(data, "observer")?.to_owned();
        ensure!(
            node != observer,
            crate::language::Msg("server.automation.observer")
        );
        Ok(Self {
            id: Uuid::new_v4(),
            node,
            observer,
            former_target: None,
            former_observer: None,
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
            interrupted: false,
            last_interrupted: false,
            history: VecDeque::new(),
            last_run: 0,
            worker: None,
            boot,
        })
    }
    fn detached(&self) -> bool {
        self.former_target.is_some() || self.former_observer.is_some()
    }
    fn check_nodes(&mut self, active: &std::collections::BTreeSet<String>) {
        if !active.contains(&self.node) {
            self.former_target.get_or_insert_with(|| self.node.clone());
        }
        if !active.contains(&self.observer) {
            self.former_observer
                .get_or_insert_with(|| self.observer.clone());
        }
        if self.detached() {
            self.paused = true;
            self.worker = None;
        }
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
    fn stale(&self, at: i64) -> bool {
        self.history.front().is_some_and(|s| {
            at < s.at || at.saturating_sub(s.at) > i64::from(self.interval) * 120 + 90
        })
    }
    fn gap(&mut self, at: i64, detail: Msg) {
        self.failures = 0;
        self.interrupted |= self.down_since.is_some();
        // Keep the original reason for an already unknown interval. A pause
        // does not constitute a measurement if none has ever been made.
        if self.history.front().is_none_or(|v| v.ok.is_none()) {
            return;
        }
        self.history.push_front(Sample {
            at,
            ..Sample::unknown(detail)
        });
        self.history.truncate(60);
    }
    fn current(&self) -> &'static str {
        if self.paused {
            "paused"
        } else if self.history.is_empty() {
            "waiting"
        } else if self.stale(now()) || self.history.front().is_none_or(|s| s.ok.is_none()) {
            "unknown"
        } else if self.down_since.is_some() && self.failures >= self.threshold {
            "down"
        } else if self.failures > 0 {
            "warning"
        } else {
            "up"
        }
    }
    fn public(&self, full: bool) -> Value {
        let stale = self.stale(now());
        let mut row = json!({"id":self.id,"node":self.node,"observer":self.observer,"site":self.site,
            "detached":self.detached(),"former_target":self.former_target,"former_observer":self.former_observer,
            "interval":self.interval,"threshold":self.threshold,"paused":self.paused,"next":self.next,
            "failures":if stale{0}else{self.failures},"down_since":self.down_since,"last_restored":self.last_restored,
            "interrupted":self.interrupted || (self.down_since.is_some() && stale),"last_interrupted":self.last_interrupted,
            "last_duration":self.last_duration,"last":self.history.front().map(Sample::public),"state":self.current()});
        if full {
            row["history"] = json!(self.history.iter().map(Sample::public).collect::<Vec<_>>());
        }
        row
    }
    fn observe(&mut self, point: Sample) -> Option<&'static str> {
        if self.stale(point.at) {
            let at = self.history[0]
                .at
                .saturating_add(i64::from(self.interval) * 60)
                .min(point.at);
            self.gap(at, Msg("server.availability.interrupted"));
        }
        if self.history.front().is_some_and(|s| s.ok.is_none()) {
            self.failures = 0;
            self.interrupted |= self.down_since.is_some();
        }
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
                    self.last_interrupted = std::mem::take(&mut self.interrupted);
                    self.last_duration = if self.last_interrupted {
                        0
                    } else {
                        point.at.saturating_sub(t).max(0)
                    };
                    self.last_restored = Some(point.at);
                    "up"
                })
            }
            None => {
                self.interrupted |= self.down_since.is_some();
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
        crate::language::Msg("server.automation.executor")
    );
    let values = command(s, node, "monitor-sites", json!({}))
        .await
        .map_err(|e| crate::language::Msg("server.automation.addresses").because(e))?;
    Ok(serde_json::from_value(values)?)
}
// A snapshot is shared within one scheduling pass. A delayed wave after
// slow measurements must re-confirm the routes before contacting an observer.
type Sites = Arc<Mutex<Option<(tokio::time::Instant, Result<Vec<Site>, Msg>)>>>;

async fn listed(s: &Web, node: &str, cache: &Sites, check: &mut Check) -> Result<()> {
    let mut snapshot = cache.lock().await;
    if snapshot
        .as_ref()
        .is_none_or(|(ts, _)| ts.elapsed() >= Duration::from_secs(5))
    {
        let rows = options(s, node)
            .await
            .map_err(|e| Sample::cause(&e, Msg("server.automation.addresses")));
        *snapshot = Some((tokio::time::Instant::now(), rows));
    }
    check.last_verified = 0;
    let (_, items) = snapshot
        .as_ref()
        .ok_or(crate::language::Msg("server.automation.unconfirmed"))?;
    let items = items.as_ref().map_err(|e| *e)?;
    ensure!(
        check.site.matches(items),
        crate::language::Msg("server.automation.revoked")
    );
    check.last_verified = now();
    Ok(())
}

async fn collect(s: &Web, check: &mut Check, sites: &Sites) -> Result<Sample> {
    // Invalidate a revoked address even while the observer is offline.
    // Preserve the last confirmation only for an explicitly offline owner.
    let verified = std::mem::take(&mut check.last_verified);
    let owner = target(s, &check.node).await?;
    ensure!(
        owner["control"] == true,
        crate::language::Msg("server.automation.disabled")
    );
    if owner["online"] == true {
        listed(
            s,
            owner["id"]
                .as_str()
                .ok_or(crate::language::Msg("server.automation.node"))?,
            sites,
            check,
        )
        .await?;
    } else {
        ensure!(
            verified > 0 && (0..7 * 86400).contains(&now().saturating_sub(verified)),
            crate::language::Msg("server.automation.stale")
        );
        check.last_verified = verified;
    }
    let watcher = target(s, &check.observer).await?;
    ensure!(
        watcher["online"] == true && watcher["control"] == true,
        crate::language::Msg("server.automation.observer_offline")
    );
    let value = command(
        s,
        &check.observer,
        "monitor-observe",
        json!({"site":check.site}),
    )
    .await
    .map_err(|e| crate::language::Msg("server.automation.observer_reply").because(e))?;
    let mut point: Sample = serde_json::from_value(value)?;
    point.receive();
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
            .map_err(|e| crate::language::Msg("server.automation.overloaded").because(e))??,
    )
}
async fn run(s: &Web, id: Uuid, manual: bool, observer: &str, sites: Sites) -> Result<Value> {
    let slot = observer_slot(s, observer).await;
    let key = format!("availability:{id}");
    let db = &s.node.db;
    let token = Uuid::new_v4();
    let mut check = {
        let _hold = s.maintenance.schedule.lock().await;
        let _devices = s.fleet.probe_membership().await;
        let mut c = db
            .load::<Check>(&key)
            .await?
            .ok_or(crate::language::Msg("server.automation.check"))?;
        c.check_nodes(&registered(s).await?);
        ensure!(
            !c.detached(),
            crate::language::Msg("server.automation.disconnected")
        );
        ensure!(
            c.observer == observer,
            crate::language::Msg("server.automation.observer_changed")
        );
        if !manual && (c.paused || c.next > now()) {
            return Ok(c.public(false));
        }
        ensure!(
            c.worker.is_none() || c.boot != s.maintenance.boot || now() - c.last_run > 120,
            crate::language::Msg("server.automation.running")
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
    .unwrap_or_else(|e| Sample::unknown(Sample::cause(&e, Msg("server.availability.unavailable"))));
    let transition = check.observe(point.clone());
    check.worker = None;
    {
        let _hold = s.maintenance.schedule.lock().await;
        let _devices = s.fleet.probe_membership().await;
        let current = db
            .load::<Check>(&key)
            .await?
            .ok_or(crate::language::Msg("server.automation.deleted"))?;
        ensure!(
            current.worker == Some(token),
            crate::language::Msg("server.automation.state")
        );
        check.paused = current.paused;
        let host = s.node.metrics.latest.borrow().host.name.clone();
        notify(db, &s.notify, &check, &point, transition, &host).await?;
    }
    Ok(check.public(true))
}

async fn notify(
    db: &crate::store::Store,
    channels: &crate::notify::Notifications,
    check: &Check,
    point: &Sample,
    transition: Option<&str>,
    host: &str,
) -> Result<()> {
    let id = check.id;
    if let Some(state) = transition {
        let mut args = json!({"site":check.label(),"observer":check.observer,"node":check.node});
        let key = if state == "up" && check.last_interrupted {
            "server.availability.restored_gap"
        } else if state == "up" {
            args["seconds"] = json!(check.last_duration);
            "server.availability.restored"
        } else {
            args["reason"] = json!(point.alert_detail());
            "server.availability.down"
        };
        // One incident and checkpoint. The delivery queue renders the
        // message separately for each configured destination.
        let message = Text { key, args };
        channels
            .incident(
                db,
                &check.node,
                &format!("probe-{id}"),
                state == "down",
                crate::notify::ReportKind::Probe.on_host(point.at, message.clone(), host),
                Some((check.key(), serde_json::to_value(check)?)),
            )
            .await?;
        db.record_text(
            "alert",
            Some((
                &check.node,
                "observer",
                if state == "up" { "done" } else { "failed" },
            )),
            message,
        )
        .await?;
    } else {
        db.save(&check.key(), check).await?;
        if point.ok.is_none() && check.history.get(1).is_none_or(|v| v.ok.is_some()) {
            db.record_text(
                "schedule",
                Some((&check.node, "observer", "unknown")),
                Text {
                    key: "server.availability.skipped",
                    args: json!({"site":check.label(),"reason":point.alert_detail()}),
                },
            )
            .await?;
        }
    }
    Ok(())
}

async fn registered(s: &Web) -> Result<std::collections::BTreeSet<String>> {
    let mut ids = std::collections::BTreeSet::from(["local".to_owned()]);
    for device in s.node.db.list::<Value>("device:").await? {
        ids.insert(text(&device, "id")?.to_owned());
    }
    Ok(ids)
}

// Older databases may include checks for nodes that were already revoked.
// Do not confuse an offline, still trusted device with a deleted one.
async fn checks(s: &Web) -> Result<Vec<Check>> {
    let mut rows = s.node.db.list::<Check>("availability:").await?;
    if !rows.is_empty() {
        let ids = registered(s).await?;
        for c in &mut rows {
            c.check_nodes(&ids);
        }
    }
    Ok(rows)
}

pub(super) async fn schedules(s: &Web) -> Result<Vec<Value>> {
    let rows = checks(s).await?;
    Ok(rows
        .iter()
        .map(|check| {
            let interval = Text {
                key: "server.availability.schedule",
                args: json!({"minutes": check.interval}),
            };
            json!({
                "id": check.id,
                "title": check.label(),
                "targets": [check.node,check.observer],
                "action":"availability",
                "detached":check.detached(),
                "former_target":check.former_target,
                "former_observer":check.former_observer,
                "builtin":"availability",
                "paused":check.paused,
                "next":[check.next],
                "cron":interval.to_string(),
                "labels":{"cron":interval},
                "zone":"UTC",
            })
        })
        .collect())
}
pub(super) async fn kick(s: &Web) -> Result<()> {
    let mut snapshots = BTreeMap::<String, Sites>::new();
    for c in checks(s).await? {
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
            let rows = checks(s).await?;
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
                crate::language::Msg("server.automation.available")
            );
            ensure!(
                value.site.matches(&options(s, node).await?),
                crate::language::Msg("server.automation.only_published")
            );
            let _guard = s.maintenance.schedule.lock().await;
            let _devices = s.fleet.probe_membership().await;
            let active = registered(s).await?;
            ensure!(
                active.contains(&value.node) && active.contains(&value.observer),
                crate::language::Msg("server.automation.nodes_changed")
            );
            let rows = db.list::<Check>("availability:").await?;
            ensure!(
                rows.len() < 64,
                crate::language::Msg("server.automation.limit")
            );
            ensure!(
                !rows.iter().any(|r| r.node == value.node
                    && r.observer == value.observer
                    && r.site == value.site),
                crate::language::Msg("server.automation.duplicate_check")
            );
            db.save(&value.key(), &value).await?;
            db.record_text(
                "schedule",
                Some((node, "owner", "done")),
                Text {
                    key: "server.availability.saved",
                    args: json!({"site":value.label(),"observer":value.observer,"node":node}),
                },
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
        .ok_or(crate::language::Msg("server.automation.pair"))?;
    match action {
        "probe-run" => {
            drop(guard);
            run(s, id, true, &existing.observer, Sites::default()).await
        }
        "probe-pause" => {
            let _devices = s.fleet.probe_membership().await;
            existing.check_nodes(&registered(s).await?);
            ensure!(
                !existing.detached(),
                crate::language::Msg("server.automation.disconnected")
            );
            let paused = data["paused"]
                .as_bool()
                .ok_or(crate::language::Msg("server.automation.schedule_state"))?;
            if existing.paused != paused {
                existing.paused = paused;
                // Discard a sample that was started before the pause.
                existing.worker = None;
                existing.gap(
                    now(),
                    if paused {
                        Msg("server.availability.paused")
                    } else {
                        Msg("server.availability.resumed")
                    },
                );
            }
            if !existing.paused {
                existing.next = now() + 60;
            }
            db.save(&key, &existing).await?;
            Ok(existing.public(false))
        }
        "probe-delete" => {
            ensure!(
                data["confirm"] == true,
                crate::language::Msg("server.automation.delete")
            );
            db.delete(&key).await?;
            Ok(json!({"removed":true}))
        }
        _ => bail!(crate::language::Msg("server.automation.action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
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
            .context("request sent to a revoked address")?;
        assert_eq!(
            crate::problem::presentation(&revoked).unwrap().key,
            "server.automation.revoked"
        );
        assert!(revoked.to_string().contains("no longer belongs"));
        assert_eq!(probe.last_verified, 0);
        server.await??;
        Ok(())
    }

    #[tokio::test]
    async fn revoked_probe_targets_and_observers_retain_history_until_explicit_removal()
    -> Result<()> {
        for target in [true, false] {
            let (_dir, s, _listener) = super::super::jobs::guards::fixture().await?;
            let db = &s.node.db;
            let old = Uuid::new_v4().simple().to_string();
            let replacement = Uuid::new_v4().simple().to_string();
            let server = |id: &str| json!({"id":id,"name":"Edge","fingerprint":"fixture","control":true,"updates":false,"created":1});
            db.save(&format!("device:{old}"), &server(&old)).await?;
            let mut probe = Check::new(&config(), s.maintenance.boot)?;
            (probe.node, probe.observer) = if target {
                (old.clone(), "local".into())
            } else {
                ("local".into(), old.clone())
            };
            probe.history.push_back(Sample {
                at: now(),
                ok: Some(true),
                detail: "before".into(),
                ..Default::default()
            });
            probe.worker = Some(Uuid::new_v4());
            db.save(&probe.key(), &probe).await?;
            assert!(!schedules(&s).await?[0]["detached"].as_bool().unwrap());
            s.fleet.manage("revoke", json!({"id":old})).await?;
            let audit = db.events(Some("agent".into()), 1).await?;
            assert_eq!(
                audit[0]["presentation"]["key"],
                "server.node_event.agent_revoke"
            );
            assert_eq!(audit[0]["presentation"]["args"]["probes"], 1);
            let line = crate::language::Text::from_server(&audit[0]["presentation"]).unwrap();
            assert!(
                line.render(crate::language::resolve("panel", "ru"))
                    .contains("внешних проверок 1")
            );
            db.save(&format!("device:{replacement}"), &server(&replacement))
                .await?;
            let row = db.load::<Check>(&probe.key()).await?.unwrap();
            assert!(row.paused && row.detached() && row.worker.is_none());
            let details = json!({"node":probe.node,"observer":probe.observer,"id":probe.id,"paused":false,"confirm":true});
            let plan = schedules(&s).await?;
            assert_eq!(
                plan[0][if target {
                    "former_target"
                } else {
                    "former_observer"
                }],
                "Edge"
            );
            assert!(plan[0]["paused"] == true && plan[0]["detached"] == true);
            let views = call(&s, "probe-list", &details).await?;
            assert_eq!(
                views["items"][0]["history"][0]["labels"]["detail"]["args"]["text"],
                "before"
            );
            assert!(field(&views["items"][0]["history"][0], "detail").contains("before"));
            assert!(call(&s, "probe-pause", &details).await.is_err());
            assert!(call(&s, "probe-run", &details).await.is_err());
            // Rows imported from a previous release also appear as detached.
            db.save(&probe.key(), &probe).await?;
            assert_eq!(schedules(&s).await?[0]["detached"], true);
            call(&s, "probe-delete", &details).await?;
            assert!(schedules(&s).await?.is_empty());
        }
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
            notify(&db, &channels, &c, &point, edge, "hub").await?;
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
        assert_eq!(c.last_duration, 0);
        assert!(c.public(true)["last_interrupted"] == true);
        assert!(alarm.iter().any(
            |e| field(e, "message").contains("Measurements were missing")
                && e["presentation"]["key"] == "server.availability.restored_gap"
        ));
        assert!(c.public(true)["history"].is_array());
        Ok(())
    }
    #[tokio::test]
    async fn one_probe_keeps_queue_languages_across_recovery_and_viewer_changes() -> Result<()> {
        use crate::language::resolve;
        let home = tempfile::tempdir()?;
        let db = crate::store::Store::open(&home.path().join("probe.db"))?;
        let node = crate::node::Node::new(db.clone(), home.path().into(), None);
        let channels = crate::notify::Notifications::default();
        db.save("channels",&json!({"channels":{"webhook":{"enabled":true},"discord":{"enabled":true},"telegram":{"enabled":true}},
            "rules":{"app":{"routes":{"urgent":["webhook","discord","telegram"]}}}})).await?;
        let choose = async |dest: &str, tag: &str| -> Result<()> {
            let config = channels.call(&node, "channels", json!({})).await?;
            let revision = &config["channels"][dest]["language_revision"];
            channels
                .call(
                    &node,
                    "channel-set",
                    json!({"channel":dest,"config":{"language":tag,"language_revision":revision}}),
                )
                .await?;
            Ok(())
        };
        choose("webhook", "de").await?;
        choose("discord", "ru").await?;
        let mut probe = Check::new(&config(), Uuid::new_v4())?;
        probe.observer = Uuid::new_v4().to_string();
        db.save("device:app", &json!({"name":"Public edge"}))
            .await?;
        db.save(
            &format!("device:{}", probe.observer),
            &json!({"name":"Private monitor"}),
        )
        .await?;
        probe.threshold = 1;
        let point = Sample {
            ok: Some(false),
            at: now(),
            ..Sample::unknown(Msg("server.ops.no_tcp"))
        };
        let edge = probe.observe(point.clone());
        assert_eq!(edge, Some("down"));
        resolve("panel", "ru")
            .scope(notify(&db, &channels, &probe, &point, edge, "hub"))
            .await?;
        let queued = channels.call(&node, "deliveries", json!({})).await?;
        assert_eq!(queued.as_array().unwrap().len(), 3);
        for (dest, tag, prefix) in [
            ("webhook", "de", "Nicht erreichbar"),
            ("discord", "ru", "Нет доступа"),
            ("telegram", "en", "Unreachable"),
        ] {
            let packet = queued
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["channel"] == dest)
                .unwrap();
            assert_eq!(packet["language"], tag);
            assert!(field(packet, "message").starts_with(prefix));
            assert!(
                field(packet, "message").contains(
                    &Msg("server.ops.no_tcp")
                        .presentation()
                        .render(resolve(dest, tag))
                )
            );
            assert!(field(packet, "message").contains("app.example.org:443"));
            let body = field(packet, "message");
            assert!(body.contains("Public edge") && !body.contains("Private monitor"));
            assert!(!body.contains(&probe.observer) && !body.contains("hub"));
        }
        let audit = db.events(Some("alert".into()), 1).await?.remove(0);
        assert_eq!(audit["presentation"]["args"]["observer"], probe.observer);
        assert_eq!(audit["presentation"]["args"]["node"], "app");
        let durable = db.load::<Value>(&probe.key()).await?.unwrap();
        for tag in ["de", "en", "ru"] {
            let locale = resolve("panel", tag);
            let report = locale.scope(async { probe.public(true) }).await;
            assert_eq!(
                report["last"]["detail"],
                Msg("server.ops.no_tcp").presentation().render(locale)
            );
            assert_eq!(report["history"][0], report["last"]);
            assert_eq!(report["state"], "down");
            assert_eq!(report["next"], probe.next);
            assert_eq!(report["last"]["at"], point.at);
            assert_eq!(db.load::<Value>(&probe.key()).await?.unwrap(), durable);
        }
        choose("webhook", "en").await?;
        assert_eq!(channels.call(&node, "deliveries", json!({})).await?, queued);
        let mut resumed: Check = serde_json::from_value(durable)?;
        let good = Sample {
            at: point.at + 30,
            ok: Some(true),
            ..Sample::unknown(Msg("server.ops.port_open"))
        };
        let edge = resumed.observe(good.clone());
        assert_eq!(edge, Some("up"));
        notify(&db, &channels, &resumed, &good, edge, "hub").await?;
        let after = channels.call(&node, "deliveries", json!({})).await?;
        let rows = after.as_array().unwrap();
        assert_eq!(rows.len(), 6);
        for original in queued.as_array().unwrap() {
            assert!(rows.contains(original));
        }
        let current = rows
            .iter()
            .find(|r| r["channel"] == "webhook" && r["state"] == "deferred")
            .unwrap();
        assert_eq!(current["language"], "en");
        assert!(field(current, "message").contains("Downtime · 30 s"));
        assert!(field(current, "message").contains("Server  Public edge"));
        assert!(!field(current, "message").contains(&probe.observer));
        assert_eq!(resumed.last_duration, 30);
        Ok(())
    }

    #[test]
    fn offline_day_breaks_a_streak_even_before_the_next_observation() -> Result<()> {
        let mut c = Check::new(&config(), Uuid::new_v4())?;
        let point = |at, ok| Sample {
            at,
            ok: Some(ok),
            ..Default::default()
        };
        let t = now();
        assert_eq!(c.observe(point(t - 86400, false)), None);
        assert_eq!(c.public(false)["failures"], 0);
        assert_eq!(c.observe(point(t, false)), None);
        assert_eq!(c.failures, 1);
        assert!(c.history[1].ok.is_none());
        assert_eq!(c.observe(point(t + 300, false)), Some("down"));
        assert_eq!(c.down_since, Some(t));
        assert_eq!(c.observe(point(t + 86400, true)), Some("up"));
        assert!(c.public(false)["last_interrupted"] == true);
        assert_eq!(c.last_duration, 0);
        assert_eq!(c.observe(point(t + 86700, false)), None);
        assert_eq!(c.observe(point(t + 87000, false)), Some("down"));
        assert_eq!(c.observe(point(t + 87300, true)), Some("up"));
        assert_eq!(c.last_duration, 600);
        assert!(c.observe(point(t + 87600, false)).is_none());
        c.gap(t + 87610, Msg("server.availability.paused"));
        assert!(c.observe(point(t + 87620, false)).is_none());
        assert_eq!(c.failures, 1);
        assert!(c.public(false)["last_interrupted"] == false);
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
