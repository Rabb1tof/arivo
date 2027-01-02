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
    message: Content<'_>,
) -> Result<()> {
    let key = format!("incident:{channel}:{node}:{source}");
    let cursor = crate::store::get::<Cursor>(db, &key)?.unwrap_or_default();
    if cursor.down == down {
        return Ok(());
    }
    let (language, zone) = locales::preferences(db, channel)?;
    let message = message.render(language, &DisplayClock::new(&zone), db, node);
    let prior_state = prior(db, cursor.last)?;
    let blocked = matches!(prior_state.as_deref(), Some("waiting" | "deferred"));
    let message = if !down && !blocked && prior_state.as_deref() != Some("sent") {
        language.format("delivery.resolved", &json!({"message":message}))
    } else {
        message
    };
    let id = if blocked || !queue_has_room(db, channel)? {
        // A flapping source keeps the first and latest deferred packet.
        // Supersede an intermediate state with a new ID, never rewrite its
        // timestamp, language or text under an existing delivery ID.
        let mut predecessor = cursor.last;
        let mut message = message;
        if prior_state.as_deref() == Some("deferred")
            && let Some(parent) =
                crate::store::get::<i64>(db, &format!("incident-parent:{}", cursor.last))?
            && prior(db, parent)?.as_deref() == Some("deferred")
        {
            db.execute(
                "UPDATE deliveries SET state='cancelled' WHERE id=?1 AND state='deferred'",
                [cursor.last],
            )?;
            db.execute("DELETE FROM kv WHERE k IN ('incident-parent:'||?1,'incident-topic:'||?1,'incident-warning:'||?1)",[cursor.last])?;
            prune_deliveries(db)?;
            predecessor = parent;
            message = language.format("delivery.changed", &json!({"message":message}));
        }
        let id = insert_deferred(db, channel, node, &message)?;
        if source.starts_with("load-") {
            crate::store::put(db, &format!("incident-topic:{id}"), &"load")?;
        }
        if blocked {
            crate::store::put(db, &format!("incident-parent:{id}"), &predecessor)?;
        }
        id
    } else {
        enqueue(db, channel, node, &message, false)?;
        db.last_insert_rowid()
    };
    if blocked {
        let warning = language.format("delivery.unconfirmed", &json!({}));
        crate::store::put(
            db,
            &format!("incident-warning:{id}"),
            &format!("{warning} "),
        )?;
    }
    locales::remember(db, id, channel, language, &zone, None, None)?;
    crate::store::put(db, &key, &Cursor { down, last: id })
}

fn insert_deferred(db: &Connection, channel: &str, node: &str, message: &str) -> Result<i64> {
    check_message(message)?;
    db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(?1,?2,?3,?4,'deferred',?1,0)",params![now(),channel,node,message])?;
    Ok(db.last_insert_rowid())
}

fn deferred_urgent(db: &Connection, channel: &str, node: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT count(*) FROM deliveries d JOIN kv k ON k.k='incident-topic:'||d.id
        WHERE channel=?1 AND node=?2 AND state='deferred' AND json_extract(k.v,'$')='urgent'",
        params![channel, node],
        |r| r.get(0),
    )?)
}

// Once all 64 deferred slots are in use, keep just two bounded counters
// per configured server and destination. Never overwrite an earlier packet.
#[derive(Default, Serialize, Deserialize)]
struct Overflow {
    ssh: u64,
    other: u64,
}

fn overflow(db: &Connection, channel: &str, node: &str, ssh: u64) -> Result<()> {
    let key = format!("urgent-overflow:{channel}:{node}");
    let mut skipped = crate::store::get::<Overflow>(db, &key)?.unwrap_or_default();
    skipped.ssh = skipped.ssh.saturating_add(ssh);
    skipped.other = skipped.other.saturating_add(u64::from(ssh == 0));
    crate::store::put(db, &key, &skipped)
}

// One-off alerts cannot rely on another tick for the same period. Give
// each recipient bounded durable overflow, independent of probe transitions.
pub(super) fn defer_once(
    db: &Connection,
    channel: &str,
    node: &str,
    message: &str,
) -> Result<Option<i64>> {
    if deferred_urgent(db, channel, node)? >= 64 {
        overflow(db, channel, node, 0)?;
        Ok(None)
    } else {
        let id = insert_deferred(db, channel, node, message)?;
        crate::store::put(db, &format!("incident-topic:{id}"), &"urgent")?;
        Ok(Some(id))
    }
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
    message: Text,
    at: i64,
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
                crate::language::Msg("server.delivery.rules")
            );
            let report = ReportKind::Load(rule.minutes).at(at, message);
            for channel in routes.into_iter().flatten() {
                if cfg.channels.get(channel).is_some_and(|c| c.enabled) {
                    push(
                        &tx,
                        channel,
                        &node,
                        &format!("load-{index}"),
                        alarm,
                        report.content(),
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
        // The parent outcome is known only now. Use the warning frozen at
        // enqueue time, including if this build no longer ships its language.
        let key = format!("incident-warning:{id}");
        let prefix = if parent.is_some() && state.as_deref() != Some("sent") {
            crate::store::get::<String>(db, &key)?.unwrap_or_default()
        } else {
            String::new()
        };
        db.execute(
            "UPDATE deliveries SET state='waiting',due=?1,message=?2||message
            WHERE id=?3 AND state='deferred'",
            params![now(), prefix, id],
        )?;
        db.execute("DELETE FROM kv WHERE k=?1", [key])?;
        db.execute(
            "DELETE FROM kv WHERE k='incident-parent:'||?1 OR k='incident-topic:'||?1",
            [id],
        )?;
    } else {
        let prefix = format!("urgent-overflow:{channel}:");
        if let Some(key) = db
            .query_row(
                "SELECT k FROM kv WHERE k GLOB ?1 ORDER BY k LIMIT 1",
                [format!("{prefix}*")],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            let node = key
                .strip_prefix(&prefix)
                .ok_or(crate::language::Msg("server.delivery.destination"))?;
            let skipped = crate::store::get::<Overflow>(db, &key)?
                .ok_or(crate::language::Msg("server.delivery.queue"))?;
            let (language, zone) = locales::preferences(db, channel)?;
            let message = language.format(
                "delivery.overflow",
                &json!({"server":node,"ssh":skipped.ssh,"other":skipped.other}),
            );
            enqueue(db, channel, node, &message, false)?;
            locales::remember(
                db,
                db.last_insert_rowid(),
                channel,
                language,
                &zone,
                None,
                None,
            )?;
            db.execute("DELETE FROM kv WHERE k=?1", [key])?;
        }
    }
    Ok(())
}

impl Notifications {
    // Called inside the same transaction as the journal cursor and the
    // inbox. Never collapse earlier SSH packets into the last deferred row.
    pub(crate) fn enqueue_ssh_localized(
        db: &Connection,
        node: &str,
        packets: impl Fn(i64, Language, &DisplayClock) -> Result<Vec<SshPacket>>,
    ) -> Result<(Vec<String>, bool)> {
        let mut routes = Vec::new();
        let mut full = false;
        for dest in live_routes(db, node, "urgent")? {
            let route = destination(db, "urgent", &dest, node)?;
            let (language, zone) = locales::preferences(db, &dest)?;
            let messages = packets(route.since, language, &DisplayClock::new(&zone))?;
            if messages.is_empty() {
                continue;
            }
            for (i, packet) in messages.iter().enumerate() {
                let message = &packet.text;
                let id = if queue_has_room(db, &dest)? {
                    enqueue(db, &dest, node, message, false)?;
                    db.last_insert_rowid()
                } else if deferred_urgent(db, &dest, node)? < 64 {
                    defer_once(db, &dest, node, message)?
                        .ok_or(crate::language::Msg("server.delivery.queue"))?
                } else {
                    let skipped = messages[i..].iter().map(|row| row.events).sum();
                    overflow(db, &dest, node, skipped)?;
                    full = true;
                    break;
                };
                locales::remember(db, id, &dest, language, &zone, None, None)?;
            }
            routes.push(dest);
        }
        Ok((routes, full))
    }

    pub(crate) async fn incident(
        &self,
        db: &Store,
        node: &str,
        source: &str,
        down: bool,
        message: impl Into<Scheduled>,
        checkpoint: Option<(String, Value)>,
    ) -> Result<()> {
        let message = message.into();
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
                        push(&tx, channel, &node, &source, down, message.content())?;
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
            let message = Text {
                key: if down {
                    "delivery.offline"
                } else {
                    "delivery.online"
                },
                args: json!({"server":name}),
            };
            notifications
                .incident(
                    db,
                    id,
                    "agent",
                    down,
                    ReportKind::Agent.at(at, message),
                    None,
                )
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
    async fn replacing_a_route_drops_overflow_and_does_not_export_past_ssh_events() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let temp = tempfile::tempdir()?;
        let node = Node::new(db.clone(), temp.path().into(), None);
        let notify = Notifications::default();
        db.save(
            "channels",
            &json!({"channels":{"webhook":{"enabled":true,"secret":"https://example.invalid/a"}},
            "rules":{"local":{"routes":{"urgent":["webhook"]}}}}),
        )
        .await?;
        let cutoff = now();
        db.run(|db| overflow(db, "webhook", "local", 3)).await?;
        notify.call(&node,"channel-set",json!({"channel":"webhook","config":{"enabled":true,"secret":"https://example.invalid/b"}})).await?;
        db.run(move |db| {
            assert!(crate::store::get::<Overflow>(db, "urgent-overflow:webhook:local")?.is_none());
            let (routes, full) =
                Notifications::enqueue_ssh_localized(db, "local", |since, _, _| {
                    assert!(since > cutoff);
                    Ok(vec![])
                })?;
            assert!(routes.is_empty() && !full);
            promote(db, "webhook")?;
            assert_eq!(
                db.query_row("SELECT COUNT(*) FROM deliveries", [], |row| row
                    .get::<_, i64>(0))?,
                0
            );
            Ok(())
        })
        .await
    }

    #[tokio::test]
    async fn urgent_overflow_reports_counts_without_replacing_ssh_or_backup_packets() -> Result<()>
    {
        for ssh_first in [true, false] {
            let store = Store::open(std::path::Path::new(":memory:"))?;
            store
                .run(move |db| {
                    let db = &*db;
                    crate::store::put(
                        db,
                        "channels",
                        &json!({"channels":{"webhook":{"enabled":true}},
                "rules":{"local":{"routes":{"urgent":["webhook"]}}}}),
                    )?;
                    for _ in 0..64 {
                        enqueue(db, "webhook", "local", "pending", false)?;
                    }
                    for _ in 0..63 {
                        defer_once(db, "webhook", "local", "older")?;
                    }
                    let ssh = || {
                        Notifications::enqueue_ssh_localized(db, "local", |_, _, _| {
                            Ok(vec![SshPacket {
                                text: "SSH · one\ntwo\nthree\nReview".into(),
                                events: 3,
                            }])
                        })
                    };
                    if ssh_first {
                        assert!(!ssh()?.1);
                    }
                    defer_once(db, "webhook", "local", "Backup fault")?;
                    if !ssh_first {
                        assert!(ssh()?.1);
                    }
                    let kept = if ssh_first {
                        "SSH · one\ntwo\nthree\nReview"
                    } else {
                        "Backup fault"
                    };
                    assert_eq!(deferred_urgent(db, "webhook", "local")?, 64);
                    assert_eq!(
                        db.query_row(
                            "SELECT count(*) FROM deliveries WHERE state='deferred' AND message=?1",
                            [kept],
                            |row| row.get::<_, i64>(0)
                        )?,
                        1
                    );
                    for _ in 0..65 {
                        db.execute(
                            "UPDATE deliveries SET state='sent' WHERE state='waiting'",
                            [],
                        )?;
                        promote(db, "webhook")?;
                    }
                    let msg = db.query_row(
                        "SELECT message FROM deliveries WHERE state='waiting'",
                        [],
                        |row| row.get::<_, String>(0),
                    )?;
                    assert!(msg.contains("Open the log"));
                    let counts = if ssh_first {
                        "SSH events: 0. Other missed urgent messages: 1"
                    } else {
                        "SSH events: 3. Other missed urgent messages: 0"
                    };
                    assert!(msg.contains(counts), "{msg}");
                    assert!(
                        crate::store::get::<Overflow>(db, "urgent-overflow:webhook:local")?
                            .is_none()
                    );
                    Ok(())
                })
                .await?;
        }
        Ok(())
    }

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
                assert_eq!(db.execute("UPDATE deliveries SET state='sent' WHERE channel=?1 AND state='waiting' AND message=?2", params![channel,
                    "Edge · Disconnected for over 2 minutes\nTime  1970-01-01 00:02:00 UTC\n\nArivo is no longer receiving fresh readings. Under Servers, check the agent and its connection to the panel."] )?,1);
                promote(db,channel)?;
                assert_eq!(db.execute("UPDATE deliveries SET state='sent' WHERE channel=?1 AND state='waiting' AND message=?2", params![channel,
                    "Edge · Connection restored\nTime  1970-01-01 00:02:40 UTC\n\nThe agent is reporting again. Check the latest readings under Overview → Monitoring."] )?,1);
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
                text.to_owned(),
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
            assert!(summary.contains("not confirmed")&&summary.ends_with("up"));
            Ok(())
        }).await
    }
}
