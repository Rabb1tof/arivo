//! Only the local, authenticated primary owner takes this path. A remote
//! connection or a live host graph never shares a cached response.
use super::{Batch, Metrics, Result, VecDeque, now, params};
use axum::body::Bytes;
use std::sync::{Arc, Weak};
use tokio::sync::Mutex;

#[derive(Clone)]
pub(crate) struct Encoded {
    pub body: Bytes,
    pub tag: String,
}

struct Revision {
    changes: (u64, i64),
    pending: Vec<Weak<Batch>>,
}

impl Revision {
    fn same(&self, next: &Self) -> bool {
        self.changes == next.changes
            && self.pending.len() == next.pending.len()
            && self
                .pending
                .iter()
                .zip(&next.pending)
                .all(|(a, b)| a.ptr_eq(b))
    }
}
struct Entry {
    series: String,
    range: i64,
    at: i64,
    valid_until: i64,
    revision: Revision,
    response: Encoded,
}

#[derive(Default, Clone)]
pub(super) struct Cache(Arc<Mutex<VecDeque<Entry>>>);

impl Metrics {
    async fn input_revision(&self) -> Result<Revision> {
        // The queue contains immutable batches. Weak identity also handles a
        // replacement of the same timestamp and never holds the sample buffer.
        let queued = self.pending.read().await;
        let pending = queued.iter().map(Arc::downgrade).collect();
        let changes = self
            .db
            .run(|conn| {
                let version =
                    conn.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))?;
                Ok((conn.total_changes(), version))
            })
            .await?;
        Ok(Revision { changes, pending })
    }

    async fn valid_until(&self, series: &str, range: i64, at: i64) -> Result<i64> {
        // Also handle non-aligned samples imported from older installations,
        // backfills and clocks moving forwards or backwards.
        let step = if range > 604800 { 3600 } else { 60 };
        let series = series.to_owned();
        let start = at - range;
        let mut until = (at / 60 + 1) * 60 - 1;
        if step == 60 {
            for b in self.pending.read().await.iter().filter(|b| b.ts >= start) {
                until = until.min(if b.ts <= at { b.ts + range } else { b.ts - 1 });
            }
        }
        self.db.run(move|conn|{
            let mut query=conn.prepare_cached("SELECT ts FROM samples WHERE series=?1 AND resolution=?2 AND ts>=?3 ORDER BY ts LIMIT 1")?;
            use rusqlite::OptionalExtension;
            let mut first=|since|query.query_row(params![series,step,since],|row| row.get::<_,i64>(0)).optional();
            if let Some(ts)=first(start)? {until=until.min(ts.saturating_add(range));}
            if let Some(ts)=first(at+1)? {until=until.min(ts-1);}
            Ok(until)
        }).await
    }

    pub(crate) async fn encoded(&self, series: &str, range: i64) -> Result<Encoded> {
        self.encoded_at(series, range, now()).await
    }

    async fn encoded_at(&self, series: &str, range: i64, at: i64) -> Result<Encoded> {
        let before = if range > 3600 || series != "host" {
            let revision = self.input_revision().await?;
            let cache = self.cache.0.lock().await;
            if let Some(hit) = cache.iter().find(|e| {
                e.series == series
                    && e.range == range
                    && (e.at..=e.valid_until).contains(&at)
                    && e.revision.same(&revision)
            }) {
                return Ok(hit.response.clone());
            }
            Some(revision)
        } else {
            None
        };
        let rows = self.history_at(series, range, at).await?;
        let body = Bytes::from(serde_json::to_vec(&rows)?);
        let tag = format!("\"{}\"", crate::util::digest(&body));
        let response = Encoded { body, tag };
        if let Some(revision) = before
            && response.body.len() <= 512 * 1024
        {
            let valid_until = self.valid_until(series, range, at).await?;
            if revision.same(&self.input_revision().await?) {
                let mut cache = self.cache.0.lock().await;
                cache.retain(|e| e.valid_until >= at && (e.series != series || e.range != range));
                if cache.len() >= 8 {
                    cache.pop_front();
                }
                cache.push_back(Entry {
                    at,
                    valid_until,
                    series: series.to_owned(),
                    range,
                    revision,
                    response: response.clone(),
                });
            }
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use rusqlite::Connection;
    #[tokio::test]
    async fn history_reuses_encoded_rows_only_until_a_time_or_data_boundary() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("series.db");
        let s = Metrics::new(Store::open(&path)?);
        let db = Connection::open(path)?;
        let at = 1730000040i64;
        let insert =
            "INSERT INTO samples(resolution,ts,series,cpu,elapsed) VALUES(60,?1,'demo',?2,60)";
        db.execute(insert, params![at - 86400 + 4, 10])?;
        db.execute(insert, params![at - 30, 20])?;
        db.execute(insert, params![at + 15, 30])?;
        let a = s.encoded_at("demo", 86400, at).await?;
        let b = s.encoded_at("demo", 86400, at + 1).await?;
        assert_eq!(a.body.as_ptr(), b.body.as_ptr());
        let aged = s.encoded_at("demo", 86400, at + 5).await?;
        assert_ne!(a.tag, aged.tag);
        let later = s.encoded_at("demo", 86400, at + 15).await?;
        assert_ne!(aged.tag, later.tag);
        db.execute(insert, params![at - 123, 40])?;
        let filled = s.encoded_at("demo", 86400, at + 16).await?;
        assert_ne!(later.tag, filled.tag);
        s.db.run(move |c| {
            c.execute(insert, params![at - 240, 50])?;
            Ok(())
        })
        .await?;
        let written = s.encoded_at("demo", 86400, at + 17).await?;
        assert_ne!(filled.tag, written.tag);
        let minute = s.encoded_at("demo", 86400, at + 60).await?;
        assert_ne!(written.body.as_ptr(), minute.body.as_ptr());
        let changed = s.encoded_at("demo", 86400, at + 59).await?;
        assert_ne!(minute.body.as_ptr(), changed.body.as_ptr());
        let initial = s.encoded_at("host", 60, at).await?;
        let next = s.encoded_at("host", 60, at).await?;
        assert_ne!(initial.body.as_ptr(), next.body.as_ptr());
        let queued = Arc::new(Batch {
            ts: at - 60,
            ..Default::default()
        });
        s.pending.write().await.push(queued);
        let queued = s.encoded_at("demo", 86400, at + 59).await?;
        assert_ne!(queued.body.as_ptr(), changed.body.as_ptr());
        s.flush().await?;
        let committed = s.encoded_at("demo", 86400, at + 59).await?;
        assert_ne!(committed.body.as_ptr(), queued.body.as_ptr());
        for i in 0..15 {
            s.encoded_at(&format!("service-{i}"), 86400, at).await?;
        }
        assert!(s.cache.0.lock().await.len() <= 8);
        Ok(())
    }
}
