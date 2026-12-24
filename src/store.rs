//! One SQLite connection shared by bounded blocking operations. No DB lock
//! crosses an await, including while a slow HTTP client consumes a response.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

use crate::now;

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
        ensure!(version <= 2, "Database is newer than this binary");
        if version == 0 {
            c.execute_batch(include_str!("../schema.sql"))?;
        }
        if version < 2 {
            c.execute_batch(include_str!("../migrations/002-deliveries.sql"))?;
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(c)),
            pending: Arc::new(Semaphore::new(32)),
        })
    }

    pub async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self
            .pending
            .clone()
            .try_acquire_owned()
            .context("Очередь базы данных заполнена")?;
        let db = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let _slot = permit;
            let mut connection = db
                .lock()
                .map_err(|_| anyhow::anyhow!("SQLite unavailable"))?;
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

    pub async fn audit(&self, category: &str, message: impl Into<String>) -> Result<()> {
        let (kind, what) = (category.to_owned(), message.into());
        self.run(move |c| {
            c.execute(
                "INSERT INTO events(ts,kind,message) VALUES (?1,?2,?3)",
                params![now(), kind, what.chars().take(640).collect::<String>()],
            )?;
            // Event count and age both bound storage, even during an incident.
            if c.last_insert_rowid() % 64 == 0 {
                c.execute(
                    "DELETE FROM events WHERE id<=?1 OR ts<?2",
                    params![c.last_insert_rowid() - 4096, now() - 90 * 86400],
                )?;
            }
            Ok(())
        })
        .await
    }

    pub async fn events(&self, kind: Option<String>, count: u32) -> Result<Vec<Value>> {
        self.run(move|c|{
            let mut s=c.prepare("SELECT id,ts,kind,message FROM events WHERE (?1 IS NULL OR kind=?1) ORDER BY id DESC LIMIT ?2")?;
            let rows=s.query_map(params![kind,count.clamp(1,500)],|r|Ok(json!({
                "id":r.get::<_,i64>(0)?,"ts":r.get::<_,i64>(1)?,
                "kind":r.get::<_,String>(2)?,"message":r.get::<_,String>(3)?
            })))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        }).await
    }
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
