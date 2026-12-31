use super::*;
use crate::store::{Store, get, put};
use rusqlite::Connection;
use std::time::Duration;
use uuid::Uuid;

const DAY: i64 = 86400;

impl Policy {
    fn period(&self) -> i64 {
        if self.weekday == 0 { DAY } else { 7 * DAY }
    }

    // Most recent scheduled minute, even when the worker just restarted.
    pub(super) fn slot(&self, ts: i64) -> Option<i64> {
        if self.mode == "off" {
            return None;
        }
        let local = crate::util::moscow_time(ts)?;
        let time = time::Time::from_hms(self.hour, self.minute, 0).ok()?;
        let days = if self.weekday == 0 {
            0
        } else {
            (i64::from(local.weekday().number_from_monday()) - i64::from(self.weekday))
                .rem_euclid(7)
        };
        let start = local.replace_time(time).unix_timestamp() - days * DAY;
        Some(if start > ts {
            start - self.period()
        } else {
            start
        })
    }
}

struct Schedule {
    policy: Policy,
    revision: Option<Uuid>,
    since: Option<i64>,
    claimed: Option<i64>,
    last: Option<Value>,
}

impl Schedule {
    fn read(db: &Connection) -> Result<Self> {
        Ok(Self {
            policy: get(db, "cleanup")?.unwrap_or_default(),
            revision: get(db, "cleanup-revision")?,
            since: get(db, "cleanup-since")?,
            // Older versions also store this in minutes.
            claimed: get(db, "last_cleanup")?,
            last: get(db, "cleanup-result")?,
        })
    }

    fn next(&self, ts: i64) -> Option<i64> {
        let start = ts
            .max(self.since.unwrap_or(ts))
            .max(self.claimed.unwrap_or_default().saturating_mul(60));
        self.policy
            .slot(start)
            .map(|slot| slot + self.policy.period())
    }

    fn claim(self, db: &Connection, ts: i64, recover: bool) -> Result<Option<Run>> {
        if recover
            && let Some(mut old) = self.last
            && old["state"] == "running"
        {
            old["state"] = json!("unknown");
            old["message"] =
                json!("Прошлый запуск прерван. Проверьте результат вручную. Повтора не будет.");
            finish(db, &old)?;
        }
        let Some(slot) = self.policy.slot(ts) else {
            return Ok(None);
        };
        self.policy.validate()?;
        // An older installation has no reliable activation timestamp.
        // Treat its initial tick as activation, never as consent to catch up.
        let since = self.since.unwrap_or(ts);
        if self.since.is_none() {
            put(db, "cleanup-since", &since)?;
        }
        // The first eligible occurrence is the next one shown after saving.
        // This also prevents a report enabled mid-minute from running a day early.
        if since >= slot || self.claimed.is_some_and(|last| last >= slot.div_euclid(60)) {
            return Ok(None);
        }
        let run = Run {
            policy: self.policy,
            revision: self.revision,
            slot,
        };
        put(db, "last_cleanup", &slot.div_euclid(60))?;
        if run.expired(ts) {
            let skipped = run.record(
                ts,
                "skipped",
                "Время запуска пропущено. Данные не удалялись.",
            );
            finish(db, &skipped)?;
            return Ok(None);
        }
        put(
            db,
            "cleanup-result",
            &run.record(ts, "running", "Идёт проверка."),
        )?;
        Ok(Some(run))
    }
}

struct Run {
    policy: Policy,
    revision: Option<Uuid>,
    slot: i64,
}

impl Run {
    fn record(&self, at: i64, state: &str, detail: &str) -> Value {
        let title = if self.policy.automatic() {
            "Автоочистка"
        } else {
            "Отчёт"
        };
        let actual = crate::util::moscow_time(at)
            .map(|t| format!("{:02}:{:02} МСК", t.hour(), t.minute()))
            .unwrap_or_default();
        json!({"slot":self.slot, "at":at, "mode":self.policy.mode, "state":state,
            "message":format!("{title} · {actual} · {detail}")})
    }

    fn expired(&self, at: i64) -> bool {
        if self.policy.automatic() {
            !self.policy.due(at) || self.policy.slot(at) != Some(self.slot)
        } else {
            !(0..DAY).contains(&(at - self.slot))
        }
    }

    fn summary(&self, at: i64, result: &Value) -> Result<Value> {
        let count = result["count"]
            .as_u64()
            .ok_or(crate::language::Msg("server.ops.count"))?;
        let bytes = result["bytes"]
            .as_u64()
            .ok_or(crate::language::Msg("server.ops.size"))?;
        let size = crate::util::format_size(bytes);
        let incomplete = result["incomplete"] == true;
        let mut detail = if count == 0 && incomplete {
            "В просмотренной части подходящих файлов нет.".to_string()
        } else if count == 0 {
            "Нет объектов для очистки.".to_string()
        } else if count == 1 && result["journal_done"] == true {
            "Ротация завершена.".to_string()
        } else if count == 1 && result["journal"] == true {
            "Выбран только системный журнал. Удаления не было.".to_string()
        } else if self.policy.automatic() {
            format!("Выполнено действий · {count}. Объём выбранных объектов · {size}.")
        } else {
            format!(
                "Доступно действий · {count}. Объём выбранных объектов · {size}. Удаления не было."
            )
        };
        if let Some(change) = result["free_change"].as_i64() {
            detail.push_str(&format!(
                " Свободное место {}{}.",
                if change < 0 { "−" } else { "+" },
                crate::util::format_size(change.unsigned_abs())
            ));
        }
        if let Some(left) = result["remaining"].as_u64().filter(|n| *n > 0) {
            detail.push_str(&format!(" За пределами этого прохода осталось ещё {left}."));
        }
        if result["journal"] == true {
            detail.push_str(" Объём после ротации системного журнала заранее неизвестен.");
        }
        if result["journal_done"] == true {
            if let Some(size) = result["journal_freed"].as_u64() {
                detail.push_str(&format!(
                    " Системный журнал освободил {}.",
                    crate::util::format_size(size)
                ));
            } else {
                detail.push_str(
                    " Системный журнал обслужен. Сколько места освободилось, неизвестно.",
                );
            }
        }
        if incomplete {
            detail.push_str(" Просмотр неполный. Продолжите проверку в предпросмотре очистки.");
        }
        let state = if incomplete {
            "incomplete"
        } else if count == 0 {
            "empty"
        } else {
            "done"
        };
        let mut out = self.record(at, state, &detail);
        for key in [
            "count",
            "bytes",
            "remaining",
            "incomplete",
            "journal",
            "journal_done",
            "journal_freed",
            "free_change",
        ] {
            if !result[key].is_null() {
                out[key] = result[key].clone();
            }
        }
        Ok(out)
    }
}

// Store the result and the visible history in a single transaction. Preserve
// the previous reservation even if the agent crashed after starting removal.
fn finish(db: &Connection, record: &Value) -> Result<()> {
    put(db, "cleanup-result", record)?;
    let state = match field(record, "state") {
        "failed" | "partial" => "failed",
        "unknown" => "unknown",
        "busy" | "skipped" | "cancelled" => "skipped",
        _ => "done",
    };
    Store::event_writer(
        "cleanup",
        Some(("local", "scheduler", state)),
        field(record, "message").into(),
        Value::Null,
    )(db)
}

impl Node {
    pub(super) async fn cleanup_status(&self, ts: i64) -> Result<Value> {
        let s = self.db.run(|db| Schedule::read(db)).await?;
        Ok(json!({
            "server_sources":true,"revision":s.revision.unwrap_or_default(),
            "policy":s.policy,
            "events":self.db.events(Some("cleanup".into()),12).await?,
            "schedule":{"server_time":ts, "active_since":s.since, "next":s.next(ts), "last":s.last}
        }))
    }

    pub(crate) async fn cleanup_scheduler(&self) {
        // At startup, or after a failed result write, an unfinished reservation
        // is uncertain. This loop never has two worker calls in flight.
        let mut recover = true;
        loop {
            recover = self.schedule_cleanup(now, recover).await.is_err();
            if recover {
                let _ = self
                    .db
                    .audit(
                        "cleanup",
                        "Не удалось записать результат очистки. Проверьте доступность базы панели.",
                    )
                    .await;
            }
            tokio::time::sleep(Duration::from_secs((60 - now().rem_euclid(60)) as u64)).await;
        }
    }

    async fn reserve_cleanup(&self, ts: i64, recover: bool) -> Result<Option<Run>> {
        self.db
            .finish_write(move |db| {
                let tx = db.transaction()?;
                let run = Schedule::read(&tx)?.claim(&tx, ts, recover)?;
                tx.commit()?;
                Ok(run)
            })
            .await
    }

    async fn schedule_cleanup(&self, clock: impl Fn() -> i64, recover: bool) -> Result<()> {
        let Some(run) = self.reserve_cleanup(clock(), recover).await? else {
            return Ok(());
        };
        let mut dispatched = false;
        let record = match self.run_cleanup(&run, &clock, &mut dispatched).await {
            Ok(out) => out,
            Err(error) => match error.downcast_ref::<Failure>() {
                Some(Failure::Partial) => run.record(clock(),"partial",&format!("{}. Повтора не будет.",Failure::Partial)),
                Some(failure) => run.record(clock(),"failed",&format!("{failure}. Удаление не начато.")),
                None if dispatched => run.record(
                    clock(),
                    "unknown",
                    "Нет подтверждённого результата удаления. Проверьте сервер вручную. Повтора не будет.",
                ),
                None => run.record(
                    clock(),
                    "failed",
                    "Удаление не начато. Проверьте подключение исполнителя и разрешения на очистку.",
                ),
            },
        };
        self.db
            .finish_write(move |db| {
                let tx = db.transaction()?;
                ensure!(
                    get::<i64>(&tx, "last_cleanup")? == Some(run.slot.div_euclid(60)),
                    crate::language::Msg("server.ops.slot")
                );
                finish(&tx, &record)?;
                tx.commit()?;
                Ok(())
            })
            .await
    }

    async fn run_cleanup(
        &self,
        run: &Run,
        clock: impl Fn() -> i64,
        dispatched: &mut bool,
    ) -> Result<Value> {
        let wait = if run.policy.automatic() {
            (run.slot + 59 - clock()).clamp(0, 5)
        } else {
            5
        };
        let Ok(Ok(_slot)) =
            tokio::time::timeout(Duration::from_secs(wait as u64), self.jobs.acquire()).await
        else {
            return Ok(run.record(
                clock(),
                "busy",
                "Сервер занят другим заданием. Очистка пропущена.",
            ));
        };
        let cancelled = || {
            run.record(
                clock(),
                "cancelled",
                "Настройки изменились. Очистка отменена.",
            )
        };
        let skipped = || {
            run.record(
                clock(),
                "skipped",
                "Время запуска истекло. Данные не удалялись.",
            )
        };
        let current = |(rules, revision): (Policy, Option<Uuid>)| {
            rules == run.policy && revision == run.revision
        };
        if !current(self.cleanup_settings().await?) {
            return Ok(cancelled());
        }
        if run.expired(clock()) {
            return Ok(skipped());
        }
        let preview = self
            .broker
            .run(Task::Cleanup {
                rules: run.policy.clone(),
                confirm: None,
            })
            .await?;
        let _admission = self.cleanup_gate.lock().await;
        if !current(self.cleanup_settings().await?) {
            return Ok(cancelled());
        }
        if !run.policy.automatic() || preview["count"] == 0 {
            return run.summary(clock(), &preview);
        }
        ensure!(
            preview["count"].as_u64().is_some_and(|n| n > 0),
            crate::language::Msg("server.ops.count")
        );
        let confirm = crate::util::text(&preview, "confirmed")?.into();
        if run.expired(clock()) {
            return Ok(skipped());
        }
        // The preview used a different socket. Only the mutation's own
        // transport can establish that a command may have reached the broker.
        let result = crate::broker::SENT
            .scope(std::cell::Cell::new(false), async {
                let reply = self
                    .broker
                    .run(Task::AutoCleanup {
                        rules: run.policy.clone(),
                        confirm,
                        deadline: run.slot + 60,
                    })
                    .await;
                *dispatched = crate::broker::SENT.with(std::cell::Cell::get);
                reply
            })
            .await?;
        if result["expired"] == true {
            return Ok(skipped());
        }
        run.summary(clock(), &result)
    }

    #[cfg(test)]
    pub(super) async fn cleanup_at(&self, ts: i64) -> Result<()> {
        self.schedule_cleanup(|| ts, false).await
    }
}

#[cfg(test)]
#[path = "../tests/cases/cleanup_schedule.rs"]
mod tests;
