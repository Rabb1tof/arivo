//! Schedules are persisted on the hub. Reserve an occurrence before dispatch,
//! including the next three timestamps, so reconnects cannot replay a slot.
use super::*;
use crate::{schedule::Schedule, trace::Trace};

const WINDOW_END: &str = "Окно запуска копии закончилось";
const PAUSED: &str = "Пока копия ждала запуска, задание приостановили";
const UNREVIEWED: &str = "Откройте «Изменить» в расписании копии, проверьте хранилище и допустимый простой, затем сохраните задание";
const REPLACED: &str = "Инстанс удалён или создан заново. Расписание приостановлено. Проверьте новую установку и сохраните задание заново";

// Only constructed after validating the archive receipt. Even an unknown
// verification outcome must not suggest recapturing a running application.
#[derive(Debug)]
struct SavedSnapshot(String);

impl std::fmt::Display for SavedSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Копия {} записана. Восстановление не подтверждено. Обновите список, сверьте результат и при необходимости повторите только проверку этого снимка.",
            self.0
        )
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
struct Job {
    id: String,
    revision: u64,
    title: String,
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
    Settings(String),
    Delete,
}

impl Job {
    fn check_revision(&self, revision: &Value) -> Result<()> {
        ensure!(
            revision.as_u64() == Some(self.revision),
            "Задание изменилось. Откройте актуальные настройки и проверьте расписание перед повтором"
        );
        Ok(())
    }
    fn clean(&mut self, boot: Uuid) {
        if self.running.is_some() && self.boot != Some(boot) {
            self.running = None;
            self.last = json!({"state":"unknown","message":"Панель перезапустилась во время выполнения. Проверьте результат."});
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
                bail!("Задание уже выполняется")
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
            JobWrite::Delete => Some(format!("{} · Удалено", self.title)),
        };
        let event = message.map(|msg| Store::event_writer("schedule", None, msg, Value::Null));
        let job = self.clone();
        db.run(move |db| {
            let tx = db.transaction()?;
            let current = crate::store::get::<Job>(&tx, &key)?;
            ensure!(
                current.as_ref().map(|j| j.revision) == expected,
                "Задание изменилось. Обновите список заданий"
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
                    .context(crate::backups::RECONFIRM)?;
                ensure!(
                    item.runtime.lineage() == approval.lineage,
                    crate::backups::RECONFIRM
                );
            }
            if delete {
                tx.execute("DELETE FROM kv WHERE k=?1", [key])?;
            } else {
                crate::store::put(&tx, &key, &job)?;
            }
            if let Some(append) = event {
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
        "Выберите штатное действие Arivo"
    );
    ensure!(
        matches!(job.source.as_str(), "" | "apps" | "all" | "packages"),
        "Неизвестный источник"
    );
    ensure!(
        !job.title.trim().is_empty()
            && job.title.len() <= 160
            && !job.title.chars().any(|c| c.is_control()),
        "Укажите название задания"
    );
    ensure!(
        !job.targets.is_empty()
            && job.targets.len() <= 16
            && job.targets.iter().collect::<BTreeSet<_>>().len() == job.targets.len(),
        "Выберите от 1 до 16 разных серверов"
    );
    if job.action == "backup" {
        ensure!(
            job.window_minutes.is_none_or(|v| (1..=60).contains(&v)),
            "Укажите окно запуска копии от 1 до 60 минут"
        );
        ensure!(
            job.targets.len() == 1
                && job
                    .instance
                    .split_once(':')
                    .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
            "Выберите один сервер и инстанс"
        );
    } else {
        ensure!(
            job.instance.is_empty()
                && !job.verify
                && job.window_minutes.is_none()
                && job.backup.is_none(),
            "Настройка относится к резервным копиям"
        );
    }
    ensure!(
        job.action == "updates" || job.source.is_empty(),
        "Выбор источника доступен только для проверки версий"
    );
    let nodes = s.fleet.nodes(&s.node).await?;
    let list = nodes.as_array().context("Нет узлов")?;
    for id in &job.targets {
        let server = list
            .iter()
            .find(|r| r["id"] == *id)
            .context("Сервер отключён от панели")?;
        ensure!(
            server["control"] == true || job.action == "summary",
            "Агент в режиме наблюдения"
        );
    }
    Ok(())
}

async fn review_backup(s: &Web, job: &Job) -> Result<()> {
    let expected = job.backup.as_ref().context(UNREVIEWED)?;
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
        .context("Инстанс для копии недоступен")?;
    let actual = crate::backups::Approval::from_status(&status, &selected["runtime"])?;
    ensure!(actual == *expected, crate::backups::RECONFIRM);
    Ok(())
}

pub(super) async fn manage(s: &Web, action: &str, data: Value) -> Result<Value> {
    let db = &s.node.db;
    if action == "job-preview" {
        return Ok(json!({"next":schedule(text(&data,"cron")?,text(&data,"zone")?)?}));
    }
    if action == "jobs" {
        let mut jobs = db.list::<Job>("job:").await?;
        for j in &mut jobs {
            j.clean(s.maintenance.boot);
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
        builtin.push(json!({"id":"panel","title":"Проверка версии панели","targets":["local"],"action":"panel","builtin":"updates","paused":!checks,"next":[last+86400],"cron":"Раз в сутки"}));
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
            builtin.push(json!({"id":"cleanup","title":if policy["mode"]=="auto"{"Автоочистка"}else{"Отчёт об очистке"},"targets":["local"],"action":"cleanup","builtin":"cleanup","next":schedule(&cron,"Europe/Moscow")?,"cron":cron,"zone":"Europe/Moscow"}));
        }
        for item in &mut builtin {
            if item["action"] == "summary" {
                item["next"] = json!(schedule(field(item, "cron"), field(item, "zone"))?);
            }
        }
        return Ok(
            json!({"jobs":jobs,"builtin":builtin,"events":db.events(Some("schedule".into()),70).await?}),
        );
    }
    if action == "job-run" {
        return start(s, text(&data, "id")?, now(), true, data.get("revision")).await;
    }
    let draft = if action == "job-save" {
        let j: Job =
            serde_json::from_value(data["job"].clone()).context("Проверьте поля задания")?;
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
        let all = db.list::<Job>("job:").await?;
        ensure!(
            all.len() < 128 || !j.id.is_empty(),
            "Достигнут лимит заданий"
        );
        if j.action == "summary" {
            let builtins = s.notify.daily_schedules(db).await?;
            ensure!(
                !builtins
                    .iter()
                    .any(|v| j.targets.iter().any(|id| v["targets"][0] == *id)),
                "Сначала отключите прежнюю ежедневную сводку в «Оповещениях»"
            );
        }
        if j.action == "cleanup"
            && j.targets.iter().any(|id| id == "local")
            && db
                .load::<Value>("cleanup")
                .await?
                .is_some_and(|p| p["mode"] == "report")
        {
            bail!("Отчёт уже запланирован в «Диски и очистка». Измените его там")
        }
        for other in all.iter().filter(|o| o.id != j.id) {
            ensure!(
                other.action != j.action
                    || other.source != j.source
                    || other.instance != j.instance
                    || !j.targets.iter().any(|id| other.targets.contains(id)),
                "Такое задание уже есть. Измените его в списке заданий"
            );
        }
        let mut prior = if j.id.is_empty() {
            Job::default()
        } else {
            all.into_iter()
                .find(|o| o.id == j.id)
                .context("Задание удалено")?
        };
        prior.clean(s.maintenance.boot);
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
            .context("Исчерпан номер редакции задания")?;
        ensure!(
            prior.id.is_empty() || ((prior.action == "backup") == (j.action == "backup")),
            "Создайте отдельное задание для резервного копирования"
        );
        ensure!(prior.running.is_none(), "Дождитесь завершения задания");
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
            JobWrite::Settings(format!("Сохранено расписание · {}", j.title)),
        )
        .await?;
        return Ok(json!(j));
    }
    let id = Uuid::parse_str(text(&data, "id")?)?;
    let key = format!("job:{id}");
    let mut job = db.load::<Job>(&key).await?.context("Нет такого задания")?;
    job.clean(s.maintenance.boot);
    if let Some(revision) = data.get("revision") {
        job.check_revision(revision)?;
    }
    let revision = job.revision;
    let change = match action {
        "job-pause" => {
            let paused = data["paused"]
                .as_bool()
                .context("Укажите состояние задания")?;
            ensure!(
                paused || job.action != "backup" || job.backup.as_ref().is_some_and(|b| b.scoped()),
                UNREVIEWED
            );
            if job.paused != paused {
                job.paused = paused;
                job.revision = job
                    .revision
                    .checked_add(1)
                    .context("Исчерпан номер редакции задания")?;
                if !job.paused {
                    job.next = schedule(&job.cron, &job.zone)?;
                }
            }
            JobWrite::Settings(format!(
                "{} · {}",
                job.title,
                if paused {
                    "На паузе"
                } else {
                    "Включено"
                }
            ))
        }
        "job-delete" => {
            ensure!(job.running.is_none(), "Дождитесь завершения задания");
            JobWrite::Delete
        }
        _ => bail!("Неизвестное действие задания"),
    };
    job.persist(db, Some(revision), change).await?;
    Ok(json!({"ok":true}))
}

#[derive(Debug)]
struct SkippedScan(&'static str);
impl std::fmt::Display for SkippedScan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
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
    const BUSY: SkippedScan = SkippedScan("Проверка пропущена. Сервер занят более пяти минут");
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
            SkippedScan("Проверка пропущена. Задание изменено или приостановлено")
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
) -> Result<String> {
    ensure!(deadline.is_none_or(|end| now() <= end), WINDOW_END);
    let node = target(s, id).await?;
    ensure!(node["online"] == true, "Сервер не в сети");
    ensure!(
        node["control"] == true || j.action == "summary",
        "Агент в режиме наблюдения"
    );
    match j.action.as_str() {
        "backup" => {
            let approved = j
                .backup
                .as_ref()
                .filter(|b| b.scoped())
                .context(UNREVIEWED)?;
            let end = deadline.context("Не определено окно резервной копии")?;
            ensure!(now() <= end, WINDOW_END);
            let queue = {
                let mut queues = s.maintenance.backup_queues.lock().await;
                queues.retain(|_, q| Arc::strong_count(q) > 1);
                queues.entry(id.into()).or_default().clone()
            };
            let wait = Duration::from_secs((end - now() + 1).max(0) as u64);
            let _slot = tokio::time::timeout(wait, queue.lock_owned())
                .await
                .context(WINDOW_END)?;
            ensure!(now() <= end, WINDOW_END);
            let check_slot = async || {
                let latest = s
                    .node
                    .db
                    .load::<Job>(&j.key())
                    .await?
                    .context("Нет задания")?;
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
                ensure!(
                    status["backup_window"] == true,
                    "Обновите агент. Для копии по расписанию нужна проверка окна запуска на самом сервере"
                );
                ensure!(
                    status["data_verification"] == true && status["backup_protocol"] == 2,
                    crate::backups::UPGRADE
                );
                ensure!(
                    status["destination"] == approved.destination,
                    crate::backups::RECONFIRM
                );
            }
            let projects = command(s, id, "projects", json!({})).await?;
            let current = projects
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .find(|r| r["id"] == j.instance && r["method"] == "compose")
                })
                .context(REPLACED)?;
            ensure!(current["runtime"]["lineage"] == approved.lineage, REPLACED);
            ensure!(
                current["runtime"]["unknown"] != true
                    && current["runtime"]["running"] == approved.running,
                crate::backups::RECONFIRM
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
                    Err(e)
                        if matches!(
                            e.to_string().as_str(),
                            "Уже выполняется операция над проектом"
                                | "Узел занят"
                                | "Слишком много заданий на агенте"
                                | "Канал агента занят"
                        ) =>
                    {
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
                    "копия создана и проверена",
                    checked["item"]["retention_pending"] == true,
                )
            } else {
                ("копия создана", saved["retention_pending"] == true)
            };
            if !j.verify && missing_index {
                return Ok(format!(
                    "{} · копия {hash} записана. Обновите список копий для сверки индекса",
                    j.instance
                ));
            }
            let warning = if pending {
                ". Повторите очистку старых снимков в резервных копиях"
            } else {
                ""
            };
            Ok(format!("{} · {message}{warning}", j.instance))
        }
        "catalog" => {
            let result = super::check_catalog(s, id, j.notify).await?;
            Ok(format!(
                "Каталог · {} · изменений {}",
                field(&result, "label"),
                result["changes"].as_array().map_or(0, Vec::len)
            ))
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
            Ok(format!("Проверено компонентов · {}", v["count"]))
        }
        "summary" => {
            s.notify
                .summary_now(&s.node.db, id, &node, minute, j.notify)
                .await?;
            Ok("Сводка подготовлена".into())
        }
        "disks" => {
            let v = command(s, id, "disk-scan", json!({})).await?;
            let closest = v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["trend"]["days_left"].as_u64())
                .min();
            let mut message = format!(
                "Проверено каталогов и томов · {} из {}",
                v["visited"], v["total"]
            );
            if let Some(days) = closest {
                message.push_str(&format!(
                    " · ближайшее заполнение примерно через {days} дн."
                ));
            }
            if v["warnings"].as_array().is_some_and(|v| !v.is_empty()) {
                message.push_str(" · часть данных недоступна");
            }
            if j.notify {
                s.notify
                    .scheduled(
                        &s.node.db,
                        id,
                        "summary",
                        format!("disks:{id}"),
                        json!(minute),
                        message.clone(),
                    )
                    .await?;
            }
            Ok(message)
        }
        "cleanup" => {
            let v = command(s, id, "cleanup-preview", json!({})).await?;
            let mut result = format!(
                "Доступно для очистки · операций {}, объём файлов {} байт",
                v["count"], v["bytes"]
            );
            if v["journal"] == true {
                result.push_str(" Объём после ротации системного журнала заранее неизвестен.");
            }
            if v["incomplete"] == true {
                result.push_str(" Просмотр неполный. Продолжите проверку в предпросмотре очистки.");
            }
            if j.notify {
                s.notify
                    .scheduled(
                        &s.node.db,
                        id,
                        "summary",
                        format!("report:{id}"),
                        json!(minute),
                        result.clone(),
                    )
                    .await?;
            }
            Ok(result)
        }
        _ => bail!("Неизвестное действие задания"),
    }
}

async fn finalize(s: &Web, j: &Job, run: Uuid, last: Value) {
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
                            && matches!(
                                field(&state["targets"][0], "message"),
                                REPLACED | UNREVIEWED
                            )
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
            eprintln!("Arivo: повтор записи результата задания {}", j.id);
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
    for id in &j.targets {
        let result = one(s, j, id, at / 60, deadline, manual_actor.is_none()).await;
        let ok = result.is_ok();
        let saved = result
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<SavedSnapshot>())
            .map(ToString::to_string);
        let skipped = result.as_ref().is_err_and(|e| e.is::<SkippedScan>());
        let uncertain = result.as_ref().is_err_and(|e| {
            e.is::<crate::broker::MissingMutationReply>()
                || e.is::<std::io::Error>()
                || e.is::<rusqlite::Error>()
                || e.is::<serde_json::Error>()
        });
        let mut message = result.unwrap_or_else(|e| e.to_string().chars().take(240).collect());
        if !ok {
            state = if skipped && state != "failed"
                || j.action == "backup" && matches!(message.as_str(), WINDOW_END | PAUSED)
            {
                "skipped"
            } else if j.action == "backup"
                && (uncertain
                    || matches!(
                        message.as_str(),
                        "Нет ответа агента. Перед повтором проверьте состояние"
                            | "Связь с агентом потеряна"
                            | "Нет ответа исполнителя. Проверьте состояние инстанса"
                            | "Проверьте состояние уже отправленного задания"
                            | "early eof"
                            | "unexpected end of file"
                    ))
            {
                message=saved.unwrap_or_else(|| "Нет подтверждённого ответа. Откройте резервные копии инстанса и сверьте последний снимок перед повторным запуском.".into());
                "unknown"
            } else {
                "failed"
            };
        }
        rows.push(json!({"node":id,"success":ok,"message":message}));
    }
    let last =
        json!({"at":at,"actor":actor,"state":state,"duration":(now()-at).max(0),"targets":rows});
    finalize(s, j, run, last).await;
    // Audit and delivery failures must not keep an already completed job
    // running, or cause a second mutation.
    for row in rows {
        let id = field(&row, "node");
        let msg = field(&row, "message");
        let ok = row["success"] == true;
        let outcome = if ok { "done" } else { state };
        let _ = s
            .node
            .db
            .record(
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
                format!("{} · {id} · {actor} · {msg}", j.title),
            )
            .await;
        if !ok && j.notify && j.action == "backup" {
            let label = match state {
                "skipped" => "Пропуск резервной копии",
                "unknown" => "Проверьте результат копирования",
                _ => "Ошибка резервной копии",
            };
            let warning = format!("{label} · {} · {id} · {msg}", j.instance);
            if let Err(e) = s
                .notify
                .scheduled(
                    &s.node.db,
                    id,
                    "urgent",
                    format!("backup-failed:{}", j.id),
                    json!(run),
                    warning,
                )
                .await
            {
                let _ = s
                    .node
                    .db
                    .audit("error", format!("Уведомление о сбое копирования · {e}"))
                    .await;
            }
        }
    }
}

async fn notify_skipped(s: &Web, job: &Job, slot: Option<i64>, reason: &str) -> Result<()> {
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
                format!(
                    "Пропуск резервной копии · {} · {node} · {reason}",
                    job.instance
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
    let key = format!("job:{id}");
    let mut job = s.node.db.load::<Job>(&key).await?.context("Нет задания")?;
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
            let reason = format!(
                "предыдущее выполнение не завершено · пропущено запусков {}",
                job.skipped - old
            );
            job.persist(
                &s.node.db,
                Some(job.revision),
                JobWrite::Settings(format!("Пропуск · {} · {reason}", job.title)),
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
            let reason = format!("пропущено запусков до последнего срока: {missed}");
            let _ = worker
                .node
                .db
                .record(
                    "schedule",
                    Some((&job.targets[0], "scheduler", "skipped")),
                    format!("{} · {reason}", job.title),
                )
                .await;
            if let Err(e) = notify_skipped(&worker, &job, first_slot, &reason).await {
                let _ = worker
                    .node
                    .db
                    .audit("error", format!("Уведомление о пропуске копии · {e}"))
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
    for job in db.list::<Job>("job:").await? {
        if !job.paused
            && job.next.first().is_some_and(|ts| *ts <= minute * 60)
            && let Err(e) = start(s, &job.id, minute * 60, false, None).await
        {
            db.audit("error", format!("Задание · {} · {e}", job.title))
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
            let ver = field(&new["release"], "available");
            if !ver.is_empty()
                && new["nodes"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|n| n["update_available"] == true))
            {
                let label = if crate::update::preview(ver) {
                    "Предрелиз Arivo"
                } else {
                    "Обновление Arivo"
                };
                s.notify
                    .release(
                        db,
                        "local",
                        crate::notify::Release::Panel(ver),
                        format!("{label} · {ver}"),
                    )
                    .await?;
            }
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
