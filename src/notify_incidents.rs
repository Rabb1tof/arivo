//! Durable, per-recipient transitions. An outage and its recovery cannot
//! overtake each other while a destination is full or retrying delivery.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};

#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    down: bool,
    last: i64,
}

fn prior(db: &Connection, id: i64) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT state FROM deliveries WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .optional()?)
}

fn push(
    db: &Connection,
    channel: &str,
    node: &str,
    source: &str,
    down: bool,
    message: &str,
) -> Result<()> {
    let key = format!("incident:{channel}:{node}:{source}");
    let cursor = crate::store::get::<Cursor>(db, &key)?.unwrap_or_default();
    if cursor.down == down {
        return Ok(());
    }
    let prior_state = prior(db, cursor.last)?;
    let blocked = matches!(prior_state.as_deref(), Some("waiting" | "deferred"));
    let message = if !down && !blocked && prior_state.as_deref() != Some("sent") {
        format!("Сбой завершён. Доставка первого оповещения не подтверждена. {message}")
    } else {
        message.to_owned()
    };
    let id = if blocked || !queue_has_room(db, channel)? {
        // Keep the first transition and latest state under sustained flapping.
        // This bounds overflow to two deferred notices per incident stream.
        let parent = crate::store::get::<i64>(db, &format!("incident-parent:{}", cursor.last))?;
        if prior_state.as_deref() == Some("deferred")
            && let Some(parent) = parent
            && prior(db, parent)?.as_deref() == Some("deferred")
        {
            db.execute(
                "UPDATE deliveries SET ts=?1,message=?2 WHERE id=?3 AND state='deferred'",
                params![
                    now(),
                    format!("За время ожидания состояние менялось. {message}"),
                    cursor.last
                ],
            )?;
            cursor.last
        } else {
            db.execute(
                "INSERT INTO deliveries(ts,channel,node,message,state,due,tries)
                VALUES(?1,?2,?3,?4,'deferred',?1,0)",
                params![
                    now(),
                    channel,
                    node,
                    message.chars().take(1500).collect::<String>()
                ],
            )?;
            let id = db.last_insert_rowid();
            if source.starts_with("load-") {
                crate::store::put(db, &format!("incident-topic:{id}"), &"load")?;
            }
            if blocked {
                crate::store::put(db, &format!("incident-parent:{id}"), &cursor.last)?;
            }
            id
        }
    } else {
        enqueue(db, channel, node, &message, false)?;
        db.last_insert_rowid()
    };
    crate::store::put(db, &key, &Cursor { down, last: id })
}

fn deferred_urgent(db: &Connection, channel: &str, node: &str) -> Result<(i64, i64)> {
    Ok(db.query_row("SELECT count(*),coalesce(max(d.id),0) FROM deliveries d JOIN kv k ON k.k='incident-topic:'||d.id
        WHERE channel=?1 AND node=?2 AND state='deferred' AND json_extract(k.v,'$')='urgent'",params![channel,node],|r|Ok((r.get(0)?,r.get(1)?)))?)
}

// One-off alerts cannot rely on another tick for the same period. Give
// each recipient bounded durable overflow, independent of probe transitions.
pub(super) fn defer_once(db: &Connection, channel: &str, node: &str, message: &str) -> Result<()> {
    let (n, last) = deferred_urgent(db, channel, node)?;
    if n >= 64 {
        db.execute("UPDATE deliveries SET message=substr(?1,1,1500),ts=?2 WHERE id=?3 AND state='deferred'",params![format!("Очередь перегружена. Часть предупреждений объединена. Последнее событие · {message}"),now(),last])?;
    } else {
        db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(?1,?2,?3,substr(?4,1,1500),'deferred',?1,0)",params![now(),channel,node,message])?;
        crate::store::put(
            db,
            &format!("incident-topic:{}", db.last_insert_rowid()),
            &"urgent",
        )?;
    }
    Ok(())
}

// A recipient added during a sustained alert starts without a cursor.
// Preserve recovery for previous recipients while detecting that gap.
pub(super) async fn load_state(db: &Store, node: &str, routes: &[String]) -> Result<[usize; 3]> {
    let node = node.to_owned();
    let routes = routes.to_vec();
    db.run(move |c| {
        let mut counts = [0; 3];
        for ch in routes {
            for (i, count) in counts.iter_mut().enumerate() {
                let down =
                    crate::store::get::<Cursor>(c, &format!("incident:{ch}:{node}:load-{i}"))?
                        .is_some_and(|s| s.down);
                *count += usize::from(down);
            }
        }
        Ok(counts)
    })
    .await
}

pub(super) async fn load_transition(
    db: &Store,
    node: &str,
    rule: &Rules,
    index: usize,
    alarm: bool,
    message: String,
) -> Result<()> {
    let node = node.to_owned();
    let rule = rule.clone();
    db.finish_write(move |c| {
        let tx = c.transaction()?;
        let cfg = crate::store::get::<Config>(&tx, "channels")?.unwrap_or_default();
        let routes = rule.routes.get("load");
        if routes.is_some_and(|r| !r.is_empty()) {
            ensure!(
                cfg.rules
                    .get(&node)
                    .is_some_and(|r| r.routes.get("load") == routes
                        && r.thresholds == rule.thresholds
                        && r.minutes == rule.minutes),
                "Правила оповещений изменились"
            );
            for channel in routes.into_iter().flatten() {
                if cfg.channels.get(channel).is_some_and(|c| c.enabled) {
                    push(
                        &tx,
                        channel,
                        &node,
                        &format!("load-{index}"),
                        alarm,
                        &message,
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    })
    .await
}

// Called by each existing delivery consumer. No extra timers, sockets, or
// network calls are necessary and the active queue is still limited to 64.
pub(super) fn promote(db: &Connection, channel: &str) -> Result<()> {
    if !queue_has_room(db, channel)? {
        return Ok(());
    }
    let ready=db.query_row(
        "SELECT d.id,p.v,prev.state FROM deliveries d
         LEFT JOIN kv p ON p.k='incident-parent:'||d.id
         LEFT JOIN deliveries prev ON prev.id=CAST(p.v AS INTEGER)
         WHERE d.state='deferred' AND d.channel=?1 AND (prev.id IS NULL OR prev.state NOT IN ('waiting','deferred'))
         ORDER BY d.id LIMIT 1",[channel],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?))).optional()?;
    if let Some((id, parent, state)) = ready {
        let prefix = if parent.is_some() && state.as_deref() != Some("sent") {
            "Предыдущее оповещение о сбое не подтверждено. "
        } else {
            ""
        };
        db.execute(
            "UPDATE deliveries SET state='waiting',due=?1,message=substr(?2||message,1,1500)
            WHERE id=?3 AND state='deferred'",
            params![now(), prefix, id],
        )?;
        db.execute(
            "DELETE FROM kv WHERE k='incident-parent:'||?1 OR k='incident-topic:'||?1",
            [id],
        )?;
    }
    Ok(())
}

impl Notifications {
    // Called inside the same transaction as the journal cursor and the
    // inbox. Never collapse earlier SSH packets into the last deferred row.
    pub(crate) fn enqueue_ssh(
        db: &Connection,
        node: &str,
        messages: &[String],
    ) -> Result<(Vec<String>, bool)> {
        let mut routes = Vec::new();
        let mut full = false;
        if !messages.is_empty() {
            let mut cfg = crate::store::get::<Config>(db, "channels")?.unwrap_or_default();
            active_rules(db, &mut cfg)?;
            for dest in cfg
                .rules
                .get(node)
                .and_then(|r| r.routes.get("urgent"))
                .into_iter()
                .flatten()
            {
                if routes.contains(dest) || !cfg.channels.get(dest).is_some_and(|c| c.enabled) {
                    continue;
                }
                routes.push(dest.clone());
                for message in messages {
                    if queue_has_room(db, dest)? {
                        enqueue(db, dest, node, message, false)?;
                    } else if deferred_urgent(db, dest, node)?.0 < 64 {
                        defer_once(db, dest, node, message)?;
                    } else {
                        full = true;
                        break;
                    }
                }
            }
        }
        Ok((routes, full))
    }

    pub(crate) async fn incident(
        &self,
        db: &Store,
        node: &str,
        source: &str,
        down: bool,
        message: String,
        checkpoint: Option<(String, Value)>,
    ) -> Result<()> {
        let node = node.to_owned();
        let source = source.to_owned();
        let routes = db
            .finish_write(move |db| {
                let tx = db.transaction()?;
                if let Some((key, value)) = checkpoint {
                    crate::store::put(&tx, &key, &value)?;
                }
                let cfg = crate::store::get::<Config>(&tx, "channels")?.unwrap_or_default();
                let routes = cfg
                    .rules
                    .get(&node)
                    .and_then(|r| r.routes.get("urgent"))
                    .cloned()
                    .unwrap_or_default();
                for channel in &routes {
                    if cfg.channels.get(channel).is_some_and(|c| c.enabled) {
                        push(&tx, channel, &node, &source, down, &message)?;
                    }
                }
                tx.commit()?;
                Ok(routes)
            })
            .await?;
        for route in &routes {
            self.signal(route);
        }
        Ok(())
    }
}

// The timer starts only after the agent becomes stale. A fresh process
// checks the durable cursor once even when the first sample is already up.
#[derive(Default)]
pub(super) struct LinkState {
    since: Option<i64>,
    reported_down: Option<bool>,
}
impl LinkState {
    pub(super) async fn observe(
        &mut self,
        notifications: &Notifications,
        db: &Store,
        id: &str,
        name: &str,
        connected: bool,
        at: i64,
    ) -> Result<()> {
        if connected {
            self.since = None;
        } else if at.saturating_sub(*self.since.get_or_insert(at)) < 120 {
            return Ok(());
        }
        let down = !connected;
        if self.reported_down != Some(down) {
            let text = if down {
                "Нет связи больше 2 минут"
            } else {
                "Связь восстановлена"
            };
            notifications
                .incident(db, id, "agent", down, format!("{name} · {text}"), None)
                .await?;
            self.reported_down = Some(down);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn full_recipient_recovers_in_order_across_restart_without_duplicating_others()
    -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        db.save(
            "channels",
            &json!({"channels":{"webhook":{"enabled":true},"telegram":{"enabled":true}},
            "rules":{"edge":{"routes":{"urgent":["webhook","telegram"]}}}}),
        )
        .await?;
        db.run(|db| {
            for _ in 0..64 {
                enqueue(db, "webhook", "edge", "old", false)?;
            }
            Ok(())
        })
        .await?;
        let n = Notifications::default();
        let mut link = LinkState::default();
        for at in [0, 119] {
            link.observe(&n, &db, "edge", "Edge", false, at).await?;
        }
        assert!(
            db.load::<Cursor>("incident:telegram:edge:agent")
                .await?
                .is_none()
        );
        for at in [120, 140] {
            link.observe(&n, &db, "edge", "Edge", false, at).await?;
        }
        assert!(
            db.load::<Cursor>("incident:telegram:edge:agent")
                .await?
                .unwrap()
                .down
        );
        let n = Notifications::default();
        let mut link = LinkState::default();
        for at in [160, 180] {
            link.observe(&n, &db, "edge", "Edge", true, at).await?;
        }
        LinkState::default()
            .observe(&n, &db, "edge", "Edge", true, 200)
            .await?;
        db.run(|db|{
            let count=|channel:&str,state:&str|db.query_row("SELECT COUNT(*) FROM deliveries WHERE channel=?1 AND state=?2",params![channel,state],|r|r.get::<_,i64>(0));
            assert_eq!(count("telegram","waiting")?,1);
            assert_eq!(count("webhook","waiting")?,64);
            assert_eq!(count("webhook","deferred")?,2);
            db.execute("UPDATE deliveries SET state='sent' WHERE message='old'",[])?;
            for channel in ["webhook","telegram"]{
                promote(db,channel)?;
                promote(db,channel)?;
                assert_eq!(count(channel,"waiting")?,1);
                assert_eq!(db.execute("UPDATE deliveries SET state='sent' WHERE channel=?1 AND state='waiting' AND message='Edge · Нет связи больше 2 минут'",[channel])?,1);
                promote(db,channel)?;
                assert_eq!(db.execute("UPDATE deliveries SET state='sent' WHERE channel=?1 AND state='waiting' AND message='Edge · Связь восстановлена'",[channel])?,1);
                assert_eq!(count(channel,"deferred")?,0);
            }
            Ok(())
        }).await?;
        Ok(())
    }

    #[tokio::test]
    async fn failed_notice_is_explained_and_the_probe_is_saved_with_its_queue() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        db.save(
            "channels",
            &json!({"channels":{"webhook":{"enabled":true}},
            "rules":{"edge":{"routes":{"urgent":["webhook"]}}}}),
        )
        .await?;
        let n = Notifications::default();
        for down in [true, false] {
            let text = if down { "outage" } else { "up" };
            n.incident(
                &db,
                "edge",
                "probe-1",
                down,
                text.into(),
                Some(("availability:1".into(), json!({"down":down}))),
            )
            .await?;
            assert_eq!(
                db.load::<Value>("availability:1").await?.unwrap()["down"],
                down
            );
        }
        db.run(|db|{
            assert_eq!(db.execute("UPDATE deliveries SET state='failed' WHERE message='outage' AND state='waiting'",[])?,1);
            promote(db,"webhook")?;
            let summary:String=db.query_row("SELECT message FROM deliveries WHERE state='waiting'",[],|r|r.get(0))?;
            assert!(summary.contains("не подтверждено")&&summary.ends_with("up"));
            Ok(())
        }).await
    }
}
