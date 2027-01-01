//! Bounded packets of an encrypted, temporary restic repository. The receiver
//! writes only known repository files, never a tar archive or client paths.
use super::super::{regular, valid_hash};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

// Both the gRPC message and the private executor packet are limited to 1 MiB.
pub(super) const CHUNK: usize = 512 * 1024;
const MAX_FILES: usize = 131072;

fn safe(name: &str) -> bool {
    let key = |s: &str| valid_hash(s) && !s.bytes().any(|b| b.is_ascii_uppercase());
    match name.split('/').collect::<Vec<_>>().as_slice() {
        ["config"] => true,
        ["keys" | "snapshots" | "index", hash] => key(hash),
        ["data", prefix, hash] => key(hash) && prefix.len() == 2 && hash.starts_with(prefix),
        _ => false,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Block {
    name: String,
    offset: u64,
    data: String,
}

#[derive(Default)]
struct Counter {
    received: u64,
    hash: Sha256,
}

impl Counter {
    fn record(&mut self, block: &Block, data: &[u8]) -> Result<()> {
        self.received = self
            .received
            .checked_add(data.len() as u64)
            .ok_or(crate::language::Msg("server.backup.too_large"))?;
        self.hash.update((block.name.len() as u64).to_le_bytes());
        self.hash.update(block.name.as_bytes());
        self.hash.update(block.offset.to_le_bytes());
        self.hash.update((data.len() as u64).to_le_bytes());
        self.hash.update(data);
        Ok(())
    }
    fn digest(&self) -> String {
        data_encoding::HEXLOWER.encode(&self.hash.clone().finalize())
    }
}

pub(super) struct Sender {
    repo: PathBuf,
    files: VecDeque<(String, u64)>,
    current: Option<fs::File>,
    offset: u64,
    count: Counter,
    pub total: u64,
}
impl Sender {
    pub fn new(repo: &Path) -> Result<Self> {
        let mut files = Vec::new();
        let mut pending = vec![repo.to_owned()];
        let mut total = 0u64;
        while let Some(dir) = pending.pop() {
            for e in fs::read_dir(dir)? {
                let e = e?;
                let path = e.path();
                let name = path
                    .strip_prefix(repo)?
                    .to_str()
                    .ok_or(crate::language::Msg("server.backup.chunk_name"))?;
                if e.file_type()?.is_dir() {
                    ensure!(
                        matches!(name, "index" | "keys" | "data" | "snapshots" | "locks")
                            || name.strip_prefix("data/").is_some_and(
                                |s| s.len() == 2 && s.bytes().all(|v| v.is_ascii_hexdigit())
                            ),
                        crate::language::Msg("server.backup.unknown_dir")
                    );
                    pending.push(path);
                } else {
                    ensure!(
                        files.len() < MAX_FILES && safe(name) && e.file_type()?.is_file(),
                        crate::language::Msg("server.backup.bad_file")
                    );
                    let n = e.metadata()?.len();
                    ensure!(n != 0, crate::language::Msg("server.backup.empty_file"));
                    total = total
                        .checked_add(n)
                        .ok_or(crate::language::Msg("server.backup.too_much"))?;
                    files.push((name.to_owned(), n));
                }
            }
        }
        files.sort_unstable();
        ensure!(total > 0, crate::language::Msg("server.backup.empty"));
        Ok(Self {
            repo: repo.into(),
            files: files.into(),
            current: None,
            offset: 0,
            count: Counter::default(),
            total,
        })
    }
    pub fn next(&mut self) -> Result<Block> {
        let (name, size) = self
            .files
            .front()
            .ok_or(crate::language::Msg("server.backup.sent"))?;
        if self.current.is_none() {
            self.current = Some(fs::File::open(self.repo.join(name))?);
        }
        let mut bytes = vec![0; (*size - self.offset).min(CHUNK as u64) as usize];
        self.current
            .as_mut()
            .ok_or(crate::language::Msg("server.backup.chunk_read"))?
            .read_exact(&mut bytes)?;
        let block = Block {
            name: name.clone(),
            offset: self.offset,
            data: STANDARD.encode(&bytes),
        };
        self.count.record(&block, &bytes)?;
        self.offset += bytes.len() as u64;
        if self.offset == *size {
            self.files.pop_front();
            self.current = None;
            self.offset = 0;
        }
        Ok(block)
    }
    pub fn finish(&self) -> Result<String> {
        ensure!(
            self.files.is_empty() && self.count.received == self.total,
            crate::language::Msg("server.backup.incomplete")
        );
        Ok(self.count.digest())
    }
}

pub(super) struct Receiver {
    repo: PathBuf,
    current: Option<fs::File>,
    previous: String,
    offset: u64,
    files: usize,
    count: Counter,
    total: u64,
}
impl Receiver {
    pub fn new(repo: &Path, total: u64) -> Result<Self> {
        ensure!(
            total > 0,
            crate::language::Msg("server.backup.transfer_size")
        );
        fs::create_dir(repo)?;
        for name in ["keys", "snapshots", "data", "index", "locks"] {
            fs::create_dir(repo.join(name))?;
        }
        Ok(Self {
            repo: repo.into(),
            current: None,
            previous: String::new(),
            offset: 0,
            files: 0,
            count: Counter::default(),
            total,
        })
    }
    pub fn append(&mut self, block: Block) -> Result<u64> {
        ensure!(
            block.name.len() <= 80 && safe(&block.name),
            crate::language::Msg("server.backup.invalid_chunk")
        );
        ensure!(
            block.data.len() <= CHUNK.div_ceil(3) * 4,
            crate::language::Msg("server.broker.packet")
        );
        let bytes = STANDARD
            .decode(&block.data)
            .map_err(|e| crate::language::Msg("server.backup.corrupt").because(e))?;
        ensure!(
            !bytes.is_empty()
                && bytes.len() <= CHUNK
                && (bytes.len() as u64) <= self.total.saturating_sub(self.count.received),
            crate::language::Msg("server.backup.size_limit")
        );
        if block.name != self.previous {
            ensure!(
                self.files < MAX_FILES && block.name > self.previous && block.offset == 0,
                crate::language::Msg("server.backup.file_order")
            );
            self.files += 1;
            let name = self.repo.join(&block.name);
            let dir = name
                .parent()
                .ok_or(crate::language::Msg("server.backup.parent"))?;
            if !dir.try_exists()? {
                fs::create_dir(dir)?;
            }
            ensure!(
                dir.canonicalize()? == dir,
                crate::language::Msg("server.backup.link")
            );
            self.current = Some(
                fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(name)?,
            );
            self.previous.clone_from(&block.name);
            self.offset = 0;
        }
        ensure!(
            block.offset == self.offset,
            crate::language::Msg("server.backup.gap")
        );
        self.current
            .as_mut()
            .ok_or(crate::language::Msg("server.backup.file_missing"))?
            .write_all(&bytes)?;
        self.offset += bytes.len() as u64;
        self.count.record(&block, &bytes)?;
        Ok(self.count.received)
    }
    pub fn finish(self, expected: &str) -> Result<()> {
        ensure!(
            self.count.received == self.total && self.count.digest() == expected,
            crate::language::Msg("server.backup.checksum")
        );
        ensure!(
            !regular(&self.repo, "config", 64 * 1024)?.is_empty(),
            crate::language::Msg("server.backup.config")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Snapshot, store};
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    #[test]
    fn reject_paths_reordering_duplicates_overflow_and_partial_transfers() -> Result<()> {
        for entry in [
            "",
            "../config",
            "/etc/passwd",
            "data/aa/../config",
            "index/short",
            "keys/file",
            "config/bad",
            ".",
            "config//",
        ] {
            assert!(!safe(entry), "{entry}");
        }
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source");
        fs::create_dir(&source)?;
        symlink("/", source.join("config"))?;
        assert!(Sender::new(&source).is_err());
        let target = tmp.path().join("target");
        let mut recv = Receiver::new(&target, 4)?;
        let block = |name: &str, offset, data: &str| Block {
            name: name.into(),
            offset,
            data: STANDARD.encode(data),
        };
        assert!(recv.append(block("../foreign", 0, "x")).is_err());
        assert!(recv.append(block("config", 2, "x")).is_err());
        assert_eq!(recv.append(block("config", 0, "xx"))?, 2);
        assert!(recv.append(block("config", 0, "xx")).is_err());
        assert!(recv.append(block("config", 2, "xxx")).is_err());
        assert!(!tmp.path().join("foreign").exists());
        assert!(recv.finish("wrong").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn encrypted_repo_moves_large_files_and_sqlite_between_two_workspaces() -> Result<()> {
        if !store::restic().is_file() {
            return Ok(());
        }
        let machine_a = tempfile::tempdir()?;
        let machine_b = tempfile::tempdir()?;
        let source = super::super::super::stage(machine_a.path())?;
        let target = super::super::super::stage(machine_b.path())?;
        let app = tempfile::tempdir()?;
        let record = tempfile::tempdir()?;
        let data = app.path().join("volumes/data");
        fs::create_dir_all(&data)?;
        let secret = crate::util::random_token(41);
        fs::write(data.join("key"), &secret)?;
        let blob = crate::util::random_token(CHUNK * 3);
        fs::write(data.join("blob"), &blob)?;
        {
            let db = rusqlite::Connection::open(data.join("app.db"))?;
            db.execute_batch("CREATE TABLE sample(v INTEGER);INSERT INTO sample VALUES(42);")?;
        }
        let password = crate::util::random_token(32);
        let repo = store::Repository::temporary(source.path(), &password, true).await?;
        let snapshot = Snapshot {
            id: "test:prod".into(),
            fingerprint: "a".repeat(64),
            release: "b".repeat(32),
            volumes: vec!["data".into()],
            created: crate::now(),
            bytes: blob.len() as u64,
            ..Default::default()
        };
        let meta = repo.archive(app.path(), snapshot).await?;
        assert!(!serde_json::to_string(&meta.public())?.contains(&secret));
        let mut sender = Sender::new(&source.path().join("repo"))?;
        let mut receiver = Receiver::new(&target.path().join("repo"), sender.total)?;
        let mut packets = 0;
        while receiver.count.received < sender.total {
            let block = sender.next()?;
            assert!(
                serde_json::to_vec(&json!({"op":"block","data":block}))?.len()
                    < crate::broker::MAX_PACKET
            );
            let raw = STANDARD.decode(&block.data)?;
            assert!(!raw.windows(secret.len()).any(|s| s == secret.as_bytes()));
            receiver.append(block)?;
            packets += 1;
        }
        assert!(packets > 5);
        let hash = sender.finish()?;
        receiver.finish(&hash)?;
        let wrong =
            store::Repository::temporary(target.path(), &crate::util::random_token(32), false)
                .await?;
        assert!(wrong.unpack(&meta, record.path()).await.is_err());
        let repo = store::Repository::temporary(target.path(), &password, false).await?;
        assert!(repo.transfer_capacity(&meta, 64).await.is_err());
        repo.transfer_capacity(&meta, 10 * 1024 * 1024).await?;
        repo.unpack(&meta, record.path()).await?;
        let dest = record.path().join("volumes/data");
        assert_eq!(fs::read_to_string(dest.join("key"))?, secret);
        assert_eq!(fs::read_to_string(dest.join("blob"))?, blob);
        let db = rusqlite::Connection::open(dest.join("app.db"))?;
        assert_eq!(
            db.query_row("SELECT v FROM sample", [], |row| row.get::<_, i64>(0))?,
            42
        );
        assert!(data.join("app.db").is_file());
        assert!(!target.path().join("destination.json").exists());
        Ok(())
    }
}
