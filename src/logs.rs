//! Fan out a single reader per source. Readers live only until the last
//! subscription is dropped. Backpressure never expands a queue without bound.
use crate::broker::{Client, Task};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::{Mutex, broadcast},
};
const CHUNK: usize = 32 * 1024;
const TAIL: usize = 64 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub text: String,
    pub gap: bool,
    pub end: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_key: String,
}
impl Frame {
    pub fn failure(error: &anyhow::Error) -> Self {
        let mut frame = Self::end();
        let raw = error.to_string();
        frame.error = raw.chars().take(256).collect();
        if raw == frame.error
            && let Some(message) = crate::problem::presentation(error)
            && message.args == serde_json::json!({})
            && let Some(known) = crate::language::Msg::known(message.key)
        {
            frame.error_key = known.0.into();
        }
        frame
    }

    pub fn localize_error(&mut self, language: crate::language::Language) {
        if self.end
            && !self.error.is_empty()
            && let Some(message) = crate::language::Msg::known(&self.error_key)
        {
            let text = message.presentation().render(language);
            if text.chars().count() <= 256 {
                self.error = text;
                return;
            }
        }
        self.error_key.clear()
    }

    pub fn gap() -> Self {
        Self {
            text: String::new(),
            gap: true,
            end: false,
            error: String::new(),
            error_key: String::new(),
        }
    }
    pub fn end() -> Self {
        Self {
            text: String::new(),
            gap: false,
            end: true,
            error: String::new(),
            error_key: String::new(),
        }
    }
}
struct Source {
    sender: broadcast::Sender<Arc<Frame>>,
    tail: std::sync::Mutex<VecDeque<Arc<Frame>>>,
}
pub struct Reader {
    queued: VecDeque<Arc<Frame>>,
    rx: broadcast::Receiver<Arc<Frame>>,
}
impl Reader {
    pub async fn next(&mut self) -> Option<Arc<Frame>> {
        if let Some(first) = self.queued.pop_front() {
            return Some(first);
        }
        match self.rx.recv().await {
            Ok(item) => Some(item),
            Err(broadcast::error::RecvError::Lagged(_)) => Some(Arc::new(Frame::gap())),
            Err(_) => None,
        }
    }
}
#[derive(Clone)]
pub struct Logs {
    active: Arc<Mutex<HashMap<String, Weak<Source>>>>,
    history: Arc<tokio::sync::Semaphore>,
}
const LIVE_LIMIT: usize = 4;
impl Default for Logs {
    fn default() -> Self {
        Self {
            active: Default::default(),
            history: Arc::new(tokio::sync::Semaphore::new(3)),
        }
    }
}
impl Logs {
    pub(crate) async fn free(&self) -> usize {
        let mut sources = self.active.lock().await;
        sources.retain(|_, src| src.upgrade().is_some_and(|s| s.sender.receiver_count() > 0));
        LIVE_LIMIT.saturating_sub(sources.len())
    }
    pub(crate) async fn history(
        &self,
        client: &Client,
        target: String,
        period: i64,
        at: Option<i64>,
    ) -> Result<serde_json::Value> {
        ensure!(
            matches!(period, 900 | 3600 | 21600 | 86400),
            crate::language::Msg("server.ops.log_range")
        );
        let (from, to) = if let Some(at) = at {
            ensure!(
                (61..=crate::now() + 600).contains(&at),
                crate::language::Msg("server.ops.request_time")
            );
            (at - 60, at + 60)
        } else {
            let now = crate::now() + 1;
            (now - period, now)
        };
        let _slot = tokio::time::timeout(Duration::from_secs(12), self.history.acquire()).await??;
        let mut result = client.run(Task::LogHistory { target, from, to }).await?;
        result["free"] = serde_json::json!(self.free().await);
        Ok(result)
    }
    pub async fn subscribe(&self, client: &Client, target: &str) -> Result<Reader> {
        self.open(
            target,
            async {
                ensure!(
                    client
                        .run(Task::CheckLog {
                            target: target.into()
                        })
                        .await?
                        == true,
                    crate::language::Msg("server.ops.log_access")
                );
                Ok(())
            },
            async {
                let (_, s) = client
                    .open(Task::Logs {
                        target: target.to_owned(),
                    })
                    .await?;
                Ok(s)
            },
        )
        .await
    }
    async fn open<R: AsyncRead + Send + Unpin + 'static>(
        &self,
        key: &str,
        check: impl Future<Output = Result<()>>,
        start: impl Future<Output = Result<R>>,
    ) -> Result<Reader> {
        let mut sources = self.active.lock().await;
        sources.retain(|_, src| src.upgrade().is_some_and(|s| s.sender.receiver_count() > 0));
        if let Some(src) = sources.get(key).and_then(Weak::upgrade)
            && src.sender.receiver_count() > 0
        {
            // Reusing a live stream must not bypass a newly narrowed policy.
            tokio::time::timeout(Duration::from_secs(8), check).await??;
            let history = src.tail.lock().unwrap();
            let rx = src.sender.subscribe();
            return Ok(Reader {
                queued: history.clone(),
                rx,
            });
        }
        ensure!(
            sources.len() < LIVE_LIMIT,
            crate::language::Msg("server.ops.four_logs")
        );
        let input = tokio::time::timeout(Duration::from_secs(8), start).await??;
        let (sender, rx) = broadcast::channel(16);
        let source = Arc::new(Source {
            sender,
            tail: Default::default(),
        });
        sources.insert(key.into(), Arc::downgrade(&source));
        tokio::spawn(pump(input, source));
        Ok(Reader {
            queued: VecDeque::new(),
            rx,
        })
    }
}
fn post(src: &Source, frame: Frame) {
    let frame = Arc::new(frame);
    let mut tail = src.tail.lock().unwrap();
    tail.push_back(frame.clone());
    while tail.len() > 16 || tail.iter().map(|f| f.text.len()).sum::<usize>() > TAIL {
        tail.pop_front();
    }
    let _ = src.sender.send(frame);
}
fn flush(src: &Source, buf: &mut Vec<u8>, finish: bool) {
    if buf.is_empty() {
        return;
    }
    let mut n = buf.len();
    if !finish
        && let Err(err) = std::str::from_utf8(buf)
        && err.error_len().is_none()
    {
        n = err.valid_up_to()
    }
    if n == 0 {
        return;
    }
    let text = String::from_utf8_lossy(&buf[..n]).to_string();
    buf.drain(..n);
    post(
        src,
        Frame {
            text,
            gap: false,
            end: false,
            error: String::new(),
            error_key: String::new(),
        },
    )
}
async fn pump<R: AsyncRead + Unpin>(mut r: R, src: Arc<Source>) {
    let mut bytes = vec![0u8; 8192];
    let mut batch = Vec::with_capacity(CHUNK);
    let mut deadline = tokio::time::Instant::now();
    loop {
        tokio::select! {
            biased;
            _=src.sender.closed()=>return,
            _=tokio::time::sleep_until(deadline),if !batch.is_empty()=>{
                flush(&src,&mut batch,false);
                deadline=tokio::time::Instant::now()+Duration::from_millis(250);
            }
            result=r.read(&mut bytes)=>match result{
                Ok(0)=>break,
                Ok(n)=>{
                    if batch.is_empty(){deadline=tokio::time::Instant::now()+Duration::from_millis(250)}
                    batch.extend_from_slice(&bytes[..n]);
                    if batch.len()>=CHUNK{flush(&src,&mut batch,false);}
                }
                Err(_)=>{post(&src,Frame::gap());break}
            }
        }
    }
    flush(&src, &mut batch, true);
    post(&src, Frame::end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    #[test]
    fn only_a_complete_fixed_failure_can_change_with_the_subscriber() -> Result<()> {
        let language = crate::language::resolve("panel", "de");
        let mut old: Frame = serde_json::from_value(
            serde_json::json!({"text":"","gap":false,"end":true,"error":"Сервис не найден"}),
        )?;
        old.localize_error(language);
        assert!(old.error_key.is_empty());
        assert_eq!(old.error, "Сервис не найден");
        for key in [
            "server.future.missing",
            "server.field.required",
            "action.cancel",
        ] {
            old.error_key = key.into();
            old.localize_error(language);
            assert!(old.error_key.is_empty());
            assert_eq!(old.error, "Сервис не найден");
        }
        let mut raw = Frame::gap();
        raw.error_key = "server.ops.service_missing".into();
        raw.text = "Service not found".into();
        raw.localize_error(language);
        assert!(raw.error_key.is_empty());
        assert_eq!(raw.text, "Service not found");
        let long = Frame::failure(&anyhow::Error::msg("д".repeat(300)));
        assert_eq!(long.error.chars().count(), 256);
        assert!(long.error_key.is_empty());
        let field = Frame::failure(
            &crate::language::Text {
                key: "server.field.required",
                args: serde_json::json!({"key":"field"}),
            }
            .into(),
        );
        assert!(field.error_key.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn shared_log_reader_closes_after_last_subscriber() -> Result<()> {
        let pool = Logs::default();
        for _ in 0..100 {
            let (mut output, source) = tokio::io::duplex(128);
            let first = pool
                .open("svc", async { panic!("no cached stream") }, async {
                    Ok(source)
                })
                .await?;
            assert!(
                pool.open::<tokio::io::DuplexStream>(
                    "svc",
                    async { anyhow::bail!("permission changed") },
                    async { panic!("do not restart the reader") }
                )
                .await
                .is_err()
            );
            let second = pool
                .open::<tokio::io::DuplexStream>("svc", async { Ok(()) }, async {
                    panic!("duplicate reader")
                })
                .await?;
            let third = pool
                .open::<tokio::io::DuplexStream>("svc", async { Ok(()) }, async {
                    panic!("duplicate reader")
                })
                .await?;
            output.write_all(b"message\n").await?;
            drop(third);
            drop(second);
            drop(first);
            let mut buf = [0u8; 1];
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(1), output.read(&mut buf)).await??,
                0
            );
        }
        Ok(())
    }
    #[tokio::test]
    async fn capacity_reports_distinct_live_sources_and_returns_all_slots() -> Result<()> {
        let pool = Logs::default();
        for size in [0, 1, 3, 4, 5, 6, 20] {
            let mut active = vec![];
            let mut writers = vec![];
            for id in 0..size {
                let (w, r) = tokio::io::duplex(128);
                let found = pool
                    .open(&format!("source-{id}"), async { Ok(()) }, async { Ok(r) })
                    .await;
                assert_eq!(found.is_ok(), id < 4);
                if let Ok(reader) = found {
                    active.push(reader);
                    writers.push(w);
                }
            }
            assert_eq!(pool.free().await, 4 - size.min(4));
            if size > 0 {
                let shared = pool
                    .open::<tokio::io::DuplexStream>("source-0", async { Ok(()) }, async {
                        panic!("duplicate")
                    })
                    .await?;
                assert_eq!(pool.free().await, 4 - size.min(4));
                drop(shared);
            }
            drop(active);
            assert_eq!(pool.free().await, 4);
        }
        Ok(())
    }

    #[tokio::test]
    async fn slow_viewer_sees_gap_without_unbounded_buffer() -> Result<()> {
        let pool = Logs::default();
        let (mut w, r) = tokio::io::duplex(32768);
        let mut reader = pool.open("app", async { Ok(()) }, async { Ok(r) }).await?;
        for _ in 0..40 {
            w.write_all(&vec![b'a'; 32768]).await?;
        }
        drop(w);
        tokio::task::yield_now().await;
        assert!(reader.next().await.unwrap().gap);
        Ok(())
    }
}
