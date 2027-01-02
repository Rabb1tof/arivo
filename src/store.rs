//! One SQLite connection shared by bounded blocking operations. No DB lock
//! crosses an await, including while a slow HTTP client consumes a response.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::now;

// The page is part of the event, independent of the language in which a
// reader opens it. It never grants access to the page or the target node.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UpdatePage {
    Panel,
    Templates,
    Security,
    System,
    Updates,
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    pending: Arc<Semaphore>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path)?;
        c.busy_timeout(Duration::from_secs(2))?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;
            PRAGMA cache_size=-256; PRAGMA mmap_size=0;
            PRAGMA wal_autocheckpoint=256; PRAGMA journal_size_limit=1048576;
            PRAGMA trusted_schema=OFF;",
        )?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(version <= 6, "Database is newer than this binary");
        if version == 0 {
            c.execute_batch(include_str!("../schema.sql"))?;
        }
        if version < 2 {
            c.execute_batch(include_str!("../migrations/002-deliveries.sql"))?;
        }
        if version < 3 {
            c.execute_batch(include_str!("../migrations/003-project-events.sql"))?;
        }
        if version < 4 {
            c.execute_batch(include_str!("../migrations/004-audit.sql"))?;
        }
        if version < 5 {
            c.execute_batch(include_str!("../migrations/005-requests.sql"))?;
        }
        if version < 6 {
            c.execute_batch(include_str!("../migrations/006-changes.sql"))?;
        }
        // Optional metadata leaves the v6 journal readable after rollback.
        // WITHOUT ROWID preserves last_insert_rowid for transactional writers.
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS event_text (
                event_id INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
                meta TEXT NOT NULL
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS delivery_text (
                delivery_id INTEGER PRIMARY KEY REFERENCES deliveries(id) ON DELETE CASCADE,
                language TEXT NOT NULL,
                event_id INTEGER
            ) WITHOUT ROWID;",
        )?;
        // Partial indexes do not bloat unrelated settings. Receipt bodies and
        // keys remain unchanged so a past request cannot be executed twice.
        c.execute_batch(
            "CREATE INDEX IF NOT EXISTS receipt_recent
                ON kv(json_extract(v,'$.created') DESC,k) WHERE k GLOB 'receipt:*';
           CREATE INDEX IF NOT EXISTS receipt_by_actor
                ON kv(json_extract(v,'$.actor_id'),json_extract(v,'$.created') DESC,k)
                WHERE k GLOB 'receipt:*';
           CREATE INDEX IF NOT EXISTS receipt_pending
                ON kv(json_extract(v,'$.boot'),json_extract(v,'$.expires'))
                WHERE k GLOB 'receipt:*' AND json_extract(v,'$.state')='pending';",
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(c)),
            pending: Arc::new(Semaphore::new(32)),
        })
    }

    #[cfg(test)]
    pub(crate) fn occupy_queue(&self) -> Result<OwnedSemaphorePermit> {
        Ok(self.pending.clone().try_acquire_many_owned(32)?)
    }

    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .pending
            .clone()
            .try_acquire_owned()
            .map_err(|e| crate::language::Msg("server.installer.db_queue").because(e))?;
        self.with_permit(permit, f).await
    }

    // The operation has already run. Wait for a normal slot rather than
    // dropping its result if unrelated reads have filled the queue.
    pub(crate) async fn finish_write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self.pending.clone().acquire_owned().await?;
        self.with_permit(permit, f).await
    }

    pub(crate) async fn finish_operation(
        &self,
        id: String,
        fingerprint: String,
        record: Value,
    ) -> Result<()> {
        self.finish_write(move |c| {
            ensure!(
                c.execute(
                    "UPDATE operations SET result=? WHERE id=? AND fingerprint=? AND result IS NULL",
                    params![record.to_string(), id, fingerprint],
                )? == 1,
                crate::language::Msg("server.installer.job_result")
            );
            Ok(())
        })
        .await
    }

    async fn with_permit<T: Send + 'static>(
        &self,
        permit: OwnedSemaphorePermit,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let _slot = permit;
            let mut connection = db
                .lock()
                .map_err(|_| crate::language::Msg("server.store.unavailable"))?;
            f(&mut connection)
        })
        .await?
    }

    pub async fn load<T: DeserializeOwned + Send + 'static>(&self, key: &str) -> Result<Option<T>> {
        let key = key.to_owned();
        self.run(move |c| get(c, &key)).await
    }
    pub async fn save(&self, key: &str, value: &impl Serialize) -> Result<()> {
        let key = key.to_owned();
        let data = serde_json::to_string(value)?;
        self.run(move |c| {
            put_raw(c, &key, &data)?;
            Ok(())
        })
        .await
    }
    pub async fn delete(&self, key: &str) -> Result<()> {
        let key = key.to_owned();
        self.run(move |c| {
            c.execute("DELETE FROM kv WHERE k=?1", [key])?;
            Ok(())
        })
        .await
    }
    pub async fn list<T: DeserializeOwned + Send + 'static>(&self, prefix: &str) -> Result<Vec<T>> {
        let prefix = prefix.to_string() + "%";
        self.run(move |c| {
            let mut s = c.prepare("SELECT v FROM kv WHERE k LIKE ?1 ORDER BY k")?;
            let result = s.query_map([prefix], |r| r.get::<_, String>(0))?;
            result.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
        })
        .await
    }

    #[cfg(test)]
    pub async fn audit(&self, category: &str, message: impl Into<String>) -> Result<()> {
        self.record(category, None, message).await
    }

    // Persist the recovery time and system actor. The request discovering
    // these events may come from a different owner session or an observer.
    pub(crate) async fn import_rollbacks(
        &self,
        rows: Vec<crate::netchange::Rollback>,
    ) -> Result<Vec<String>> {
        self.run(move|c|{
            let tx=c.transaction()?;
            let mut ids=Vec::new();
            let method = crate::language::Msg("server.trace.network_recovery");
            for row in rows {
                let inserted=tx.execute(
                    "INSERT INTO events(ts,kind,message,target,actor,outcome,method)
                     SELECT ?1,'network',?2,?3,'system','done',?4
                     WHERE NOT EXISTS (SELECT 1 FROM events WHERE target=?3 AND kind='network' AND actor='system')",
                    params![row.time,row.summary,format!("network-rollback:{}",row.id),method.english()]
                )?;
                if inserted == 1 {
                    let presentation=row.presentation.as_ref().and_then(crate::language::Text::from_server)
                        .unwrap_or_else(|| crate::language::Text::original(row.summary));
                    let meta=json!({"presentation":presentation,"labels":{"method":method.0}});
                    tx.execute("INSERT INTO event_text(event_id,meta) VALUES(last_insert_rowid(),?)",[meta.to_string()])?;
                }
                ids.push(row.id);
            }
            tx.execute("DELETE FROM events WHERE id<=(SELECT max(id) FROM events)-4096 OR ts<?1",
                [now()-90*86400])?;
            tx.commit()?;
            Ok(ids)
        }).await
    }

    // Legacy fixtures deliberately create pre-catalog update records.
    #[cfg(test)]
    pub(crate) async fn audit_update(
        &self,
        page: UpdatePage,
        message: impl Into<String>,
    ) -> Result<()> {
        self.record_update(page, None, message, Value::Null).await
    }

    #[cfg(test)]
    pub(crate) async fn record_update(
        &self,
        page: UpdatePage,
        subject: Option<(&str, &'static str, &'static str)>,
        message: impl Into<String>,
        changes: Value,
    ) -> Result<()> {
        let write = Self::update_writer(page, subject, message.into(), changes);
        self.run(move |c| write(c)).await
    }

    #[cfg(test)]
    pub(crate) fn update_writer(
        page: UpdatePage,
        subject: Option<(&str, &'static str, &'static str)>,
        message: String,
        changes: Value,
    ) -> impl FnOnce(&Connection) -> Result<()> + Send + 'static + use<> {
        Self::write_event(
            "update",
            subject,
            message,
            changes,
            json!({"destination":page}),
        )
    }

    pub(crate) fn announcement_writer(
        page: UpdatePage,
        subject: Option<(&str, &'static str, &'static str)>,
        text: &crate::language::Text,
    ) -> impl FnOnce(&Connection) -> Result<()> + Send + 'static + use<> {
        Self::write_event(
            "update",
            subject,
            text.render(crate::language::resolve("panel", "en")),
            Value::Null,
            json!({"destination":page,"presentation":text}),
        )
    }

    pub(crate) fn text_writer(
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        text: crate::language::Text,
        changes: Value,
    ) -> impl FnOnce(&Connection) -> Result<()> + Send + 'static + use<> {
        Self::write_event(
            category,
            subject,
            text.render(crate::language::resolve("panel", "en")),
            changes,
            json!({"presentation":text}),
        )
    }

    pub(crate) async fn record_text(
        &self,
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        text: impl Into<crate::language::Text>,
    ) -> Result<()> {
        self.record_change_text(category, subject, text, Value::Null)
            .await
    }

    #[cfg(test)]
    pub(crate) fn event_writer(
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        message: String,
        changes: Value,
    ) -> impl FnOnce(&Connection) -> Result<()> + Send + 'static + use<> {
        Self::write_event(category, subject, message, changes, Value::Null)
    }

    #[cfg(test)]
    pub async fn record(
        &self,
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        message: impl Into<String>,
    ) -> Result<()> {
        self.record_change(category, subject, message, Value::Null)
            .await
    }

    pub(crate) async fn record_change_text(
        &self,
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        message: impl Into<crate::language::Text>,
        changes: Value,
    ) -> Result<()> {
        let write = Self::text_writer(category, subject, message.into(), changes);
        self.run(move |c| write(c)).await
    }

    #[cfg(test)]
    pub(crate) async fn record_change(
        &self,
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        message: impl Into<String>,
        changes: Value,
    ) -> Result<()> {
        let write = Self::event_writer(category, subject, message.into(), changes);
        self.run(move |c| write(c)).await
    }

    // Capture the same trace fields and retention policy for events added
    // inside an existing transaction. No database lock crosses an await.
    pub(crate) fn write_event(
        category: &str,
        subject: Option<(&str, &'static str, &'static str)>,
        message: String,
        changes: Value,
        mut metadata: Value,
    ) -> impl FnOnce(&Connection) -> Result<()> + Send + 'static + use<> {
        let change = (!changes.is_null())
            .then(|| changes.to_string())
            .filter(|s| s.len() <= 12 * 1024);
        let (target, actor, outcome) = subject.map_or((None, None, None), |(id, who, state)| {
            (Some(id.to_owned()), Some(who), Some(state))
        });
        let (kind, what) = (category.to_owned(), message);
        let trace = if actor == Some("observed") {
            crate::trace::Trace::default()
        } else {
            crate::trace::Trace::current()
        };
        trace.add_labels(&mut metadata);
        let metadata = (!metadata.is_null()).then(|| metadata.to_string());
        let actor = actor.or(trace.login.as_ref().map(|_| "owner"));
        let outcome = outcome.or_else(|| {
            actor.map(|_| {
                if category == "error" {
                    "failed"
                } else {
                    "done"
                }
            })
        });
        move |c| {
            let tx = (metadata.is_some() && c.is_autocommit())
                .then(|| c.unchecked_transaction())
                .transpose()?;
            c.execute(
                "INSERT INTO events(ts,kind,message,target,actor,outcome,ip,login,client,method,reason,changes)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![now(),kind,what.chars().take(640).collect::<String>(),target,actor,outcome,
                    trace.ip.map(|ip|ip.to_string()),trace.login,trace.client,trace.method,trace.reason,change],
            )?;
            if let Some(meta) = metadata {
                c.execute(
                    "INSERT INTO event_text(event_id,meta) VALUES(last_insert_rowid(),?)",
                    [meta],
                )?;
            }
            // Event count and age both bound storage, even during an incident.
            if c.last_insert_rowid() % 64 == 0 {
                c.execute(
                    "DELETE FROM events WHERE id<=?1 OR ts<?2",
                    params![c.last_insert_rowid() - 4096, now() - 90 * 86400],
                )?;
            }
            if let Some(tx) = tx {
                tx.commit()?;
            }
            Ok(())
        }
    }

    pub async fn events(&self, kind: Option<String>, count: u32) -> Result<Vec<Value>> {
        self.event_list(kind, None, count, None).await
    }
    pub async fn security_summary(&self) -> Result<Value> {
        self.run(|c| {
            let mut query=c.prepare_cached("SELECT
                COUNT(*) FILTER(WHERE outcome='done' OR (outcome IS NULL AND message LIKE 'Вход владельца%')),
                COUNT(*) FILTER(WHERE outcome='failed' OR (outcome IS NULL AND message LIKE 'Неудачная попытка%')),
                MAX(ts)
                FROM events WHERE kind='security' AND ts>=?1 AND
                  (target='login' OR (target IS NULL AND (message LIKE 'Вход владельца%' OR message LIKE 'Неудачная попытка%')))")?;
            Ok(query.query_row([now()-86400],|row|Ok(json!({
                "accepted":row.get::<_,u32>(0)?,
                "denied":row.get::<_,u32>(1)?,
                "latest":row.get::<_,Option<i64>>(2)?
            })))?)
        }).await
    }
    pub async fn event_list(
        &self,
        kind: Option<String>,
        target: Option<String>,
        count: u32,
        after: Option<i64>,
    ) -> Result<Vec<Value>> {
        self.run(move |c| {
            // Advance from the oldest unread row, retaining newest-first API order.
            let order = if after.is_some() { "ASC" } else { "DESC" };
            let mut s = c.prepare_cached(&format!(
                "SELECT id,ts,kind,message,target,actor,outcome,ip,login,client,method,reason,
                    meta
                    FROM events LEFT JOIN event_text ON event_id=events.id
                WHERE id>?4 AND (?1 IS NULL OR kind=?1) AND (?2 IS NULL OR target=?2)
                ORDER BY id {order} LIMIT ?3",
            ))?;
            let rows = s.query_map(params![kind, target, count.clamp(1, 500), after.unwrap_or(0)], |r| {
                Ok(with_event_text(json!({
                    "id":r.get::<_,i64>(0)?,"ts":r.get::<_,i64>(1)?,
                    "kind":r.get::<_,String>(2)?,"message":r.get::<_,String>(3)?,
                    "target":r.get::<_,Option<String>>(4)?, "actor":r.get::<_,Option<String>>(5)?,
                    "outcome":r.get::<_,Option<String>>(6)?,
                    "ip":r.get::<_,Option<String>>(7)?,"login":r.get::<_,Option<String>>(8)?,
                    "client":r.get::<_,Option<String>>(9)?,"method":r.get::<_,Option<String>>(10)?,
                    "reason":r.get::<_,Option<String>>(11)?
                }),event_metadata(r,12)?))
            })?;
            let mut page = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            if after.is_some() {
                page.reverse();
            }
            Ok(page)
        })
        .await
    }
}

// SQLite can store non-UTF-8 bytes in a TEXT column. A malformed optional
// caption must not stall the notification cursor or hide the original event.
pub(crate) fn event_metadata(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<Option<String>> {
    Ok(row.get_ref(index)?.as_str().ok().map(str::to_owned))
}

// Optional metadata may be missing, unreadable, or come from a newer build.
// Keep routing and private metadata out of the public presentation object.
pub(crate) fn presentation(raw: Option<String>) -> Option<Value> {
    let value: Value = serde_json::from_str(&raw?).ok()?;
    public_caption(&value)
}

pub(crate) fn with_event_text(mut row: Value, raw: Option<String>) -> Value {
    let meta = raw
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_default();
    row["presentation"] = public_caption(&meta).unwrap_or_default();
    for field in ["method", "reason", "client"] {
        if row[field].is_string()
            && let Some(key) = meta["labels"][field].as_str()
            && crate::trace::Trace::label_allowed(field, key)
            && let Some(label) = crate::language::Msg::known(key)
        {
            row["labels"][field] = json!(label.0);
        }
    }
    if row["reason"].is_string()
        && let Some(text) = crate::trace::port_reason(&meta["reason_presentation"])
    {
        row["reason_presentation"] = json!(text);
    }
    // Only a read hint. The export path rechecks access to the actual instance.
    if row["kind"] == "error" && meta.get("build_log").is_some() {
        row["build_log"] = json!(meta["build_log"] == true);
    }
    row
}

// Render a copy only after filtering records for the caller. Keep the
// original strings intact for clients that compare evidence across reads.
pub(crate) fn present(action: &str, data: &mut Value) {
    if action == "cleanup-policy" {
        if let Some(last) = data.pointer_mut("/schedule/last")
            && let Some(text) = crate::language::Text::from_server(&last["presentation"])
        {
            last["display"] = json!({"message":text.to_string()});
        }
    } else if action == "cleanup-preview" {
        for row in data
            .get_mut("items")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(text) = crate::language::Text::from_server(&row["labels"]["name"]) {
                row["display"] = json!({"name":text.to_string()});
            }
        }
    }
    let rows = match action {
        "cleanup-policy" => data.get_mut("events").and_then(Value::as_array_mut),
        "events" => data.as_array_mut(),
        "timeline" | "security" => data.get_mut("items").and_then(Value::as_array_mut),
        _ => None,
    };
    for row in rows.into_iter().flatten() {
        let mut display = Value::Null;
        if let Some(text) = crate::language::Text::from_server(&row["presentation"]) {
            display["message"] = json!(text.to_string());
        }
        for field in ["method", "reason", "client"] {
            if row[field].is_string()
                && let Some(key) = row["labels"][field].as_str()
                && crate::trace::Trace::label_allowed(field, key)
                && let Some(text) = crate::language::Msg::known(key)
            {
                display[field] = json!(text.to_string());
            }
        }
        if row["reason"].is_string()
            && let Some(text) = crate::trace::port_reason(&row["reason_presentation"])
        {
            display["reason"] = json!(text.to_string());
        }
        if !display.is_null() {
            row["display"] = display;
        }
    }
}

fn public_caption(value: &Value) -> Option<Value> {
    let text = value.get("presentation")?;
    let key = text.get("key")?.as_str()?;
    let args = text.get("args")?.as_object()?;
    Some(json!({"key":key,"args":args}))
}

pub fn get<T: DeserializeOwned>(c: &Connection, key: &str) -> Result<Option<T>> {
    let raw = c
        .query_row("SELECT v FROM kv WHERE k=?1", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    raw.map(|s| serde_json::from_str(&s).map_err(Into::into))
        .transpose()
}
pub fn put(c: &Connection, key: &str, value: &impl Serialize) -> Result<()> {
    put_raw(c, key, &serde_json::to_string(value)?)
}
fn put_raw(c: &Connection, key: &str, data: &str) -> Result<()> {
    c.execute(
        "INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        params![key, data],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn localized_audit_preserves_evidence_and_updates_metadata_atomically() -> Result<()> {
        use crate::language::{Msg, resolve};
        use crate::trace::Trace;
        let home = tempfile::tempdir()?;
        let path = home.path().join("audit.db");
        let store = Store::open(&path)?;
        store.audit("security", "Original · owner").await?;
        Trace::from_peer(None, "unclassified fixture")
            .scope(async {
                Trace::known_method(Msg("server.trace.password"));
                Trace::known_reason(Msg("server.trace.password_ok"));
                store
                    .record_text(
                        "security",
                        Some(("login", "owner", "done")),
                        Msg("server.audit.password"),
                    )
                    .await?;
                Trace::method("API");
                Trace::reason("Operator supplied detail");
                store.audit("security", "Other").await?;
                store
                    .record("security", Some(("login", "observed", "done")), "Observed")
                    .await?;
                Ok::<_, anyhow::Error>(())
            })
            .await?;
        drop(store);
        let store = Store::open(&path)?;
        let rows = json!(store.events(None, 4).await?);
        assert!(rows[0].get("labels").is_none());
        assert_eq!(rows[1]["labels"], json!({"client":"server.trace.other"}));
        assert_eq!(rows[1]["reason"], "Operator supplied detail");
        assert_eq!(rows[2]["reason"], "Password confirmed");
        let mut copy = rows.clone();
        resolve("panel", "de")
            .scope(async { present("events", &mut copy) })
            .await;
        assert_eq!(
            copy[2]["display"],
            json!({"message":"Passwort des Eigentümers geändert","method":"Passwort",
            "reason":"Passwort bestätigt","client":"Anderer Client"})
        );
        assert!(copy[3].get("display").is_none());
        assert_eq!(copy[3]["message"], "Original · owner");
        assert_eq!(
            store.events(None, 4).await?,
            rows.as_array().unwrap().clone()
        );
        store.run(|db|{
            db.execute_batch("CREATE TRIGGER reject_note BEFORE INSERT ON event_text BEGIN SELECT RAISE(FAIL,'fixture'); END;")?;
            Ok(())
        }).await?;
        assert!(
            store
                .record_text("security", None, Msg("server.audit.logout"))
                .await
                .is_err()
        );
        assert_eq!(store.events(None, 10).await?.len(), 4);
        Ok(())
    }

    #[tokio::test]
    async fn update_destinations_follow_the_event_through_reopen_and_retention() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("journal.sqlite");
        let store = Store::open(&path)?;
        store.audit("update", "legacy").await?;
        store
            .run(|db| {
                let tx = db.transaction()?;
                Store::update_writer(
                    UpdatePage::Templates,
                    Some(("local", "check", "done")),
                    "Aktualisierung".to_owned(),
                    Value::Null,
                )(&tx)?;
                assert_eq!(tx.last_insert_rowid(), 2);
                tx.commit()?;
                Ok(())
            })
            .await?;
        drop(store);
        let store = Store::open(&path)?;
        store.audit_update(UpdatePage::Panel, "Same title").await?;
        store.run(|db|{
            let revision:i64=db.query_row("PRAGMA user_version",[],|row|row.get(0))?;
            assert_eq!(revision,6);
            let mut rows=db.prepare("SELECT events.id,json_extract(meta,'$.destination') FROM events LEFT JOIN event_text ON event_id=events.id ORDER BY events.id")?;
            let records=rows.query_map([],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,Option<String>>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(records,vec![(1,None),(2,Some("templates".into())),(3,Some("panel".into()))]);
            db.execute("DELETE FROM events WHERE id=2",[])?;
            assert_eq!(db.query_row("SELECT count(*) FROM event_text",[],|r|r.get::<_,i64>(0))?,1);
            db.execute_batch("CREATE TRIGGER reject_note BEFORE INSERT ON event_text BEGIN SELECT RAISE(FAIL,'fixture'); END;")?;
            Ok(())
        }).await?;
        assert!(
            store
                .audit_update(UpdatePage::System, "rollback")
                .await
                .is_err()
        );
        assert_eq!(store.events(None, 12).await?.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn operation_result_waits_for_a_slot_without_admitting_more_work() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        db.run(|c| {
            c.execute(
                "INSERT INTO operations(id,ts,fingerprint) VALUES('id',1,'hash')",
                [],
            )?;
            Ok(())
        })
        .await?;
        assert!(
            db.finish_operation("id".into(), "other".into(), json!({"ok":false}))
                .await
                .is_err()
        );
        let held = db.pending.clone().acquire_many_owned(32).await?;
        assert!(db.run(|_| Ok(())).await.is_err());
        let finish = db.finish_operation("id".into(), "hash".into(), json!({"ok":true}));
        tokio::pin!(finish);
        tokio::select! {
            biased;
            result = &mut finish => panic!("operation skipped the busy queue: {result:?}"),
            _ = std::future::ready(()) => (),
        }
        drop(held);
        tokio::time::timeout(Duration::from_secs(3), finish).await??;
        assert!(
            db.finish_operation("id".into(), "hash".into(), json!({"ok":false}))
                .await
                .is_err()
        );
        let result: String = db
            .run(|c| {
                Ok(
                    c.query_row("SELECT result FROM operations WHERE id='id'", [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .await?;
        assert_eq!(serde_json::from_str::<Value>(&result)?, json!({"ok":true}));
        Ok(())
    }

    #[tokio::test]
    async fn upgrade_preserves_legacy_events_and_filters_exact_subjects() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("legacy.sqlite");
        let db = Connection::open(&file)?;
        db.execute_batch(include_str!("../schema.sql"))?;
        db.execute_batch(include_str!("../migrations/002-deliveries.sql"))?;
        db.execute(
            "INSERT INTO events(ts,kind,message) VALUES(1,'deploy','app:dev')",
            [],
        )?;
        drop(db);
        let db = Store::open(&file)?;
        db.record("project", Some(("app:dev", "owner", "done")), "first")
            .await?;
        db.record(
            "project",
            Some(("app:development", "owner", "done")),
            "other",
        )
        .await?;
        db.record("deploy", Some(("app:dev", "git", "failed")), "second")
            .await?;
        let items = db
            .event_list(None, Some("app:dev".into()), 20, None)
            .await?;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["actor"], "git");
        assert_eq!(items[0]["outcome"], "failed");
        assert_eq!(items[1]["message"], "first");
        assert_eq!(db.events(None, 20).await?.len(), 4);
        assert!(db.events(Some("deploy".into()), 20).await?[1]["target"].is_null());
        Ok(())
    }
    #[tokio::test]
    async fn database_survives_restart_and_rejects_future_schema() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("arivo.sqlite");
        let s = Store::open(&file)?;
        s.save("config", &vec![1, 2]).await?;
        s.audit("service", "heartbeat").await?;
        drop(s);
        let s = Store::open(&file)?;
        assert_eq!(s.load::<Vec<u8>>("config").await?, Some(vec![1, 2]));
        assert_eq!(
            s.events(Some("service".into()), 20).await?[0]["message"],
            "heartbeat"
        );
        s.run(|c| Ok(c.execute_batch("PRAGMA user_version=101")?))
            .await?;
        drop(s);
        assert!(Store::open(&file).is_err());
        Ok(())
    }
}
