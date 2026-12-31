//! Bound the on-disk input independently of the size of the SQLite history.
//! A writer may append while a batch is parsed. Never copy/truncate its tail.
use super::super::ProxyFilter;
use super::{CURSOR, Event, Route, enabled, headers, parse};
use crate::language::Msg;
use crate::util::write_atomic;
use anyhow::{Result, ensure};
use rustix::fs::{FallocateFlags, RenameFlags};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};

const LIMIT: u64 = 1024 * 1024;
const ROWS: usize = 400;
const LOSS: &str = "capture-gap";
const LEGACY: Msg = Msg("server.request.legacy");
const PREVIOUS: &str = "capture-previous";
const DELAYED: Msg = Msg("server.request.delayed");
const REPLACED: Msg = Msg("server.request.replaced");

fn same(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

pub(super) fn open(path: &Path) -> Result<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let dir = fs::symlink_metadata(
        path.parent()
            .ok_or(crate::language::Msg("server.request.proxy_dir"))?,
    )?;
    let meta = file.metadata()?;
    ensure!(
        dir.is_dir()
            && dir.uid() != 0
            && meta.uid() == dir.uid()
            && meta.nlink() == 1
            && meta.is_file(),
        crate::language::Msg("server.request.owner")
    );
    Ok(Some(file))
}

fn cursor(root: &Path, name: &str) -> Result<Vec<u64>> {
    let path = root.join(name);
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_slice(&crate::runtime::read_limited(
        &path, 256,
    )?)?)
}

fn offset(prior: &[u64], meta: &Metadata) -> (u64, u64) {
    match prior {
        [dev, ino, off, rest @ ..]
            if *dev == meta.dev()
                && *ino == meta.ino()
                && *off <= meta.len()
                && rest.first().is_none_or(|len| *len <= meta.len()) =>
        {
            (*off, 0)
        }
        // A drained sparse file is not evidence that unread data was lost.
        [_, _, off, rest @ ..] if rest.first().map_or(*off > 0, |len| *len > *off) => (0, 1),
        _ => (0, 0),
    }
}

#[derive(Default)]
struct Batch {
    events: Vec<Event>,
    missing: u64,
    bytes: u64,
    warning: Option<Msg>,
}

impl Batch {
    fn value(self, legacy: bool) -> Value {
        let messages = legacy
            .then_some(LEGACY)
            .into_iter()
            .chain(self.warning)
            .collect();
        super::super::Warning {
            messages,
            original: String::new(),
        }
        .attach(json!({"events":self.events,"missing":self.missing}))
    }

    fn take(
        &mut self,
        source: &Source<'_>,
        file: &mut File,
        checkpoint: &str,
        closed: bool,
    ) -> Result<bool> {
        let meta = file.metadata()?;
        let prior = cursor(source.root, checkpoint)?;
        let (mut pos, lost) = offset(&prior, &meta);
        // An unchanged unterminated tail on the old descriptor must not use
        // up every future batch while a new writer is already producing data.
        // A confirmed close still needs to account for the truncated row.
        if !closed
            && matches!(prior.as_slice(), [dev, ino, _, len, 1]
            if *dev==meta.dev() && *ino==meta.ino() && *len==meta.len())
        {
            return Ok(false);
        }
        let mut fragment = false;
        let mut missing = lost;
        if meta.len() - pos > LIMIT {
            pos = meta.len() - LIMIT;
            file.seek(SeekFrom::Start(pos - 1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            fragment = last[0] != b'\n';
            missing += 1;
        }
        let start = pos;
        file.seek(SeekFrom::Start(pos))?;
        let mut input = Vec::new();
        (&mut *file)
            .take((meta.len() - pos).min(LIMIT - self.bytes))
            .read_to_end(&mut input)?;
        let mut rows = Vec::new();
        let mut partial = false;
        let with_header = headers(source.root);
        let legacy = source.legacy();
        for line in input.split_inclusive(|v| *v == b'\n') {
            if !line.ends_with(b"\n") {
                // Only a sealed generation can no longer finish its last line.
                if start + input.len() as u64 == meta.len() {
                    if closed {
                        pos = meta.len();
                        missing += 1;
                    } else {
                        partial = true;
                    }
                }
                break;
            }
            if legacy {
                // Old configurations intentionally stay active until a user
                // accepts a restart. Drain private metadata even in that state.
                missing += u64::from(!fragment);
            } else if !fragment
                && let Some(e) = std::str::from_utf8(line)
                    .ok()
                    .and_then(|line| parse(line, source.all, with_header, source.config))
                && source.filter.is_none_or(|f| f.accepts(&e))
            {
                if self.events.len() + rows.len() == ROWS {
                    break;
                }
                rows.push(e);
            }
            fragment = false;
            pos += line.len() as u64;
        }
        let mut end = file.metadata()?.len();
        if source.config.is_null() && pos != 0 && pos == end {
            // Caddy has its own rotation. Do not insert a cursor fsync
            // between its final size check and clearing a drained file.
            file.set_len(0)?;
            pos = 0;
            end = 0;
        }
        if !input.is_empty() || missing != 0 {
            // Commit the offset before reclaiming completed Traefik records.
            write_atomic(
                &source.root.join(checkpoint),
                serde_json::to_vec(&(
                    meta.dev(),
                    meta.ino(),
                    pos,
                    end,
                    u64::from(partial && end == meta.len()),
                ))?,
                0o600,
            )?;
        }
        self.missing += missing;
        self.events.extend(rows);
        self.bytes += input.len() as u64;
        if !source.config.is_null() && pos > 0 && !closed && (!input.is_empty() || lost != 0) {
            // tmpfs supports punching holes. Preserve offsets and the
            // append descriptor even if USR1 has not yet been handled.
            let flags = FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE;
            if rustix::fs::fallocate(&*file, flags, 0, pos).is_err() {
                self.warning = Some(Msg("server.request.compact"));
            }
        }
        Ok(pos == end)
    }
}

pub(crate) struct Source<'a> {
    pub root: &'a Path,
    pub all: &'a BTreeMap<String, Route>,
    pub filter: Option<&'a ProxyFilter>,
    pub config: &'a Value,
}

impl Source<'_> {
    fn legacy(&self) -> bool {
        self.config.get("accessLog").is_some_and(|log| {
            let names = &log["fields"]["names"];
            names["RouterName"] != "keep" || names["entryPointName"] != "keep"
        })
    }

    pub fn consume(&self, file: &mut File) -> Result<Value> {
        let mut batch = Batch::default();
        batch.take(self, file, CURSOR, false)?;
        Ok(batch.value(false))
    }
    pub async fn traefik(
        &self,
        path: &Path,
        reopen: impl AsyncFn(bool) -> Result<u32>,
    ) -> Result<Value> {
        Ok(self.drain(path, reopen).await?.value(self.legacy()))
    }

    async fn drain(&self, path: &Path, reopen: impl AsyncFn(bool) -> Result<u32>) -> Result<Batch> {
        let old_path = path.with_file_name("access.previous");
        let mut old = open(&old_path)?;
        let mut live = open(path)?;
        let mut batch = Batch::default();
        let pinned = cursor(self.root, PREVIOUS)?;
        if let [dev, ino, off, len, ..] = pinned.as_slice() {
            let source = old
                .as_ref()
                .or(live.as_ref())
                .map(File::metadata)
                .transpose()?;
            // After a crash systemd may have removed the entire runtime
            // directory. The same live inode means the rename never happened.
            if source.is_none_or(|m| m.dev() != *dev || m.ino() != *ino) {
                // Between pinning the inode and moving its cursor the same
                // file may be referenced by both checkpoints. Count it once.
                let active = cursor(self.root, CURSOR)?;
                let live_matches = live
                    .as_ref()
                    .map(File::metadata)
                    .transpose()?
                    .is_some_and(|m| m.dev() == *dev && m.ino() == *ino);
                if !live_matches {
                    let consumed = match active.as_slice() {
                        [dev2, ino2, offset, ..] if dev2 == dev && ino2 == ino => {
                            fs::remove_file(self.root.join(CURSOR))?;
                            *offset
                        }
                        _ => *off,
                    };
                    batch.missing += u64::from(*len > consumed);
                }
                fs::remove_file(self.root.join(PREVIOUS))?;
                if old.is_some() {
                    if let Some(mut file) = live {
                        batch.take(self, &mut file, CURSOR, false)?;
                    }
                    batch.warning = Some(REPLACED);
                    return Ok(batch);
                }
            } else if old.is_none() {
                // Crash before rename. The active checkpoint is still
                // authoritative and there is no separate previous tail.
                fs::remove_file(self.root.join(PREVIOUS))?;
            }
        }
        if old.is_none()
            && let Some(file) = &mut live
            && file.metadata()?.len() >= LIMIT
        {
            let current = file.metadata()?;
            if !matches!(reopen(false).await,Ok(pid) if writer_uses(pid,None,&current).unwrap_or_default())
            {
                // Without a verifiable writer, leave its file in place. The
                // offset and hole punching do not require a signal or restart.
                batch.warning = Some(DELAYED);
                batch.take(self, file, CURSOR, false)?;
                return Ok(batch);
            }
            // Reserve a single previous generation. Never overwrite one if an
            // earlier worker exited between the rename and the reopen.
            // Pin even the first generation, which has no reader cursor yet.
            write_atomic(
                &self.root.join(PREVIOUS),
                serde_json::to_vec(&(current.dev(), current.ino(), 0, current.len()))?,
                0o600,
            )?;
            rustix::fs::renameat_with(
                rustix::fs::CWD,
                path,
                rustix::fs::CWD,
                &old_path,
                RenameFlags::NOREPLACE,
            )?;
            ensure!(
                same(&file.metadata()?, &fs::symlink_metadata(&old_path)?),
                DELAYED
            );
            old = live.take();
        }
        let Some(mut pending) = old else {
            if let Some(mut file) = live {
                batch.take(self, &mut file, CURSOR, false)?;
            } else {
                batch.warning = Some(Msg("server.request.empty"));
            }
            return Ok(batch);
        };
        let prior = pending.metadata()?;
        let checkpoint = cursor(self.root, PREVIOUS)?;
        let active = cursor(self.root, CURSOR)?;
        let belongs =
            |row: &[u64]| matches!(row,[dev,ino,..] if *dev==prior.dev() && *ino==prior.ino());
        // The proxy owns its runtime directory. A regular file placed under
        // the reserved name by that UID is not sufficient proof of identity.
        if !(belongs(&checkpoint) || checkpoint.is_empty() && belongs(&active)) {
            if let Some(mut file) = live {
                batch.take(self, &mut file, CURSOR, false)?;
            }
            batch.warning = Some(REPLACED);
            return Ok(batch);
        }
        // Move the cursor even after an interrupted rename. While a hand-off
        // is unconfirmed both files may receive data. They share the batch
        // limits but never overwrite one another's progress.
        if belongs(&active) {
            fs::rename(self.root.join(CURSOR), self.root.join(PREVIOUS))?;
            File::open(self.root)?.sync_all()?;
        }
        // A successful signal is not proof of hand-off. Traefik opens the
        // new output before it closes the previous one.
        let mut closed = false;
        if let Ok(pid) = reopen(live.is_none()).await {
            for _ in 0..20 {
                if live.is_none() {
                    live = open(path)?;
                }
                if let Some(f) = &live
                    && writer_uses(pid, Some(&prior), &f.metadata()?).unwrap_or(false)
                {
                    closed = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        let drained = batch.take(self, &mut pending, PREVIOUS, closed)?;
        if !closed {
            batch.warning = Some(DELAYED);
        } else if drained {
            // If cleanup fails, the durable offset still points at this
            // generation. Do not lose a successfully read batch on an error
            // handling the other file.
            let remove = fs::symlink_metadata(&old_path).and_then(|current| {
                if !same(&current, &prior) {
                    return Err(std::io::Error::other(DELAYED));
                }
                fs::remove_file(&old_path)
            });
            if remove.is_err() {
                batch.warning = Some(DELAYED);
            } else {
                let _ = fs::remove_file(self.root.join(PREVIOUS));
            }
        }
        if batch.bytes < LIMIT
            && batch.events.len() < ROWS
            && let Some(mut current) = live
            && batch.take(self, &mut current, CURSOR, false).is_err()
        {
            batch.warning = Some(Msg("server.request.unreadable"));
        }
        Ok(batch)
    }
}

// Inspect only descriptor metadata for the systemd MainPID. Do not open
// anything identified by the process or read any request contents here.
fn writer_uses(pid: u32, old: Option<&Metadata>, live: &Metadata) -> Result<bool> {
    ensure!(pid > 1 && !old.is_some_and(|m| same(m, live)), DELAYED);
    let mut found = false;
    for (i, entry) in fs::read_dir(format!("/proc/{pid}/fd"))?.enumerate() {
        ensure!(i < 16384, DELAYED);
        let target = match fs::metadata(entry?.path()) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if old.is_some_and(|m| same(&target, m)) {
            return Ok(false);
        }
        found |= same(&target, live);
    }
    Ok(found)
}

pub(super) fn lock(root: &Path) -> Result<File> {
    let guard = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(root.join("capture.lock"))?;
    guard
        .try_lock()
        .map_err(|e| crate::language::Msg("server.request.read").because(e))?;
    Ok(guard)
}

pub(super) async fn report_gap(
    root: &Path,
    read: impl Future<Output = Result<Value>>,
) -> Result<Value> {
    let _hold = lock(root)?;
    let gap = root.join(LOSS);
    let lost = gap.try_exists()?;
    if lost {
        for name in [CURSOR, PREVIOUS] {
            let p = root.join(name);
            if p.try_exists()? {
                fs::remove_file(p)?;
            }
        }
    }
    let mut value = read.await?;
    if lost {
        value["missing"] = json!(value["missing"].as_u64().unwrap_or_default() + 1);
        fs::remove_file(gap)?;
    }
    Ok(value)
}

// systemd removes the runtime directory when the last route is withdrawn.
// Open handles let us detect any unread bytes *after* the writer stops.
// Retain only the fact of loss, never raw headers or unfiltered events.
pub(crate) async fn on_stop(
    root: &Path,
    path: &Path,
    stop: impl Future<Output = Result<()>>,
) -> Result<()> {
    if !enabled(root) {
        return stop.await;
    }
    // Keep a concurrent pull from acknowledging this inode after its loss
    // has been counted. A busy reader must never prevent stopping a site.
    let guard = lock(root).ok();
    let files = [path.to_owned(), path.with_file_name("access.previous")].map(|p| open(&p));
    stop.await?;
    let lost = guard.is_none()
        || files
            .into_iter()
            .zip([CURSOR, PREVIOUS])
            .any(|(entry, slot)| match entry {
                Ok(Some(file)) => file.metadata().map_or(true, |m| {
                    m.len() > offset(&cursor(root, slot).unwrap_or_default(), &m).0
                }),
                Ok(None) => false,
                Err(_) => true,
            });
    if lost && write_atomic(&root.join(LOSS), b"1", 0o600).is_err() {
        eprintln!("Could not record a gap in the Traefik log");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::symlink};

    #[test]
    fn public_network_diagnostic_for_busy_log_preserves_the_lock() -> Result<()> {
        let home = tempfile::tempdir()?;
        let first = lock(home.path())?;
        let response = crate::problem::executor_reply(&lock(home.path()).unwrap_err());
        assert_eq!(response["presentation"]["key"], "server.request.read");
        assert!(!response.to_string().contains(home.path().to_str().unwrap()));
        assert!(lock(home.path()).is_err());
        drop(first);
        let _again = lock(home.path())?;
        Ok(())
    }

    #[tokio::test]
    async fn rotation_refusal_keeps_the_open_tail_and_retries_the_previous_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let log = root.join("access.jsonl");
        let old = root.join("access.previous");
        let table = BTreeMap::new();
        let config = json!({"entryPoints":{"secure":{"address":":443"}}});
        let source = Source {
            root,
            all: &table,
            filter: None,
            config: &config,
        };
        let row = |code: u16| {
            format!(
                "{}\n",
                json!({
                    "StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"gone.test",
                    "ClientAddr":"192.0.2.9:1234","entryPointName":"secure",
                    "RouterName":format!("app-{}@file","1".repeat(64)),"DownstreamStatus":code
                })
            )
        };
        let line = row(503);
        let mut writer = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&log)?;
        // Exactly one MiB, ending in an incomplete line.
        writer.write_all(&vec![b'\n'; LIMIT as usize - 10])?;
        writer.write_all(&line.as_bytes()[..10])?;
        let fail = async |signal: bool| -> Result<u32> {
            if !signal {
                return Ok(std::process::id());
            }
            anyhow::bail!("offline")
        };
        let first = source.traefik(&log, fail).await?;
        assert_eq!(first["warning"], DELAYED.to_string());
        assert!(old.is_file() && !log.exists());
        assert_eq!(first["missing"], 0);
        writer.write_all(&line.as_bytes()[10..])?;
        let second = source.traefik(&log, fail).await?;
        assert_eq!(second["events"][0]["status"], 503);
        assert_eq!(second["missing"], 0);
        writer.write_all(row(502).as_bytes())?;
        writer.write_all(b"truncated")?;
        drop(writer);
        // Recreate the writer on a different inode, like a completed USR1.
        fs::write(&log, row(204))?;
        let mut writer = std::process::Command::new("/bin/sleep")
            .arg("5")
            .stdout(OpenOptions::new().append(true).open(&log)?)
            .spawn()?;
        let pid = writer.id();
        let moved = source
            .traefik(&log, async |signal: bool| {
                assert!(!signal);
                Ok(pid)
            })
            .await;
        let _ = writer.kill();
        writer.wait()?;
        let moved = moved?;
        assert_eq!(moved["missing"], 1);
        assert_eq!(moved["events"].as_array().unwrap().len(), 2);
        assert_eq!(moved["events"][0]["status"], 502);
        assert_eq!(moved["events"][1]["status"], 204);
        assert!(!old.exists());
        assert_eq!(source.traefik(&log, fail).await?["events"], json!([]));
        fs::hard_link(&log, &old)?;
        assert!(source.traefik(&log, fail).await.is_err());
        fs::remove_file(&old)?;
        symlink(&log, &old)?;
        assert!(source.traefik(&log, fail).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn two_unconfirmed_writers_keep_independent_offsets_with_one_read_budget() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let log = root.join("access.jsonl");
        let old = root.join("access.previous");
        let table = BTreeMap::new();
        let config = json!({"entryPoints":{"secure":{"address":":443"}}});
        let source = Source {
            root,
            all: &table,
            filter: None,
            config: &config,
        };
        let row = |code: u16| {
            format!(
                "{}\n",
                json!({
                    "StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"gone.test",
                    "ClientAddr":"192.0.2.9:1234","entryPointName":"secure",
                    "RouterName":format!("app-{}@file","1".repeat(64)),"DownstreamStatus":code
                })
            )
        };
        let unavailable = async |_: bool| -> Result<u32> { anyhow::bail!("no pid") };
        let mut writer = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&log)?;
        let first = row(503);
        writer.write_all(&vec![b'\n'; LIMIT as usize - first.len()])?;
        writer.write_all(first.as_bytes())?;
        let data = source.traefik(&log, unavailable).await?;
        assert_eq!(data["events"][0]["status"], 503);
        assert!(log.exists() && !old.exists());
        fs::rename(&log, &old)?;
        let mut fresh = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&log)?;
        writer.write_all(row(502).as_bytes())?;
        fresh.write_all(row(201).repeat(400).as_bytes())?;
        let batch = source.traefik(&log, unavailable).await?;
        assert_eq!(batch["events"].as_array().unwrap().len(), 400);
        assert_eq!(batch["events"][0]["status"], 502);
        assert_eq!(batch["events"][1]["status"], 201);
        assert_eq!(batch["missing"], 0);
        assert_eq!(batch["warning"], DELAYED.to_string());
        for i in 0..12 {
            fresh.write_all(row(202).repeat(400).as_bytes())?;
            let more = source.traefik(&log, unavailable).await?;
            assert_eq!(more["events"].as_array().unwrap().len(), 400);
            assert_eq!(more["events"][0]["status"], if i == 0 { 201 } else { 202 });
            assert_eq!(more["missing"], 0);
            assert!(fresh.metadata()?.blocks() * 512 < 64 * 1024);
        }
        drop(writer);
        drop(fresh);
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("4")
            .stdout(OpenOptions::new().append(true).open(&log)?)
            .spawn()?;
        let pid = child.id();
        let final_read = source.traefik(&log, async |_: bool| Ok(pid)).await;
        let _ = child.kill();
        child.wait()?;
        let final_read = final_read?;
        assert!(!old.exists());
        assert_eq!(final_read["events"].as_array().unwrap().len(), 1);
        assert_eq!(final_read["events"][0]["status"], 202);
        assert_eq!(final_read["missing"], 0);
        if !crate::install::root() {
            assert!(crate::traefik::reopen_log(true).await.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_stalled_partial_generation_cannot_starve_the_current_writer() -> Result<()> {
        let table = BTreeMap::new();
        let config = json!({"entryPoints":{"secure":{"address":":443"}}});
        for size in [LIMIT, LIMIT - 10] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path();
            let log = root.join("access.jsonl");
            let old = root.join("access.previous");
            fs::write(&old, vec![b'x'; size as usize])?;
            let m = old.metadata()?;
            fs::write(
                root.join(PREVIOUS),
                serde_json::to_vec(&(m.dev(), m.ino(), 0, m.len()))?,
            )?;
            let row = json!({"StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"gone.test",
                "ClientAddr":"192.0.2.9:1234","entryPointName":"secure",
                "RouterName":format!("app-{}@file","2".repeat(64)),"DownstreamStatus":201});
            fs::write(&log, format!("{row}\n"))?;
            let source = Source {
                root,
                all: &table,
                filter: None,
                config: &config,
            };
            let fail = async |_: bool| -> Result<u32> { anyhow::bail!("no pid") };
            assert_eq!(source.traefik(&log, fail).await?["events"], json!([]));
            let batch = source.traefik(&log, fail).await?;
            assert_eq!(batch["events"][0]["status"], 201);
            assert_eq!(batch["missing"], 0);
            assert_eq!(source.traefik(&log, fail).await?["events"], json!([]));
            assert_eq!(old.metadata()?.len(), size);
        }
        Ok(())
    }

    #[tokio::test]
    async fn old_format_is_drained_without_attributing_or_exposing_raw_rows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let table = BTreeMap::new();
        let config = json!({"entryPoints":{"secure":{"address":":443"}},
            "accessLog":{"fields":{"names":{"RequestPort":"keep","RequestScheme":"keep"}}}});
        let source = Source {
            root,
            all: &table,
            filter: None,
            config: &config,
        };
        let line = format!(
            "{}\n",
            json!({"StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"gone.test",
            "ClientAddr":"192.0.2.9:1234","entryPointName":"secure",
            "RouterName":format!("app-{}@file","2".repeat(64)),"DownstreamStatus":201})
        );
        let log = root.join("access.jsonl");
        let mut writer = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(&log)?;
        let mut stayed = false;
        let mut delayed = false;
        for _ in 0..15 {
            writer.write_all(line.repeat(401).as_bytes())?;
            let result = source
                .traefik(&log, async |_: bool| -> Result<u32> {
                    anyhow::bail!("no pid")
                })
                .await?;
            if writer.metadata()?.len() >= LIMIT {
                delayed = true;
                assert_eq!(result["warning"], format!("{LEGACY} {DELAYED}"));
                assert_eq!(result["warning_keys"], json!([LEGACY.0, DELAYED.0]));
            } else {
                stayed = true;
                assert_eq!(result["warning"], LEGACY.to_string());
                assert_eq!(result["warning_keys"], json!([LEGACY.0]));
            }
            assert_eq!(result["missing"], 401);
            assert_eq!(result["events"], json!([]));
            assert!(writer.metadata()?.blocks() * 512 < 64 * 1024);
        }
        assert!(stayed && delayed);
        Ok(())
    }

    #[tokio::test]
    async fn legacy_format_and_lost_file_survive_localization_together() {
        let batch = Batch {
            warning: Some(REPLACED),
            missing: 2,
            ..Default::default()
        };
        let mut reply = batch.value(true);
        assert_eq!(reply["warning_keys"], json!([LEGACY.0, REPLACED.0]));
        assert_eq!(reply["warning"], format!("{LEGACY} {REPLACED}"));
        for tag in ["de", "ru", "en"] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    super::super::super::present("access-log-settings", &mut reply);
                    assert_eq!(reply["warning"], format!("{LEGACY} {REPLACED}"));
                    assert_eq!(reply["missing"], 2);
                    assert_eq!(reply["events"], json!([]));
                })
                .await;
        }
    }

    #[tokio::test]
    async fn replaced_previous_inode_is_not_read_truncated_or_removed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let table = BTreeMap::new();
        let config = json!({});
        let source = Source {
            root,
            all: &table,
            filter: None,
            config: &config,
        };
        let log = root.join("access.jsonl");
        let old = root.join("access.previous");
        fs::write(&old, b"first\n")?;
        let m = old.metadata()?;
        fs::write(
            root.join(PREVIOUS),
            serde_json::to_vec(&(m.dev(), m.ino(), 0, m.len()))?,
        )?;
        fs::rename(&old, root.join("parked"))?;
        fs::write(&old, b"unrelated file\n")?;
        let result = source
            .traefik(&log, async |_: bool| -> Result<u32> {
                panic!("foreign inode")
            })
            .await?;
        assert_eq!(result["warning"], REPLACED.to_string());
        assert_eq!(result["warning_keys"], json!([REPLACED.0]));
        assert_eq!(result["missing"], 1);
        assert_eq!(result["events"], json!([]));
        assert_eq!(fs::read(old)?, b"unrelated file\n");
        Ok(())
    }

    #[tokio::test]
    async fn a_lost_generation_is_reported_once_and_a_cancelled_rename_is_not_loss() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let table = BTreeMap::new();
        let config = json!({});
        let source = Source {
            root,
            all: &table,
            filter: None,
            config: &config,
        };
        let log = root.join("access.jsonl");
        fs::write(&log, b"unfinished")?;
        let m = log.metadata()?;
        fs::write(
            root.join(PREVIOUS),
            serde_json::to_vec(&(m.dev(), m.ino(), 1, m.len()))?,
        )?;
        let fail = async |_: bool| -> Result<u32> { panic!("no writer notification") };
        assert_eq!(source.traefik(&log, fail).await?["missing"], 0);
        assert!(!root.join(PREVIOUS).exists());
        fs::write(
            root.join(PREVIOUS),
            serde_json::to_vec(&(m.dev(), m.ino(), 1, m.len()))?,
        )?;
        fs::rename(&log, root.join("gone"))?;
        // The current generation was already observed and is still present.
        fs::write(&log, b"\n")?;
        let live = log.metadata()?;
        fs::write(
            root.join(CURSOR),
            serde_json::to_vec(&(live.dev(), live.ino(), 0, 1))?,
        )?;
        assert_eq!(source.traefik(&log, fail).await?["missing"], 1);
        assert_eq!(source.traefik(&log, fail).await?["missing"], 0);
        for checkpoint in [CURSOR, PREVIOUS] {
            fs::write(
                root.join(checkpoint),
                serde_json::to_vec(&(m.dev(), m.ino(), 1, m.len()))?,
            )?;
        }
        assert_eq!(source.traefik(&log, fail).await?["missing"], 1);
        assert_eq!(source.traefik(&log, fail).await?["missing"], 0);
        Ok(())
    }

    #[tokio::test]
    async fn last_route_removal_reports_only_an_unread_tail_once() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let file = root.join("access.jsonl");
        fs::write(root.join(super::super::FLAG), "1")?;
        let empty = || json!({"missing":0,"events":[]});
        for unread in [false, true] {
            fs::write(&file, b"read\n")?;
            let m = file.metadata()?;
            fs::write(
                root.join(CURSOR),
                serde_json::to_vec(&(m.dev(), m.ino(), 5, 5))?,
            )?;
            on_stop(root, &file, async {
                if unread {
                    OpenOptions::new()
                        .append(true)
                        .open(&file)?
                        .write_all(b"lost\n")?;
                }
                fs::remove_file(&file)?;
                Ok(())
            })
            .await?;
            assert_eq!(
                report_gap(root, async { Ok(empty()) }).await?["missing"],
                u64::from(unread)
            );
            assert_eq!(report_gap(root, async { Ok(empty()) }).await?, empty());
        }
        fs::write(&file, b"read\ntail")?;
        let m = file.metadata()?;
        fs::write(
            root.join(CURSOR),
            serde_json::to_vec(&(m.dev(), m.ino(), 5, 9))?,
        )?;
        on_stop(root, &file, async {
            fs::remove_file(&file)?;
            Ok(())
        })
        .await?;
        assert_eq!(report_gap(root, async { Ok(empty()) }).await?["missing"], 1);
        fs::write(&file, b"next\n")?;
        assert_eq!(offset(&cursor(root, CURSOR)?, &file.metadata()?), (0, 0));
        assert_eq!(report_gap(root, async { Ok(empty()) }).await?, empty());
        let _first = lock(root)?;
        assert!(lock(root).is_err());
        on_stop(root, &file, async {
            fs::remove_file(&file)?;
            Ok(())
        })
        .await?;
        drop(_first);
        assert_eq!(report_gap(root, async { Ok(empty()) }).await?["missing"], 1);
        Ok(())
    }
}
