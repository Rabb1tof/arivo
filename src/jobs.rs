//! Schedules are persisted on the hub. Reserve an occurrence before dispatch,
//! including the next three timestamps, so reconnects cannot replay a slot.
use super::*;
use crate::{schedule::Schedule, trace::Trace};

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
struct Job {
    id: String,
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
    next: Vec<i64>,
    last_slot: i64,
    running: Option<Uuid>,
    boot: Option<Uuid>,
    last: Value,
    skipped: u32,
}
impl Job {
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
    fn key(&self) -> String {
        format!("job:{}", self.id)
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
            job.targets.len() == 1
                && job
                    .instance
                    .split_once(':')
                    .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
            "Выберите один сервер и инстанс"
        );
    } else {
        ensure!(
            job.instance.is_empty() && !job.verify,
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
        return start(s, text(&data, "id")?, now(), true).await;
    }
    let _hold = s.maintenance.schedule.lock().await;
    if action == "job-save" {
        let mut j: Job =
            serde_json::from_value(data["job"].clone()).context("Проверьте поля задания")?;
        validate(s, &j).await?;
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
        db.save(&j.key(), &j).await?;
        db.audit("schedule", format!("Сохранено расписание · {}", j.title))
            .await?;
        return Ok(json!(j));
    }
    let id = Uuid::parse_str(text(&data, "id")?)?;
    let key = format!("job:{id}");
    let mut job = db.load::<Job>(&key).await?.context("Нет такого задания")?;
    job.clean(s.maintenance.boot);
    match action {
        "job-pause" => {
            job.paused = data["paused"]
                .as_bool()
                .context("Укажите состояние задания")?;
            if !job.paused {
                job.next = schedule(&job.cron, &job.zone)?;
            }
            db.save(&key, &job).await?;
        }
        "job-delete" => {
            ensure!(job.running.is_none(), "Дождитесь завершения задания");
            db.delete(&key).await?;
        }
        _ => bail!("Неизвестное действие задания"),
    }
    db.audit(
        "schedule",
        format!(
            "{} · {}",
            job.title,
            if action == "job-delete" {
                "Удалено"
            } else if job.paused {
                "На паузе"
            } else {
                "Включено"
            }
        ),
    )
    .await?;
    Ok(json!({"ok":true}))
}

async fn one(s: &Web, j: &Job, id: &str, minute: i64) -> Result<String> {
    let node = target(s, id).await?;
    ensure!(node["online"] == true, "Сервер не в сети");
    ensure!(
        node["control"] == true || j.action == "summary",
        "Агент в режиме наблюдения"
    );
    match j.action.as_str() {
        "backup" => {
            let projects = command(s, id, "projects", json!({})).await?;
            let current = projects
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .find(|r| r["id"] == j.instance && r["method"] == "compose")
                })
                .context("Инстанс для резервного копирования не найден")?;
            let saved = command(
                s,
                id,
                "backup-create",
                json!({"id":j.instance,"release":current["runtime"]["release"],"confirm":true}),
            )
            .await?;
            if j.verify {
                command(
                    s,
                    id,
                    "backup-verify",
                    json!({"id":j.instance,"snapshot":saved["snapshot"],"confirm":true}),
                )
                .await?;
                Ok(format!("{} · копия создана и проверена", j.instance))
            } else {
                Ok(format!("{} · копия создана", j.instance))
            }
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
            let v = scan(s, id, src, j.notify).await?;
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
            let result = format!(
                "Доступно для очистки · {} объектов, {} байт",
                v["count"], v["bytes"]
            );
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

async fn finish(s: &Web, j: &Job, run: Uuid, at: i64, actor: &str) -> Result<()> {
    let mut list = Vec::new();
    let mut failed = false;
    for id in &j.targets {
        let result = one(s, j, id, at / 60).await;
        let ok = result.is_ok();
        failed |= !ok;
        let msg = result.unwrap_or_else(|e| e.to_string().chars().take(240).collect());
        if !ok && j.notify && j.action == "backup" {
            let warning = format!("Ошибка резервной копии · {} · {id} · {msg}", j.instance);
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
        s.node
            .db
            .record(
                "schedule",
                Some((
                    id,
                    if actor == "scheduler" {
                        "scheduler"
                    } else {
                        "user"
                    },
                    if ok { "done" } else { "failed" },
                )),
                format!("{} · {id} · {actor} · {msg}", j.title),
            )
            .await?;
        list.push(json!({"node":id,"success":ok,"message":msg}));
    }
    let _hold = s.maintenance.schedule.lock().await;
    if let Some(mut current) = s.node.db.load::<Job>(&j.key()).await?
        && current.running == Some(run)
    {
        current.running = None;
        current.last = json!({"at":at,"actor":actor,"state":if failed{"failed"}else{"done"},"duration":now()-at,"targets":list});
        s.node.db.save(&j.key(), &current).await?;
    }
    Ok(())
}

async fn start(s: &Web, id: &str, at: i64, manual: bool) -> Result<Value> {
    let id = Uuid::parse_str(id)?;
    let _hold = s.maintenance.schedule.lock().await;
    let key = format!("job:{id}");
    let mut job = s.node.db.load::<Job>(&key).await?.context("Нет задания")?;
    let old = job.skipped;
    let Some(run) = job.claim(at, manual, s.maintenance.boot)? else {
        if old != job.skipped {
            s.node.db.save(&key, &job).await?;
            s.node
                .db
                .audit(
                    "schedule",
                    format!(
                        "Пропуск · {} · предыдущее выполнение не завершено",
                        job.title
                    ),
                )
                .await?;
        }
        return Ok(json!({"state":"skipped"}));
    };
    s.node.db.save(&key, &job).await?;
    let actor = if manual {
        Trace::current().login.unwrap_or_else(|| "owner".into())
    } else {
        "scheduler".into()
    };
    let worker = s.clone();
    tokio::spawn(Trace::current().scope(async move {
        if let Err(e) = finish(&worker, &job, run, at, &actor).await {
            let _ = worker
                .node
                .db
                .audit("error", format!("Задание · {} · {e}", job.title))
                .await;
        }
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
            && let Err(e) = start(s, &job.id, minute * 60, false).await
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
            let previous = db
                .load::<String>("notified-panel-version")
                .await?
                .unwrap_or_default();
            if !ver.is_empty()
                && ver != previous
                && new["nodes"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|n| n["update_available"] == true))
            {
                let label = if crate::update::preview(ver) {
                    "Предрелиз Arivo"
                } else {
                    "Обновление Arivo"
                };
                let message = format!("{label} · {ver}");
                s.notify
                    .scheduled(
                        db,
                        "local",
                        "updates",
                        "panel-update-alert".into(),
                        json!(ver),
                        message.clone(),
                    )
                    .await?;
                db.audit("update", message).await?;
                db.save("notified-panel-version", &ver).await?;
            }
        }
    }
    Ok(())
}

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
