//! Schedules are persisted on the hub. Reserve an occurrence before dispatch,
//! including the next three timestamps, so reconnects cannot replay a slot.
use super::*;
use crate::{schedule::Schedule, trace::Trace};

use crate::language::{Msg, Text};
use crate::problem::{BackupStop, NoReply};
use BackupStop::{
    Paused as PAUSED, Replaced as REPLACED, ReviewRequired as UNREVIEWED,
    WindowClosed as WINDOW_END,
};

// Only constructed after validating the archive receipt. Even an unknown
// verification outcome must not suggest recapturing a running application.
#[derive(Debug)]
struct SavedSnapshot(String);

impl SavedSnapshot {
    fn message(&self) -> Text {
        Text {
            key: "server.schedule.saved",
            args: json!({"snapshot":self.0}),
        }
    }
}
impl std::fmt::Display for SavedSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message().fmt(f)
    }
}

fn display_result(row: &mut Value) {
    if let Some(message) = Text::from_server(&row["presentation"]).or_else(|| {
        row["message"]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(Text::original)
    }) {
        row["message"] = json!(message.to_string());
        row["presentation"] = json!(message);
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
struct Job {
    id: String,
    revision: u64,
    title: String,
    // Derived only from the internal profile call or its matching sidecar.
    // The strict job input and persisted job schema stay unchanged.
    #[serde(skip)]
    profile_title: bool,
    action: String,
    targets: Vec<String>,
    cron: String,
    zone: String,
    notify: bool,
    paused: bool,
    source: String,
    instance: String,
    verify: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<crate::backups::Approval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window_minutes: Option<u16>,
    next: Vec<i64>,
    last_slot: i64,
    running: Option<Uuid>,
    boot: Option<Uuid>,
    last: Value,
    skipped: u32,
}

enum JobWrite {
    Progress,
    Settings(Text),
    Delete,
}

pub(super) fn profile_title(instance: &str) -> Text {
    Text {
        key: "server.profile.backup",
        args: json!({"id":instance}),
    }
}

impl Job {
    fn marker(&self) -> Value {
        json!([
            self.id,
            self.revision,
            self.title,
            self.instance,
            self.targets
        ])
    }

    // Read the two records together. An old controller may have renamed or
    // replaced this job, so a stale marker must leave the saved title alone.
    async fn read(db: &Store, id: Option<Uuid>) -> Result<Vec<Self>> {
        let pattern = id.map_or_else(|| "job:*".into(), |id| format!("job:{id}"));
        db.run(move |db| {
            let mut query = db.prepare(
                "SELECT j.v, t.v FROM kv j
                 LEFT JOIN kv t ON t.k='job-title:' || substr(j.k,5)
                 WHERE j.k GLOB ?1 ORDER BY j.k",
            )?;
            let rows = query.query_map([pattern], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            rows.map(|row| {
                let (raw, marker) = row?;
                let mut job: Self = serde_json::from_str(&raw)?;
                job.profile_title = job.action == "backup"
                    && marker
                        .as_deref()
                        .and_then(|v| serde_json::from_str::<Value>(v).ok())
                        .is_some_and(|v| v == job.marker());
                Ok(job)
            })
            .collect()
        })
        .await
    }

    async fn load(db: &Store, id: Uuid) -> Result<Self> {
        Self::read(db, Some(id))
            .await?
            .pop()
            .ok_or_else(|| Msg("server.job.missing").into())
    }

    fn caption(&self, user: &'static str, generated: &'static str, mut args: Value) -> Text {
        let key = if self.profile_title {
            args["title"] = json!(profile_title(&self.instance));
            generated
        } else {
            args["title"] = json!(self.title);
            user
        };
        Text { key, args }
    }

    fn check_revision(&self, revision: &Value) -> Result<()> {
        ensure!(
            revision.as_u64() == Some(self.revision),
            Msg("server.job.revision")
        );
        Ok(())
    }
    fn clean(&mut self, boot: Uuid) {
        if self.running.is_some() && self.boot != Some(boot) {
            self.running = None;
            let text = Msg("server.schedule.restart");
            self.last = json!({"state":"unknown","message":text.english(),"presentation":text.presentation()});
        }
    }
    fn claim(&mut self, at: i64, manual: bool, boot: Uuid) -> Result<Option<Uuid>> {
        self.clean(boot);
        let due = self.next.first().copied().unwrap_or(i64::MAX);
        if !manual && (self.paused || due > at || self.last_slot >= at / 60) {
            return Ok(None);
        }
        if !manual {
            self.next = Schedule::parse(&self.cron, &self.zone)?.next(at)?;
            self.last_slot = at / 60;
        }
        if self.running.is_some() {
            if manual {
                bail!(Msg("server.job.running"))
            }
            self.skipped = self.skipped.saturating_add(1);
            return Ok(None);
        }
        let id = Uuid::new_v4();
        self.running = Some(id);
        self.boot = Some(boot);
        Ok(Some(id))
    }
    fn deadline(&self, at: i64, manual: bool) -> Option<i64> {
        if self.action != "backup" {
            return None;
        }
        let due = if manual { at } else { *self.next.first()? };
        Some(due.saturating_add(i64::from(self.window_minutes.unwrap_or(5).clamp(1, 60)) * 60 - 1))
    }

    fn key(&self) -> String {
        format!("job:{}", self.id)
    }
    // Instance removal also edits jobs. Its transaction cannot take the hub
    // scheduler lock while the hub is waiting for a node or an approval.
    async fn save(&self, db: &Store, expected: Option<u64>) -> Result<()> {
        self.persist(db, expected, JobWrite::Progress).await
    }

    async fn persist(&self, db: &Store, expected: Option<u64>, change: JobWrite) -> Result<()> {
        let key = self.key();
        let delete = matches!(change, JobWrite::Delete);
        let message = match change {
            JobWrite::Progress => None,
            JobWrite::Settings(message) => Some(message),
            JobWrite::Delete => Some(self.caption(
                "server.scheduled_run.removed",
                "server.profile_job.removed",
                json!({}),
            )),
        };
        let event = message.map(|msg| Store::text_writer("schedule", None, msg, Value::Null));
        let job = self.clone();
        db.run(move |db| {
            let tx = db.transaction()?;
            let current = crate::store::get::<Job>(&tx, &key)?;
            ensure!(
                current.as_ref().map(|j| j.revision) == expected,
                Msg("server.job.changed")
            );
            // A new local schedule was not in the database yet if deletion
            // finished between the backup review and this transaction.
            if job.action == "backup"
                && expected.is_none()
                && job.targets.first().is_some_and(|id| id == "local")
                && let Some(approval) = &job.backup
            {
                let id = format!("instance:{}", job.instance);
                let item = crate::store::get::<crate::deploy::Deployment>(&tx, &id)?
                    .ok_or_else(crate::backups::reconfirm)?;
                ensure!(
                    item.runtime.lineage() == approval.lineage,
                    crate::backups::reconfirm()
                );
            }
            if delete {
                tx.execute("DELETE FROM kv WHERE k=?1", [key])?;
            } else {
                crate::store::put(&tx, &key, &job)?;
            }
            if let Some(append) = event {
                let marker = format!("job-title:{}", job.id);
                if job.profile_title && !delete {
                    crate::store::put(&tx, &marker, &job.marker())?;
                } else {
                    tx.execute("DELETE FROM kv WHERE k=?1", [marker])?;
                }
                append(&tx)?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }
}

fn schedule(cron: &str, zone: &str) -> Result<Vec<i64>> {
    Schedule::parse(cron, zone)?.next(now())
}

async fn validate(s: &Web, job: &Job) -> Result<()> {
    ensure!(
        matches!(
            job.action.as_str(),
            "updates" | "inventory" | "cleanup" | "summary" | "catalog" | "backup" | "disks"
        ),
        Msg("server.job.builtin")
    );
    ensure!(
        matches!(job.source.as_str(), "" | "apps" | "all" | "packages"),
        Msg("server.job.source")
    );
    ensure!(
        !job.title.trim().is_empty()
            && job.title.len() <= 160
            && !job.title.chars().any(|c| c.is_control()),
        Msg("server.job.name")
    );
    ensure!(
        !job.targets.is_empty()
            && job.targets.len() <= 16
            && job.targets.iter().collect::<BTreeSet<_>>().len() == job.targets.len(),
        Msg("server.job.servers")
    );
    if job.action == "backup" {
        ensure!(
            job.window_minutes.is_none_or(|v| (1..=60).contains(&v)),
            Msg("server.job.minutes")
        );
        ensure!(
            job.targets.len() == 1
                && job
                    .instance
                    .split_once(':')
                    .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
            Msg("server.job.instance")
        );
    } else {
        ensure!(
            job.instance.is_empty()
                && !job.verify
                && job.window_minutes.is_none()
                && job.backup.is_none(),
            Msg("server.job.only_backup")
        );
    }
    ensure!(
        job.action == "updates" || job.source.is_empty(),
        Msg("server.job.source_only")
    );
    let nodes = s.fleet.nodes(&s.node).await?;
    let list = nodes.as_array().ok_or(Msg("server.job.none"))?;
    for id in &job.targets {
        let server = list
            .iter()
            .find(|r| r["id"] == *id)
            .ok_or(Msg("server.job.disconnected"))?;
        ensure!(
            server["control"] == true || job.action == "summary",
            Msg("server.agent.observe")
        );
    }
    Ok(())
}

async fn review_backup(s: &Web, job: &Job) -> Result<()> {
    let expected = job.backup.as_ref().ok_or(UNREVIEWED)?;
    let node = &job.targets[0];
    let status = command(
        s,
        node,
        "backup-status",
        json!({"id":job.instance,"limit":1}),
    )
    .await?;
    let projects = command(s, node, "projects", json!({})).await?;
    let selected = projects
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|app| app["id"] == job.instance && app["method"] == "compose")
        })
        .ok_or(Msg("server.job.unavailable"))?;
    let actual = crate::backups::Approval::from_status(&status, &selected["runtime"])?;
    ensure!(actual == *expected, crate::backups::reconfirm());
    Ok(())
}

pub(super) async fn manage(s: &Web, action: &str, data: Value) -> Result<Value> {
    manage_job(s, action, data, false).await
}

// Only the profile workflow can originate an automatic title. Requests
// from the panel, HTTP or MCP always enter through manage().
pub(super) async fn schedule_profile_backup(s: &Web, data: Value) -> Result<()> {
    manage_job(s, "job-save", data, true).await?;
    Ok(())
}

async fn manage_job(s: &Web, action: &str, data: Value, generated: bool) -> Result<Value> {
    let db = &s.node.db;
    if action == "job-preview" {
        return Ok(json!({"next":schedule(text(&data,"cron")?,text(&data,"zone")?)?}));
    }
    if action == "jobs" {
        let mut jobs = Job::read(db, None).await?;
        let mut titles = json!({});
        for j in &mut jobs {
            if j.profile_title {
                let title = profile_title(&j.instance);
                titles[&j.id] = json!({"title":title.to_string(),"presentation":title});
            }
            j.clean(s.maintenance.boot);
            display_result(&mut j.last);
            for row in j
                .last
                .get_mut("targets")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                display_result(row);
            }
        }
        jobs.sort_by_key(|j| (j.paused, j.next.first().copied()));
        let mut builtin = s.notify.daily_schedules(db).await?;
        builtin.extend(super::availability::schedules(s).await?);
        builtin.extend(super::automation::schedules(s).await?);
        let checks = db.load::<bool>("check-updates").await?.unwrap_or(true);
        let last = db
            .load::<i64>("last-update-check")
            .await?
            .unwrap_or_default();
        let panel_name = Msg("server.scheduled_run.panel");
        let daily = Msg("server.scheduled_run.daily");
        builtin.push(json!({"id":"panel","title":panel_name,"targets":["local"],"action":"panel","builtin":"updates","paused":!checks,"next":[last+86400],"cron":daily,"labels":{"title":panel_name.presentation(),"cron":daily.presentation()}}));
        if let Some(policy) = db.load::<Value>("cleanup").await?
            && matches!(field(&policy, "mode"), "report" | "auto")
        {
            let day = policy["weekday"].as_u64().unwrap_or(0);
            let d = if day == 0 {
                "*".into()
            } else {
                day.to_string()
            };
            let cron = format!("{} {} * * {}", policy["minute"], policy["hour"], d);
            let title = Msg(if policy["mode"] == "auto" {
                "server.scheduled_run.auto"
            } else {
                "server.scheduled_run.report"
            });
            builtin.push(json!({"id":"cleanup","title":title,"labels":{"title":title.presentation()},"targets":["local"],"action":"cleanup","builtin":"cleanup","next":schedule(&cron,"Europe/Moscow")?,"cron":cron,"zone":"Europe/Moscow"}));
        }
        for item in &mut builtin {
            if item["action"] == "summary" {
                item["next"] = json!(schedule(field(item, "cron"), field(item, "zone"))?);
            }
        }
        let mut events = json!(db.events(Some("schedule".into()), 70).await?);
        crate::store::present("events", &mut events);
        return Ok(json!({"jobs":jobs,"job_titles":titles,"builtin":builtin,"events":events}));
    }
    if action == "job-run" {
        return start(s, text(&data, "id")?, now(), true, data.get("revision")).await;
    }
    let draft = if action == "job-save" {
        let j: Job = serde_json::from_value(data["job"].clone())
            .map_err(|e| Msg("server.job.fields").because(e))?;
        ensure!(
            !generated
                || (j.id.is_empty()
                    && j.action == "backup"
                    && j.title == profile_title(&j.instance).english()),
            Msg("server.job.fields")
        );
        validate(s, &j).await?;
        if j.action == "backup" {
            review_backup(s, &j).await?;
        }
        Some(j)
    } else {
        None
    };
    let _hold = s.maintenance.schedule.lock().await;
    if let Some(mut j) = draft {
        j.next = schedule(&j.cron, &j.zone)?;
        let all = Job::read(db, None).await?;
        ensure!(all.len() < 128 || !j.id.is_empty(), Msg("server.job.limit"));
        if j.action == "summary" {
            let builtins = s.notify.daily_schedules(db).await?;
            ensure!(
                !builtins
                    .iter()
                    .any(|v| j.targets.iter().any(|id| v["targets"][0] == *id)),
                Msg("server.job.disable_daily")
            );
        }
        if j.action == "cleanup"
            && j.targets.iter().any(|id| id == "local")
            && db
                .load::<Value>("cleanup")
                .await?
                .is_some_and(|p| p["mode"] == "report")
        {
            bail!(Msg("server.job.disk_report"))
        }
        for other in all.iter().filter(|o| o.id != j.id) {
            ensure!(
                other.action != j.action
                    || other.source != j.source
                    || other.instance != j.instance
                    || !j.targets.iter().any(|id| other.targets.contains(id)),
                Msg("server.job.exists")
            );
        }
        let mut prior = if j.id.is_empty() {
            Job::default()
        } else {
            all.into_iter()
                .find(|o| o.id == j.id)
                .ok_or(Msg("server.job.deleted"))?
        };
        prior.clean(s.maintenance.boot);
        j.profile_title = generated
            || (prior.profile_title
                && data["title_edited"] != true
                && prior.title == j.title
                && prior.instance == j.instance
                && prior.targets == j.targets);
        if !prior.id.is_empty() {
            prior.check_revision(&data["job"]["revision"])?;
            // Pausing and resuming require a separate explicit decision.
            j.paused = prior.paused;
            if j.cron == prior.cron && j.zone == prior.zone && !prior.next.is_empty() {
                j.next = prior.next;
            }
        }
        j.revision = prior
            .revision
            .checked_add(1)
            .ok_or(Msg("server.job.overflow"))?;
        ensure!(
            prior.id.is_empty() || ((prior.action == "backup") == (j.action == "backup")),
            Msg("server.job.separate")
        );
        ensure!(prior.running.is_none(), Msg("server.job.wait"));
        if j.id.is_empty() {
            j.id = Uuid::new_v4().to_string()
        }
        j.boot = None;
        j.running = None;
        j.skipped = prior.skipped;
        j.last = prior.last;
        j.last_slot = prior.last_slot;
        j.persist(
            db,
            (!prior.id.is_empty()).then_some(prior.revision),
            JobWrite::Settings(j.caption(
                "server.scheduled_run.saved",
                "server.profile_job.saved",
                json!({}),
            )),
        )
        .await?;
        return Ok(json!(j));
    }
    let id = Uuid::parse_str(text(&data, "id")?)?;
    let mut job = Job::load(db, id).await?;
    job.clean(s.maintenance.boot);
    if let Some(revision) = data.get("revision") {
        job.check_revision(revision)?;
    }
    let revision = job.revision;
    let change = match action {
        "job-pause" => {
            let paused = data["paused"].as_bool().ok_or(Msg("server.job.state"))?;
            ensure!(
                paused || job.action != "backup" || job.backup.as_ref().is_some_and(|b| b.scoped()),
                UNREVIEWED
            );
            if job.paused != paused {
                job.paused = paused;
                job.revision = job
                    .revision
                    .checked_add(1)
                    .ok_or(Msg("server.job.overflow"))?;
                if !job.paused {
                    job.next = schedule(&job.cron, &job.zone)?;
                }
            }
            JobWrite::Settings(if paused {
                job.caption(
                    "server.scheduled_run.paused",
                    "server.profile_job.paused",
                    json!({}),
                )
            } else {
                job.caption(
                    "server.scheduled_run.enabled",
                    "server.profile_job.enabled",
                    json!({}),
                )
            })
        }
        "job-delete" => {
            ensure!(job.running.is_none(), Msg("server.job.wait"));
            JobWrite::Delete
        }
        _ => bail!(Msg("server.job.unknown_action")),
    };
    job.persist(db, Some(revision), change).await?;
    Ok(json!({"ok":true}))
}

#[derive(Debug)]
struct SkippedScan(Msg);
impl std::fmt::Display for SkippedScan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for SkippedScan {}

async fn scheduled_scan(
    s: &Web,
    j: &Job,
    id: &str,
    source: &str,
    deadline: tokio::time::Instant,
) -> Result<Value> {
    use tokio::time::{Instant, sleep_until, timeout_at};
    const BUSY: SkippedScan = SkippedScan(Msg("server.schedule.scan_busy"));
    // At most one occurrence per saved job can wait on this node. Manual
    // scans keep the immediate busy response and other nodes remain independent.
    let _hold = timeout_at(deadline, scan_slot(s, id).await.acquire_owned())
        .await
        .context(BUSY)??;
    let checks = if id == "local" {
        Some(
            timeout_at(deadline, s.node.checks.acquire())
                .await
                .context(BUSY)??,
        )
    } else {
        None
    };
    let mut pause = Duration::from_millis(250);
    let (node, snapshot) = loop {
        ensure!(Instant::now() < deadline, BUSY);
        let node = scan_target(s, id, source).await?;
        let latest = s.node.db.load::<Job>(&j.key()).await?;
        ensure!(
            latest.is_some_and(|job| !job.paused
                && job.running == j.running
                && job.revision == j.revision
                && job.boot == Some(s.maintenance.boot)
                && job.targets.iter().any(|target| target == id)),
            SkippedScan(Msg("server.schedule.scan_changed"))
        );
        ensure!(Instant::now() < deadline, BUSY);
        if checks.is_some() {
            break (node, crate::software::collect(&s.node).await?);
        }
        // Older agents return a bare scan. Never repeat an error or an
        // unconfirmed response, only a refusal before the agent started.
        let mut reply = command(s, id, "software-snapshot", json!({"defer_if_busy":true})).await?;
        if reply != json!({"deferred":"checks"}) {
            let snapshot = reply.get_mut("snapshot").map(Value::take).unwrap_or(reply);
            break (node, snapshot);
        }
        sleep_until(deadline.min(Instant::now() + pause)).await;
        pause = (pause * 2).min(Duration::from_secs(5));
    };
    drop(checks);
    scan_reserved(s, &node, source, j.notify, snapshot).await
}

async fn one(
    s: &Web,
    j: &Job,
    id: &str,
    minute: i64,
    deadline: Option<i64>,
    scheduled: bool,
) -> Result<Text> {
    ensure!(deadline.is_none_or(|end| now() <= end), WINDOW_END);
    let node = target(s, id).await?;
    ensure!(node["online"] == true, Msg("server.job.offline"));
    ensure!(
        node["control"] == true || j.action == "summary",
        Msg("server.agent.observe")
    );
    match j.action.as_str() {
        "backup" => {
            let approved = j.backup.as_ref().filter(|b| b.scoped()).ok_or(UNREVIEWED)?;
            let end = deadline.ok_or(Msg("server.job.window"))?;
            ensure!(now() <= end, WINDOW_END);
            let queue = {
                let mut queues = s.maintenance.backup_queues.lock().await;
                queues.retain(|_, q| Arc::strong_count(q) > 1);
                queues.entry(id.into()).or_default().clone()
            };
            let wait = Duration::from_secs((end - now() + 1).max(0) as u64);
            let _slot = tokio::time::timeout(wait, queue.lock_owned())
                .await
                .map_err(|_| WINDOW_END)?;
            ensure!(now() <= end, WINDOW_END);
            let check_slot = async || {
                let latest = s
                    .node
                    .db
                    .load::<Job>(&j.key())
                    .await?
                    .ok_or(Msg("server.job.missing"))?;
                ensure!(
                    latest.running == j.running && (!latest.paused || j.paused),
                    PAUSED
                );
                ensure!(latest.backup == j.backup, UNREVIEWED);
                ensure!(now() <= end, WINDOW_END);
                Ok::<_, anyhow::Error>(())
            };
            // Even listing projects may contact the executor to reconcile
            // a previous restart. A paused queue entry must not get that far.
            check_slot().await?;
            if id != "local" {
                let status = command(s, id, "backup-status", json!({"id":j.instance})).await?;
                ensure!(status["backup_window"] == true, Msg("server.job.upgrade"));
                ensure!(
                    status["data_verification"] == true && status["backup_protocol"] == 2,
                    crate::backups::UPGRADE
                );
                ensure!(
                    status["destination"] == approved.destination,
                    crate::backups::reconfirm()
                );
            }
            let projects = command(s, id, "projects", json!({})).await?;
            let current = projects
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .find(|r| r["id"] == j.instance && r["method"] == "compose")
                })
                .ok_or(REPLACED)?;
            ensure!(current["runtime"]["lineage"] == approved.lineage, REPLACED);
            ensure!(
                current["runtime"]["unknown"] != true
                    && current["runtime"]["running"] == approved.running,
                crate::backups::reconfirm()
            );
            let mut retry_secs = 2u64;
            let saved = loop {
                // Keep the final check after discovery and before every retry.
                check_slot().await?;
                let result=command(s,id,"backup-create",json!({
                    "id":j.instance,"release":current["runtime"]["release"],"confirm":true,"start_before":end,
                    "destination":approved.destination,"running":approved.running,"lineage":approved.lineage
                })).await;
                match result {
                    Ok(saved) => break saved,
                    // Only failures before admission or before the deployment
                    // lock was obtained can be retried under a new request ID.
                    Err(e) if crate::problem::Busy::refused(&e) => {
                        let remaining = (end - now() + 1).max(0) as u64;
                        tokio::time::sleep(Duration::from_secs(retry_secs.min(remaining))).await;
                        retry_secs = (retry_secs * 2).min(30);
                    }
                    Err(e) => return Err(e),
                }
            };
            let missing_index = saved["index_pending"] == true;
            let hash = field(&saved, "snapshot");
            ensure!(
                crate::backups::confirms_archive(&saved, &j.instance),
                crate::broker::MissingMutationReply
            );
            let (message, pending) = if j.verify {
                let checked = command(
                    s,
                    id,
                    "backup-verify",
                    json!({"id":j.instance,"snapshot":saved["snapshot"],"confirm":true,"destination":approved.destination}),
                )
                .await
                .and_then(|checked| {
                    ensure!(
                        crate::backups::confirms_restore(&checked, &j.instance, hash, saved["created"].as_i64()),
                        crate::broker::MissingMutationReply
                    );
                    Ok(checked)
                })
                .with_context(|| SavedSnapshot(hash.to_owned()))?;
                (
                    "server.scheduled_run.verified",
                    checked["item"]["retention_pending"] == true,
                )
            } else {
                (
                    "server.scheduled_run.captured",
                    saved["retention_pending"] == true,
                )
            };
            if !j.verify && missing_index {
                return Ok(Text {
                    key: "server.scheduled_run.waiting",
                    args: json!({"instance":j.instance,"hash":hash}),
                });
            }
            let message = Text {
                key: message,
                args: json!({"instance":j.instance}),
            };
            if pending {
                Ok(Text {
                    key: "server.scheduled_run.prune",
                    args: json!({"message":message}),
                })
            } else {
                Ok(message)
            }
        }
        "catalog" => {
            let result = super::check_catalog(s, id, j.notify).await?;
            Ok(Text {
                key: "server.scheduled_run.catalog",
                args: json!({"name":field(&result,"label"),"count":result["changes"].as_array().map_or(0,Vec::len)}),
            })
        }
        "inventory" | "updates" => {
            let src = if j.action == "inventory" {
                "inventory"
            } else if j.source.is_empty() {
                "all"
            } else {
                &j.source
            };
            let v = if scheduled {
                let until = tokio::time::Instant::now() + Duration::from_secs(300);
                scheduled_scan(s, j, id, src, until).await?
            } else {
                scan(s, id, src, j.notify).await?
            };
            Ok(Text {
                key: "server.scheduled_run.inventory",
                args: json!({"count":v["count"]}),
            })
        }
        "summary" => {
            let delivery = s
                .notify
                .summary_now(&s.node.db, id, &node, minute, j.notify)
                .await?;
            Ok(delivery.annotate(Msg("server.scheduled_run.summary").into()))
        }
        "disks" => {
            let v = command(s, id, "disk-scan", json!({})).await?;
            let closest = v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["trend"]["days_left"].as_u64())
                .min();
            let mut message = Text {
                key: "server.scheduled_run.disks",
                args: json!({"checked":v["visited"],"total":v["total"]}),
            };
            if let Some(days) = closest {
                let soon = Text {
                    key: "server.scheduled_run.soon",
                    args: json!({"days":days}),
                };
                message = Text {
                    key: "server.detail.pair",
                    args: json!({"first":message,"second":soon}),
                };
            }
            if v["warnings"].as_array().is_some_and(|v| !v.is_empty()) {
                message = Text {
                    key: "server.detail.pair",
                    args: json!({"first":message,"second":Msg("server.scheduled_run.partial").presentation()}),
                };
            }
            if j.notify {
                let delivery = s
                    .notify
                    .scheduled(
                        &s.node.db,
                        id,
                        "summary",
                        format!("disks:{id}"),
                        json!(minute),
                        crate::notify::ReportKind::Disks.task(&s.node, vec![message.clone()]),
                    )
                    .await?;
                message = delivery.annotate(message);
            }
            Ok(message)
        }
        "cleanup" => {
            let v = command(s, id, "cleanup-preview", json!({})).await?;
            let mut result = Text {
                key: "server.scheduled_run.cleanup",
                args: json!({"count":v["count"],"bytes":v["bytes"]}),
            };
            for (field, key) in [
                ("journal", "server.scheduled_run.journal"),
                ("incomplete", "server.scheduled_run.incomplete"),
            ] {
                if v[field] == true {
                    result = Text {
                        key: "server.detail.also",
                        args: json!({"first":result,"second":Msg(key).presentation()}),
                    };
                }
            }
            if j.notify {
                let delivery = s
                    .notify
                    .scheduled(
                        &s.node.db,
                        id,
                        "summary",
                        format!("report:{id}"),
                        json!(minute),
                        crate::notify::ReportKind::Cleanup.task(&s.node, vec![result.clone()]),
                    )
                    .await?;
                result = delivery.annotate(result);
            }
            Ok(result)
        }
        _ => bail!(Msg("server.job.unknown_action")),
    }
}

async fn finalize(s: &Web, j: &Job, run: Uuid, last: Value, suspend: bool) {
    // No operation is dispatched here. Only the terminal transition is
    // retried. Release the scheduler mutex before waiting on a failed DB.
    let mut pause = Duration::from_millis(100);
    loop {
        let key = j.key();
        let state = last.clone();
        let saved = {
            let _hold = s.maintenance.schedule.lock().await;
            s.node
                .db
                .finish_write(move |db| {
                    let tx = db.transaction()?;
                    if let Some(mut current) = crate::store::get::<Job>(&tx, &key)?
                        && current.running == Some(run)
                    {
                        current.running = None;
                        if current.action == "backup"
                            && suspend
                            && (!current.paused || current.backup.is_some())
                        {
                            current.paused = true;
                            current.backup = None;
                            current.revision = current.revision.saturating_add(1);
                        }
                        if state["state"] == "skipped" {
                            current.skipped = current.skipped.saturating_add(1);
                        }
                        current.last = state;
                        crate::store::put(&tx, &key, &current)?;
                    }
                    tx.commit()?;
                    Ok(())
                })
                .await
        };
        if saved.is_ok() {
            return;
        }
        if pause == Duration::from_millis(100) {
            eprintln!("Arivo: retrying result storage for job {}", j.id);
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(15));
    }
}

async fn finish(
    s: &Web,
    j: &Job,
    run: Uuid,
    at: i64,
    manual_actor: Option<&str>,
    deadline: Option<i64>,
) {
    let actor = manual_actor.unwrap_or("scheduler");
    let mut rows = Vec::new();
    let mut state = "done";
    let mut suspend = false;
    for id in &j.targets {
        let result = one(s, j, id, at / 60, deadline, manual_actor.is_none()).await;
        let mut row = json!({"node":id,"success":result.is_ok()});
        let presentation;
        let message = match result {
            Ok(message) => {
                let canonical = message.english();
                presentation = Some(message);
                canonical
            }
            Err(error) => {
                let gate = error.downcast_ref::<BackupStop>().copied();
                let scan = error.downcast_ref::<SkippedScan>();
                let saved = error.downcast_ref::<SavedSnapshot>();
                let uncertain = error.is::<crate::broker::MissingMutationReply>()
                    || error.is::<NoReply>()
                    || error.is::<std::io::Error>()
                    || error.is::<rusqlite::Error>()
                    || error.is::<serde_json::Error>();
                let backup = j.action == "backup";
                suspend |= backup && matches!(gate, Some(REPLACED | UNREVIEWED));
                state = if scan.is_some() && state != "failed"
                    || backup && matches!(gate, Some(WINDOW_END | PAUSED))
                {
                    "skipped"
                } else if backup && uncertain {
                    "unknown"
                } else {
                    "failed"
                };
                presentation = if let Some(saved) = saved {
                    Some(saved.message())
                } else if state == "unknown" {
                    Some(Msg("server.schedule.unknown").presentation())
                } else if let Some(scan) = scan {
                    Some(scan.0.presentation())
                } else {
                    crate::problem::presentation(&error)
                };
                presentation
                    .as_ref()
                    .map(Text::english)
                    .unwrap_or_else(|| error.to_string().chars().take(240).collect())
            }
        };
        row["message"] = json!(message);
        if let Some(text) = presentation {
            row["presentation"] = json!(text);
        }
        rows.push(row);
    }
    let last =
        json!({"at":at,"actor":actor,"state":state,"duration":(now()-at).max(0),"targets":rows});
    finalize(s, j, run, last, suspend).await;
    // Audit and delivery failures must not keep an already completed job
    // running, or cause a second mutation.
    for row in rows {
        let id = field(&row, "node");
        let msg = Text::from_server(&row["presentation"])
            .unwrap_or_else(|| Text::original(field(&row, "message")));
        let ok = row["success"] == true;
        let outcome = if ok { "done" } else { state };
        let _ = s
            .node
            .db
            .record_text(
                "schedule",
                Some((
                    id,
                    if manual_actor.is_none() {
                        "scheduler"
                    } else {
                        "user"
                    },
                    outcome,
                )),
                j.caption(
                    "server.scheduled_run.audit",
                    "server.profile_job.audit",
                    json!({
                        "node":id,
                        "actor":manual_actor.map_or_else(||Msg("server.scheduled_run.scheduler").presentation(),Text::literal),
                        "message":msg
                    }),
                ),
            )
            .await;
        if !ok && j.notify && j.action == "backup" {
            let key = match state {
                "skipped" => "server.scheduled_run.skipped",
                "unknown" => "server.scheduled_run.unknown",
                _ => "server.scheduled_run.failed",
            };
            let warning = Text {
                key,
                args: json!({"instance":j.instance,"node":id,"message":msg}),
            };
            if let Err(e) = s
                .notify
                .scheduled(
                    &s.node.db,
                    id,
                    "urgent",
                    format!("backup-failed:{}", j.id),
                    json!(run),
                    crate::notify::ReportKind::Backup.task(&s.node, vec![warning]),
                )
                .await
            {
                let _ = s
                    .node
                    .db
                    .record_text(
                        "error",
                        None,
                        Text {
                            key: "server.scheduled_run.warning",
                            args: json!({"message":crate::problem::short_detail(&e,240)}),
                        },
                    )
                    .await;
            }
        }
    }
}

async fn notify_skipped(s: &Web, job: &Job, slot: Option<i64>, reason: &Text) -> Result<()> {
    if job.action == "backup"
        && job.notify
        && let (Some(slot), Some(node)) = (slot, job.targets.first())
    {
        s.notify
            .scheduled(
                &s.node.db,
                node,
                "urgent",
                format!("backup-skipped:{}", job.id),
                json!(slot),
                crate::notify::ReportKind::Backup.task(
                    &s.node,
                    vec![Text {
                        key: "server.scheduled_run.skipped",
                        args: json!({"instance":job.instance,"node":node,"message":reason}),
                    }],
                ),
            )
            .await?;
    }
    Ok(())
}

async fn start(
    s: &Web,
    id: &str,
    at: i64,
    manual: bool,
    revision: Option<&Value>,
) -> Result<Value> {
    let id = Uuid::parse_str(id)?;
    let _hold = s.maintenance.schedule.lock().await;
    let mut job = Job::load(&s.node.db, id).await?;
    if let Some(revision) = revision {
        job.check_revision(revision)?;
    }
    ensure!(
        !manual || job.action != "backup" || job.backup.as_ref().is_some_and(|b| b.scoped()),
        UNREVIEWED
    );
    let old = job.skipped;
    let first_slot = job.next.first().copied();
    let mut missed = 0;
    if job.action == "backup"
        && !manual
        && !job.paused
        && job.last_slot < at / 60
        && let Some(&first) = job.next.first()
        && first < at
        && job.next.get(1).is_none_or(|&second| second <= at)
    {
        let (due, count) = Schedule::parse(&job.cron, &job.zone)?.latest_due(first, at)?;
        job.next[0] = due;
        missed = count;
        job.skipped = job.skipped.saturating_add(count);
    }
    let deadline = job.deadline(at, manual);
    let Some(run) = job.claim(at, manual, s.maintenance.boot)? else {
        if old != job.skipped {
            let reason = Text {
                key: "server.scheduled_run.prior",
                args: json!({"count":job.skipped-old}),
            };
            job.persist(
                &s.node.db,
                Some(job.revision),
                JobWrite::Settings(job.caption(
                    "server.scheduled_run.skip",
                    "server.profile_job.skip",
                    json!({"message":reason}),
                )),
            )
            .await?;
            drop(_hold);
            notify_skipped(s, &job, first_slot, &reason).await?;
        }
        return Ok(json!({"state":"skipped"}));
    };
    job.save(&s.node.db, Some(job.revision)).await?;
    drop(_hold);
    let actor = manual.then(|| Trace::current().login.unwrap_or_else(|| "owner".into()));
    let worker = s.clone();
    tokio::spawn(Trace::current().scope(async move {
        if missed > 0 {
            let reason = Text {
                key: "server.scheduled_run.missed",
                args: json!({"count":missed}),
            };
            let _ = worker
                .node
                .db
                .record_text(
                    "schedule",
                    Some((&job.targets[0], "scheduler", "skipped")),
                    job.caption(
                        "server.scheduled_run.skip",
                        "server.profile_job.skip",
                        json!({"message":reason}),
                    ),
                )
                .await;
            if let Err(e) = notify_skipped(&worker, &job, first_slot, &reason).await {
                let _ = worker
                    .node
                    .db
                    .record_text(
                        "error",
                        None,
                        Text {
                            key: "server.scheduled_run.skip_notice",
                            args: json!({"message":crate::problem::short_detail(&e,240)}),
                        },
                    )
                    .await;
            }
        }
        finish(&worker, &job, run, at, actor.as_deref(), deadline).await;
    }));
    Ok(json!({"state":"running","id":run}))
}

pub(super) async fn tick(s: &Web, minute: i64) -> Result<()> {
    super::automation::tick(s);
    super::availability::kick(s).await?;
    let db = &s.node.db;
    for job in Job::read(db, None).await? {
        if !job.paused
            && job.next.first().is_some_and(|ts| *ts <= minute * 60)
            && let Err(e) = start(s, &job.id, minute * 60, false, None).await
        {
            db.record_text(
                "error",
                None,
                job.caption(
                    "server.scheduled_run.problem",
                    "server.profile_job.problem",
                    json!({"message":crate::problem::short_detail(&e,240)}),
                ),
            )
            .await?;
        }
    }
    // Preserve the installation's existing opt-in and the last check across
    // upgrades. The old node loop no longer launches a second daily check.
    if s.node.broker.enabled()
        && db.load::<bool>("check-updates").await?.unwrap_or(true)
        && now()
            - db.load::<i64>("last-update-check")
                .await?
                .unwrap_or_default()
            >= 86400
    {
        db.save("last-update-check", &now()).await?;
        let state = s.rollout.call("release", json!({})).await?;
        if state["release"]["configured"] == true {
            let new = s.rollout.call("check-release", json!({})).await?;
            announce_panel(s, &new, false).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/schedule_guards.rs"]
pub(super) mod guards;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reservations_survive_restart_and_overlaps_do_not_repeat() -> Result<()> {
        let boot = Uuid::new_v4();
        let mut job = Job {
            zone: "UTC".into(),
            cron: "* * * * *".into(),
            next: vec![600],
            ..Job::default()
        };
        assert!(job.claim(600, false, boot)?.is_some());
        assert!(job.claim(600, false, boot)?.is_none());
        assert!(job.claim(660, false, boot)?.is_none());
        assert_eq!(job.skipped, 1);
        let mut restored: Job = serde_json::from_value(json!(job))?;
        let restarted = Uuid::new_v4();
        assert!(restored.claim(660, false, restarted)?.is_none());
        assert!(restored.claim(720, false, restarted)?.is_some());
        Ok(())
    }
}
