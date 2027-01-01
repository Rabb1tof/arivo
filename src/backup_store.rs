//! Root-only restic repository. The web process never reads the persisted
//! password or provider credentials. All commands are built from typed fields.
use super::*;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use tokio::process::Command;

#[path = "backup_catalog.rs"]
mod catalog;

const TAG: &str = "arivo-backup-v1";
const INDEX: &str = "snapshots.json";
const SETTINGS: &str = "destination.json";
pub(super) fn restic() -> PathBuf {
    #[cfg(test)]
    if let Some(bin) = std::env::var_os("ARIVO_TEST_RESTIC") {
        return bin.into();
    }
    "/usr/bin/restic".into()
}

fn directory(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir()
            && m.uid()
                == fs::metadata(
                    path.parent()
                        .ok_or(crate::language::Msg("server.backup.parent"))?
                )?
                .uid()
            && m.mode() & 0o077 == 0
            && path.canonicalize()? == path,
        crate::language::Msg("server.backup.mode")
    );
    Ok(())
}

pub(super) fn work(root: &Path) -> Result<PathBuf> {
    let d = root.join("recovery");
    directory(&d)?;
    Ok(d)
}

fn local(root: &Path) -> PathBuf {
    if cfg!(test) {
        root.join("archive")
    } else {
        PathBuf::from("/var/backups/arivo")
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Settings {
    // Opaque revision of this exact atomic publication. It is not a
    // password digest or a user-supplied setting.
    #[serde(skip)]
    pub destination: String,
    pub kind: String,
    pub namespace: String,
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
    login: String,
    password: String,
    pub keep: u16,
}
impl Settings {
    fn validate(&self) -> Result<()> {
        ensure!(
            crate::deploy::slug(&self.namespace) && (1..=90).contains(&self.keep),
            crate::language::Msg("server.backup.retention")
        );
        ensure!(
            self.password.chars().count() >= 16
                && self.password.len() <= 256
                && self.password.trim() == self.password
                && !self.password.chars().any(|c| c.is_control()),
            crate::language::Msg("server.backup.password")
        );
        ensure!(
            matches!(self.kind.as_str(), "local" | "s3" | "sftp"),
            crate::language::Msg("server.backup.storage")
        );
        if self.kind == "s3" {
            let url = url::Url::parse(&self.endpoint)
                .map_err(|e| crate::language::Msg("server.backup.s3_url").because(e))?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && self.endpoint.trim_end_matches('/') == url.origin().ascii_serialization(),
                crate::language::Msg("server.backup.s3_host")
            );
            ensure!(
                (3..=63).contains(&self.bucket.len())
                    && !self.bucket.contains("..")
                    && self.bucket.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b".-".contains(&b))
                    && self.bucket.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && self.bucket.ends_with(|c: char| c.is_ascii_alphanumeric()),
                crate::language::Msg("server.backup.bucket")
            );
            ensure!(
                self.region.len() <= 64
                    && self
                        .region
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                crate::language::Msg("server.backup.s3_region")
            );
            ensure!(
                [&self.access_key, &self.secret_key]
                    .iter()
                    .all(|s| !s.is_empty()
                        && s.len() <= 256
                        && s.bytes().all(|b| b.is_ascii_graphic())),
                crate::language::Msg("server.backup.s3_keys")
            );
        } else {
            ensure!(
                self.access_key.is_empty() && self.secret_key.is_empty(),
                crate::language::Msg("server.backup.s3_only")
            );
        }
        if self.kind == "sftp" {
            crate::util::hostname(&self.endpoint)?;
            ensure!(
                crate::deploy::slug(&self.login),
                crate::language::Msg("server.backup.sftp_user")
            );
        }
        Ok(())
    }
    fn location(&self, root: &Path) -> String {
        match self.kind.as_str() {
            "s3" => format!(
                "s3:{}/{}/arivo/{}",
                self.endpoint.trim_end_matches('/'),
                self.bucket,
                self.namespace
            ),
            "sftp" => format!(
                "sftp:{}@{}:arivo/{}",
                self.login, self.endpoint, self.namespace
            ),
            _ => local(root).join(&self.namespace).display().to_string(),
        }
    }
    fn public(&self, root: &Path) -> Value {
        json!({"kind":self.kind,"namespace":self.namespace,"location":self.location(root),"keep":self.keep,"region":self.region,"bucket":self.bucket,"endpoint":self.endpoint,"login":self.login})
    }
    pub(super) fn load(root: &Path) -> Result<Self> {
        use std::{io::Read, os::unix::fs::OpenOptionsExt};
        let file = work(root)?.join(SETTINGS);
        let reader = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&file)
            .map_err(|e| crate::language::Msg("server.backup.add_repository").because(e))?;
        let meta = reader.metadata()?;
        ensure!(
            meta.is_file()
                && meta.nlink() == 1
                && meta.mode() & 0o077 == 0
                && meta.uid() == fs::metadata(work(root)?)?.uid()
                && meta.len() <= 16384,
            crate::language::Msg("server.backup.settings_file")
        );
        let mut s: Self = serde_json::from_reader(reader.take(16384))?;
        s.validate()?;
        s.destination = digest(serde_json::to_vec(&(
            "backup-destination-v1",
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
            s.public(root),
        ))?);
        Ok(s)
    }
}

pub(super) struct Repository {
    pub settings: Settings,
    dir: PathBuf,
    location: String,
    pass: tempfile::NamedTempFile,
}

struct Refreshed {
    rows: Vec<Snapshot>,
    incomplete: bool,
}

impl Refreshed {
    fn complete(self) -> Result<Vec<Snapshot>> {
        ensure!(
            !self.incomplete,
            crate::language::Msg("server.backup.listing_incomplete")
        );
        Ok(self.rows)
    }
}

// Only this root-owned cache contains local verification receipts. The
// checksum detects accidental edits even when every JSON field stays valid.
// Neither the checksum nor the history flag is serialized into an archive.
#[derive(Serialize)]
struct Indexed<'a> {
    #[serde(flatten)]
    row: &'a Snapshot,
    history_known: bool,
    index_proof: String,
}

fn index_proof(row: &Snapshot, history_known: bool) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        "local-snapshot-v1",
        row,
        history_known,
    ))?))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trust {
    Intact,
    Legacy,
    Damaged,
}

fn trust(row: &Snapshot) -> Result<Trust> {
    Ok(match (row.index_proof.as_deref(), row.history_known) {
        (None, None) => Trust::Legacy,
        (Some(proof), Some(known)) if proof == index_proof(row, known)? => Trust::Intact,
        _ => Trust::Damaged,
    })
}

fn uncertain(rows: &[Snapshot], saved: &Snapshot) -> bool {
    rows.iter()
        .any(|r| r.history_uncertain() && r.id == saved.id && r.lineage == saved.lineage)
}

// The index is newest first. Protect the newest restorable snapshot even
// when it falls outside the configured limit. Never prune by tag alone.
fn expired<'a>(rows: &'a [Snapshot], saved: &Snapshot, keep: usize) -> BTreeSet<&'a str> {
    // Older indexes do not prove that equal names are the same instance.
    // Never infer that relationship from a name, timestamp or filesystem path.
    let mut group = Retention::default();
    let mut old = BTreeSet::new();
    if uncertain(rows, saved) {
        return old;
    }
    for row in rows
        .iter()
        .filter(|r| !saved.lineage.is_empty() && r.id == saved.id && r.lineage == saved.lineage)
    {
        let protected = group.protected(row, keep);
        if group.count > keep && !protected && row.snapshot != saved.snapshot {
            old.insert(row.snapshot.as_str());
        }
    }
    old
}

impl Repository {
    /// A single-use repository for a placement. Never use the node's configured
    /// bucket, password, retention policy or snapshot index for this operation.
    pub(super) async fn temporary(dir: &Path, password: &str, create: bool) -> Result<Self> {
        use std::io::Write;
        directory(dir)?;
        ensure!(
            restic().is_file(),
            crate::language::Msg("server.backup.restic_both")
        );
        let settings = Settings {
            kind: "temporary".into(),
            namespace: "transfer".into(),
            keep: 1,
            ..Default::default()
        };
        let mut pass = tempfile::NamedTempFile::new_in(dir)?;
        pass.write_all(password.as_bytes())?;
        let location = dir.join("repo").display().to_string();
        let repo = Self {
            settings,
            dir: dir.to_owned(),
            location,
            pass,
        };
        if create {
            output(
                repo.command().args(["init", "--repository-version", "2"]),
                180,
                16384,
            )
            .await
            .map_err(|e| crate::language::Msg("server.backup.encrypted").because(e))?;
        }
        Ok(repo)
    }
    pub fn open(root: &Path) -> Result<Self> {
        Self::new(root, Settings::load(root)?)
    }
    pub(super) fn new(root: &Path, settings: Settings) -> Result<Self> {
        use std::io::Write;
        settings.validate()?;
        ensure!(
            restic().is_file(),
            crate::language::Msg("server.backup.restic")
        );
        let dir = work(root)?;
        if settings.kind == "local" {
            let path = local(root);
            if !path.parent().is_some_and(Path::is_dir) {
                fs::create_dir(
                    path.parent()
                        .ok_or(crate::language::Msg("server.backup.folder"))?,
                )?;
            }
            directory(&path)?;
        }
        let location = settings.location(root);
        let mut pass = tempfile::NamedTempFile::new_in(&dir)?;
        pass.write_all(settings.password.as_bytes())?;
        Ok(Self {
            dir,
            settings,
            location,
            pass,
        })
    }
    fn command(&self) -> Command {
        let mut cmd = program(restic().to_str().unwrap_or("/usr/bin/restic"));
        cmd.current_dir(&self.dir)
            .arg("--no-cache")
            .env("RESTIC_REPOSITORY", &self.location)
            .env("RESTIC_PASSWORD_FILE", self.pass.path());
        let s = &self.settings;
        if s.kind == "s3" {
            cmd.env("AWS_ACCESS_KEY_ID", &s.access_key)
                .env("AWS_SECRET_ACCESS_KEY", &s.secret_key)
                .env("AWS_EC2_METADATA_DISABLED", "true");
            if !s.region.is_empty() {
                cmd.env("AWS_DEFAULT_REGION", &s.region);
            }
        }
        if s.kind == "sftp" {
            cmd.args(["-o","sftp.args=-F /dev/null -i /etc/arivo/backup_ed25519 -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=/etc/arivo/backup_known_hosts -o ConnectTimeout=15 -o ClearAllForwardings=yes"]);
        }
        cmd
    }
    fn cache_path(dir: &Path, location: &str) -> PathBuf {
        dir.join(format!("{}-{INDEX}", digest(location)))
    }
    fn cache(&self) -> PathBuf {
        Self::cache_path(&self.dir, &self.location)
    }
    // Decode the array incrementally so existing indexes (including those
    // above the former 16 MiB ceiling) keep their trusted verification rows.
    pub(super) fn scan(&self, visit: impl FnMut(Snapshot) -> Result<()>) -> Result<()> {
        Self::scan_cache(&self.cache(), visit)
    }
    pub(super) fn scan_cache(
        path: &Path,
        mut visit: impl FnMut(Snapshot) -> Result<()>,
    ) -> Result<()> {
        Self::read_index(path, |row| {
            ensure!(
                trust(&row)? == Trust::Intact,
                crate::language::Msg("server.backup.refresh")
            );
            visit(row)
        })
    }

    fn read_index(path: &Path, visit: impl FnMut(Snapshot) -> Result<()>) -> Result<()> {
        use serde::de::{Error as _, SeqAccess, Visitor};
        use std::{io::BufReader, os::unix::fs::OpenOptionsExt};
        struct Rows<F>(F);
        impl<'de, F: FnMut(Snapshot) -> Result<()>> Visitor<'de> for Rows<F> {
            type Value = ();
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("Arivo snapshot list")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                mut self,
                mut seq: A,
            ) -> std::result::Result<(), A::Error> {
                let mut ids = BTreeSet::new();
                while let Some(row) = seq.next_element::<Snapshot>()? {
                    row.validate().map_err(A::Error::custom)?;
                    if !valid_hash(&row.snapshot) || !ids.insert(row.snapshot.clone()) {
                        return Err(A::Error::custom(crate::language::Msg("server.backup.ids")));
                    }
                    (self.0)(row).map_err(A::Error::custom)?;
                }
                Ok(())
            }
        }
        let file = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.nlink() == 1
                && meta.uid()
                    == fs::metadata(
                        path.parent()
                            .ok_or(crate::language::Msg("server.backup.index_path"))?
                    )?
                    .uid()
                && meta.mode() & 0o077 == 0,
            crate::language::Msg("server.backup.index_mode")
        );
        let mut reader = serde_json::Deserializer::from_reader(BufReader::new(file));
        serde::Deserializer::deserialize_seq(&mut reader, Rows(visit))?;
        reader.end()?;
        Ok(())
    }
    pub fn entries(&self) -> Result<Vec<Snapshot>> {
        let mut rows = Vec::new();
        self.scan(|row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }
    fn save(&self, entries: &[Snapshot]) -> Result<()> {
        use std::io::{BufWriter, Write};
        let mut ids = BTreeSet::new();
        for row in entries {
            row.validate()?;
            ensure!(
                valid_hash(&row.snapshot) && ids.insert(&row.snapshot),
                crate::language::Msg("server.backup.ids")
            );
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        {
            use serde::ser::{SerializeSeq, Serializer};
            let mut file = BufWriter::new(temp.as_file_mut());
            let mut writer = serde_json::Serializer::new(&mut file);
            let mut seq = writer.serialize_seq(Some(entries.len()))?;
            for row in entries {
                let history_known = !row.history_uncertain();
                seq.serialize_element(&Indexed {
                    row,
                    history_known,
                    index_proof: index_proof(row, history_known)?,
                })?;
            }
            seq.end()?;
            file.flush()?;
        }
        temp.as_file().sync_all()?;
        temp.persist(self.cache())?;
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
    fn find(&self, id: &str, hash: &str) -> Result<Option<Snapshot>> {
        valid_id(id)?;
        ensure!(
            valid_hash(hash),
            crate::language::Msg("server.backup.select")
        );
        let mut found = None;
        self.scan(|row| {
            if row.id == id && row.snapshot == hash {
                found = Some(row)
            }
            Ok(())
        })?;
        Ok(found)
    }
    pub fn select(&self, id: &str, hash: &str) -> Result<Snapshot> {
        self.find(id, hash)?
            .ok_or_else(|| crate::language::Msg("server.backup.not_here").into())
    }
    pub(super) async fn for_verify(&self, id: &str, hash: &str, pinned: bool) -> Result<Snapshot> {
        match self.find(id, hash) {
            Ok(Some(row)) => return Ok(row),
            Ok(None) => {}
            // Legacy rows need a fresh provider match. A physically damaged
            // index still requires explicit refresh in sync_index(false).
            Err(error) if pinned && invalid_index(&error) => {}
            Err(error) => return Err(error),
        }
        // A backup may have reached restic but not the index. Reconcile
        // only for a caller who pinned the currently configured destination.
        ensure!(pinned, crate::language::Msg("server.backup.not_here"));
        // Keep intact receipts. If unrelated rows need upgrading, reconcile
        // those before serializing them with a new local checksum.
        let mut rows = Vec::new();
        let mut upgrade = false;
        Self::read_index(&self.cache(), |row| {
            if trust(&row)? == Trust::Intact {
                ensure!(
                    row.snapshot != hash || row.id == id,
                    crate::language::Msg("server.backup.wrong_instance")
                );
                rows.push(row);
            } else if row.snapshot != hash {
                upgrade = true;
            }
            Ok(())
        })?;
        if upgrade {
            self.sync_index(false).await?;
            return self.select(id, hash);
        }
        // With a lost index or a single legacy receipt, look up only the
        // approved full ID. restic can ignore host/tag filters for explicit
        // IDs, so validate the returned envelope as well as arivo-info.json.
        let found = catalog::list(
            self.command().args(["snapshots", "--json", hash]),
            &self.dir,
            &self.settings.namespace,
        )
        .await?;
        ensure!(
            found.len() == 1 && found.get(hash) == Some(&runtime::workload_id(id)),
            crate::language::Msg("server.backup.not_here")
        );
        let row = self
            .manifest(hash)
            .await
            .map_err(|e| crate::language::Msg("server.backup.read").because(e))?;
        ensure!(
            row.id == id,
            crate::language::Msg("server.backup.wrong_instance")
        );
        let warning = self.cache().with_extension("incomplete");
        if !warning.try_exists()? {
            write_atomic(&warning, "partial", 0o600)?;
        }
        rows.push(row.clone());
        rows.sort_by_key(|r| std::cmp::Reverse(r.created));
        self.save(&rows)?;
        Ok(row)
    }
    pub(super) async fn prepare_archive(&self) -> Result<()> {
        self.sync_index(false).await.map_err(|error| {
            if invalid_index(&error) {
                crate::language::Msg("server.backup.rebuild").because(error)
            } else {
                error
            }
        })?;
        Ok(())
    }
    pub async fn sync(&self) -> Result<Vec<Snapshot>> {
        Ok(self.sync_index(true).await?.rows)
    }
    async fn manifest(&self, hash: &str) -> Result<Snapshot> {
        let raw = output(
            self.command().args(["dump", hash, "/arivo-info.json"]),
            90,
            64 * 1024,
        )
        .await?;
        let mut row: Snapshot = serde_json::from_slice(&raw)?;
        row.validate()?;
        row.snapshot = hash.to_owned();
        row.checked = 0;
        row.verification = None;
        row.retention_pending = false;
        row.index_proof = None;
        row.history_known = Some(false);
        Ok(row)
    }
    async fn sync_index(&self, rebuild: bool) -> Result<Refreshed> {
        self.refresh_index(rebuild, &[]).await
    }

    async fn refresh_index(&self, rebuild: bool, forgotten: &[&str]) -> Result<Refreshed> {
        let catalog = catalog::list(
            self.command().args([
                "snapshots",
                "--json",
                "--host",
                &self.settings.namespace,
                "--tag",
                TAG,
            ]),
            &self.dir,
            &self.settings.namespace,
        )
        .await?;
        let mut current = BTreeMap::new();
        let result = Self::read_index(&self.cache(), |row| {
            current.insert(row.snapshot.clone(), (current.len(), trust(&row)?, row));
            Ok(())
        });
        let partial = match result {
            Ok(()) => false,
            Err(error) if rebuild && invalid_index(&error) => true,
            Err(error) => return Err(error),
        };
        let mut rows = Vec::new();
        let mut legacy_proofs = Vec::new();
        let warning = self.cache().with_extension("incomplete");
        // A subsequent listing can temporarily omit the unreadable snapshot.
        // Only an explicit full refresh may clear this persisted restriction.
        let pending = !rebuild && warning.try_exists()?;
        let mut unreadable = None;
        let mut failures = 0;
        let mut failed_time = Duration::ZERO;
        for (hash, owner) in catalog {
            let (order, row) = match current.remove(&hash) {
                Some((order, Trust::Intact, known)) if !partial => (order, known),
                previous => {
                    let started = tokio::time::Instant::now();
                    let mut row = match self.manifest(&hash).await {
                        Ok(row) => row,
                        Err(error)
                            if error.is::<std::io::Error>()
                                || error.is::<tokio::time::error::Elapsed>() =>
                        {
                            return Err(crate::language::Msg("server.backup.index_unavailable")
                                .because(error));
                        }
                        Err(_) => {
                            // A missing archive file and an unavailable backend
                            // both yield nonzero exit codes. Limit failed lookups
                            // under deployment.lock, then recheck the backend.
                            failures += 1;
                            failed_time += started.elapsed();
                            ensure!(
                                failures <= 16 && failed_time < Duration::from_secs(90),
                                crate::language::Msg("server.backup.descriptions")
                            );
                            unreadable.get_or_insert(hash);
                            continue;
                        }
                    };
                    if let Some((index, state, known)) = previous.filter(|(_, state, known)| {
                        *state != Trust::Damaged && known.same_archive(&row)
                    }) {
                        if state == Trust::Legacy && known.checked_before() {
                            legacy_proofs.push(rows.len());
                        }
                        row.history_known =
                            Some(state == Trust::Intact && !known.history_uncertain());
                        row.checked = known.checked;
                        row.verification = known.verification;
                        row.retention_pending = known.retention_pending;
                        (index, row)
                    } else {
                        (usize::MAX, row)
                    }
                }
            };
            ensure!(
                owner == crate::runtime::workload_id(&row.id),
                crate::language::Msg("server.backup.wrong_instance")
            );
            rows.push((order, row));
        }
        if unreadable.is_some() {
            output(self.command().args(["cat", "config"]), 15, 16384)
                .await
                .map_err(|e| crate::language::Msg("server.backup.disconnected").because(e))?;
        }
        // A syntactically complete page can still be missing a trusted row.
        // Only a deliberate refresh or our own successful forget can account
        // for its disappearance. Never erase such a receipt before a backup.
        ensure!(
            rebuild
                || current
                    .iter()
                    .all(|(hash, (_, trust, _))| *trust != Trust::Intact
                        || forgotten.contains(&hash.as_str())),
            crate::language::Msg("server.backup.unconfirmed")
        );
        if !legacy_proofs.is_empty() {
            // Before checksums a valid pair of IDs could have been swapped.
            // Same-second siblings can have identical metadata and sizes.
            // Do not guess which one the old local verification covered.
            let identity = |row: &Snapshot| (row.id.clone(), row.lineage.clone(), row.created);
            let mut counts = BTreeMap::<_, usize>::new();
            for (_, row) in &rows {
                *counts.entry(identity(row)).or_default() += 1;
            }
            for index in legacy_proofs {
                let row = &mut rows[index].1;
                if !pending && unreadable.is_none() && counts[&identity(row)] == 1 {
                    row.history_known = Some(true);
                } else {
                    row.checked = 0;
                    row.verification = None;
                }
            }
        }
        // Snapshot timestamps have only second precision. Retain the local
        // order for ties instead of relying on the provider's listing order.
        rows.sort_by_key(|(index, r)| (std::cmp::Reverse(r.created), *index));
        let rows: Vec<_> = rows.into_iter().map(|(_, r)| r).collect();
        if let Some(hash) = &unreadable {
            write_atomic(&warning, hash, 0o600)?;
        }
        self.save(&rows)?;
        if rebuild && unreadable.is_none() && warning.try_exists()? {
            fs::remove_file(warning)?;
            fs::File::open(&self.dir)?.sync_all()?;
        }
        Ok(Refreshed {
            rows,
            incomplete: pending || unreadable.is_some(),
        })
    }
    pub async fn archive(&self, stage: &Path, mut row: Snapshot) -> Result<Snapshot> {
        row.validate()?;
        row.history_known = None;
        row.index_proof = None;
        let tag = crate::runtime::workload_id(&row.id);
        write_atomic(
            &stage.join("arivo-info.json"),
            serde_json::to_vec(&row)?,
            0o600,
        )?;
        let raw = output(
            self.command().current_dir(stage).args([
                "backup",
                "--json",
                "--host",
                &self.settings.namespace,
                "--tag",
                TAG,
                "--tag",
                &tag,
                ".",
            ]),
            7200,
            16 * 1024 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.write").because(e))?;
        let result = String::from_utf8_lossy(&raw)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|r| r["message_type"] == "summary")
            .ok_or(crate::language::Msg("server.backup.write_confirmation"))?;
        row.snapshot = text(&result, "snapshot_id")?.into();
        ensure!(
            valid_hash(&row.snapshot),
            crate::language::Msg("server.backup.created_id")
        );
        if self.settings.kind != "temporary" {
            row.history_known = Some(true);
        }
        let publication = async {
            let mut entries = self.entries()?;
            entries.insert(0, row.clone());
            self.commit(entries, &mut row).await
        }
        .await;
        if let Err(error) = publication {
            if self.settings.kind == "temporary" {
                return Err(error);
            }
            // The archive is durable. Preserve its ID even if the local
            // receipt could not be published. Never repeat the capture.
            row.index_pending = true;
            row.retention_pending = false;
        }
        Ok(row)
    }

    // Publish the backup or verification result before starting maintenance.
    // If the process stops or restic fails, the receipt remains visible.
    async fn commit(&self, mut entries: Vec<Snapshot>, saved: &mut Snapshot) -> Result<()> {
        // A previous forget may already have removed the snapshot references.
        // A newer save or verification must not hide that pending prune.
        saved.retention_pending = entries.iter().any(|item| {
            item.id == saved.id && item.lineage == saved.lineage && item.retention_pending
        }) || !expired(&entries, saved, self.settings.keep as usize)
            .is_empty();
        for item in &mut entries {
            if item.id == saved.id && item.lineage == saved.lineage {
                item.retention_pending = false;
            }
        }
        *entries
            .iter_mut()
            .find(|v| v.snapshot == saved.snapshot)
            .ok_or(crate::language::Msg("server.backup.gone"))? = saved.clone();
        self.save(&entries)?;
        if saved.retention_pending {
            // The committed result must not turn into a failed verification
            // or trigger an automatic repeat of the backup.
            let _ = self.finish_retention(&entries, saved).await;
        }
        Ok(())
    }

    pub(super) async fn retry_retention(&self, saved: &mut Snapshot) -> Result<()> {
        ensure!(
            saved.retention_pending && valid_lineage(&saved.lineage),
            crate::language::Msg("server.backup.no_pending")
        );
        self.finish_retention(&self.entries()?, saved).await
    }

    async fn finish_retention(&self, entries: &[Snapshot], saved: &mut Snapshot) -> Result<()> {
        self.trim(entries, saved).await?;
        let mut current = self.select(&saved.id, &saved.snapshot)?;
        ensure!(
            current.same_archive(saved),
            crate::language::Msg("server.backup.data_changed")
        );
        current.retention_pending = false;
        self.record(&current)?;
        *saved = current;
        Ok(())
    }

    async fn trim(&self, entries: &[Snapshot], saved: &Snapshot) -> Result<()> {
        const UNCERTAIN: crate::language::Msg = crate::language::Msg("server.backup.uncertain");
        ensure!(!uncertain(entries, saved), UNCERTAIN);
        let keep = self.settings.keep as usize;
        let old = expired(entries, saved, keep);
        // A healthy index is mandatory for destructive retention. Only
        // an explicit full refresh may repair a malformed local cache.
        let current = self.sync_index(false).await?.complete()?;
        ensure!(!uncertain(&current, saved), UNCERTAIN);
        ensure!(
            current
                .iter()
                .any(|r| r.id == saved.id && r.snapshot == saved.snapshot),
            crate::language::Msg("server.backup.new_unavailable")
        );
        let eligible = expired(&current, saved, keep);
        let ids: Vec<_> = eligible
            .intersection(&old)
            .copied()
            .filter(|hash| *hash != saved.snapshot)
            .collect();
        for batch in ids.chunks(128) {
            output(
                self.command().args(["forget", "--quiet"]).args(batch),
                7200,
                2 * 1024 * 1024,
            )
            .await
            .map_err(|e| crate::language::Msg("server.backup.saved").because(e))?;
        }
        // Retry this step even when refresh already observed a completed
        // forget. Only a successful prune and reread acknowledge maintenance.
        output(
            self.command().args(["prune", "--quiet"]),
            7200,
            2 * 1024 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.prune").because(e))?;
        self.refresh_index(false, &ids).await?.complete()?;
        Ok(())
    }
    // Do not trust the encrypted size or the remote estimate. Ask restic
    // about the actual snapshot before creating any restored files.
    pub(super) async fn transfer_capacity(&self, row: &Snapshot, limit: u64) -> Result<()> {
        ensure!(
            valid_hash(&row.snapshot),
            crate::language::Msg("server.backup.id")
        );
        let raw = output(
            self.command()
                .args(["stats", "--mode", "restore-size", "--json", &row.snapshot]),
            900,
            16384,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.snapshot").because(e))?;
        let stats: Value = serde_json::from_slice(&raw)?;
        let bytes = stats["total_size"]
            .as_u64()
            .ok_or(crate::language::Msg("server.backup.snapshot_size"))?;
        ensure!(
            bytes <= limit
                && stats["total_file_count"]
                    .as_u64()
                    .is_some_and(|n| n <= 1_000_000),
            crate::language::Msg("server.backup.limits")
        );
        ensure!(
            crate::metrics::space(&self.dir)?.2 > bytes.saturating_add(100 * 1024 * 1024),
            crate::language::Msg("server.backup.space")
        );
        Ok(())
    }

    pub(super) async fn keep_allowed(&self, row: &Snapshot) -> Result<bool> {
        ensure!(
            valid_hash(&row.snapshot),
            crate::language::Msg("server.backup.missing_id")
        );
        let raw = output(
            self.command()
                .args(["dump", &row.snapshot, "/deployment.json"]),
            15,
            1024 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.restore_mode").because(e))?;
        recovery::keep_allowed(&raw, row, async {
            output(
                self.command().args(["dump", &row.snapshot, "/source.yaml"]),
                15,
                512 * 1024,
            )
            .await
            .map_err(|e| crate::language::Msg("server.backup.restore_mode").because(e))
        })
        .await
        .map_err(|e| crate::language::Msg("server.backup.instance").because(e))
    }

    pub async fn unpack(&self, row: &Snapshot, dir: &Path) -> Result<()> {
        ensure!(
            valid_hash(&row.snapshot),
            crate::language::Msg("server.backup.missing_id")
        );
        row.validate()?;
        output(
            self.command()
                .args(["restore", &row.snapshot, "--verify", "--quiet", "--target"])
                .arg(dir),
            7200,
            1024 * 1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.restore").because(e))?;
        let saved: Snapshot = serde_json::from_slice(&regular(dir, "arivo-info.json", 64 * 1024)?)?;
        ensure!(
            saved.same_archive(row),
            crate::language::Msg("server.backup.dataset")
        );
        Ok(())
    }
    pub fn record(&self, row: &Snapshot) -> Result<Vec<Snapshot>> {
        let mut all = self.entries()?;
        *all.iter_mut()
            .find(|i| i.snapshot == row.snapshot && i.same_archive(row))
            .ok_or(crate::language::Msg("server.backup.gone"))? = row.clone();
        self.save(&all)?;
        Ok(all)
    }
    pub async fn verified(&self, row: &mut Snapshot, maintain: bool) -> Result<()> {
        row.checked = now();
        row.verification
            .as_mut()
            .ok_or(crate::language::Msg("server.backup.restore_ack"))?
            .data = row.checked;
        ensure!(row.verified(), crate::language::Msg("server.backup.clock"));
        let mut all = self.entries()?;
        // We may have lost the true order of an equal-second pair during
        // reconstruction. An unrelated success in that second is insufficient.
        row.history_known = Some(true);
        for old in &mut all {
            if old.id == row.id && old.lineage == row.lineage && old.created < row.created {
                old.history_known = Some(true);
            }
        }
        *all.iter_mut()
            .find(|v| v.snapshot == row.snapshot && v.same_archive(row))
            .ok_or(crate::language::Msg("server.backup.gone"))? = row.clone();
        if maintain {
            self.commit(all, row).await
        } else {
            self.save(&all)
        }
    }
}
pub(super) fn invalid_index(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<serde_json::Error>()
        .is_some_and(|e| !e.is_io())
}
pub(super) fn status(root: &Path, data: &Value) -> Result<Value> {
    let mut query = listing::Query::parse(data)?;
    if data["protection"] == true {
        query.for_instance(root)?;
    }
    let mut cache = None;
    let mut keep = 0;
    let dir = work(root)?;
    let s = dir.join(SETTINGS);
    let mut result = json!({"executor":true,"backup_window":true,"data_verification":true,"backup_protocol":2,"index_protection":true,"installed":restic().is_file(),"local":local(root),"settings":null,"items":[]});
    result["trials"] = json!(recovery::trials(&work(root)?)?);
    if s.try_exists()? {
        let settings = Settings::load(root)?;
        result["destination"] = json!(settings.destination);
        result["settings"] = settings.public(root);
        keep = settings.keep as usize;
        // A status read must not create the archive, write a temporary
        // password or contact an external provider. Keep the authenticated
        // index visible even when restic or the local destination is gone.
        let location = settings.location(root);
        let source = Repository::cache_path(&dir, &location);
        if result["installed"] != true
            || (settings.kind == "local" && !Path::new(&location).join("config").is_file())
        {
            result["archive_unavailable"] = json!(true);
        }
        if !source.try_exists()? {
            result["index_error"] = json!(true);
        }
        if data.get("_backup_scope").is_none()
            && let Ok(raw) = runtime::read_limited(&source.with_extension("incomplete"), 64)
            && let Ok(marker) = std::str::from_utf8(&raw)
        {
            if valid_hash(marker) {
                result["unreadable_snapshot"] = json!(marker);
            } else if marker == "partial" {
                result["partial_index"] = json!(true);
            }
        }
        cache = Some(source);
    }
    if let Err(error) = query.page_from(&mut result, &[], keep, cache.as_deref()) {
        if !invalid_index(&error) {
            return Err(error);
        }
        query.page(&mut result, &[], keep)?;
        result["index_error"] = json!(true);
    }
    Ok(result)
}
pub(super) async fn configure(root: &Path, data: &Value) -> Result<Value> {
    ensure!(
        data["stored"] == true,
        crate::language::Msg("server.backup.save_password")
    );
    let settings: Settings = serde_json::from_value(data["settings"].clone())
        .map_err(|e| crate::language::Msg("server.backup.settings").because(e))?;
    let repo = Repository::new(root, settings)?;
    if data["initialize"] == true {
        output(
            repo.command().args(["init", "--repository-version", "2"]),
            180,
            16384,
        )
        .await
        .map_err(|e| crate::language::Msg("server.backup.create").because(e))?;
    }
    repo.sync().await?;
    write_atomic(
        &repo.dir.join(SETTINGS),
        serde_json::to_vec(&repo.settings)?,
        0o600,
    )?;
    status(root, &json!({}))
}

#[cfg(test)]
#[path = "../tests/cases/backup_retention.rs"]
mod retention_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn local_settings() -> Value {
        json!({"settings":{"kind":"local","password":"testing-secret-never-print","namespace":"sandbox","keep":1},"stored":true,"initialize":true})
    }

    #[test]
    fn status_keeps_last_evidence_without_creating_a_missing_archive() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = work(root)?;
        let settings = Settings {
            kind: "local".into(),
            namespace: "offline".into(),
            password: "local-only-private-test".into(),
            keep: 7,
            ..Default::default()
        };
        write_atomic(&dir.join(SETTINGS), serde_json::to_vec(&settings)?, 0o600)?;
        let location = settings.location(root);
        let fixture = Repository {
            pass: tempfile::NamedTempFile::new_in(&dir)?,
            dir,
            settings,
            location,
        };
        let row = Snapshot {
            id: "test:prod".into(),
            snapshot: digest("test"),
            release: "b".repeat(32),
            fingerprint: digest("test release"),
            created: 1000,
            checked: 2000,
            verification: Some(Verification {
                archive: 1500,
                services: 1700,
                data: 2000,
                ..Default::default()
            }),
            ..Default::default()
        };
        fixture.save(std::slice::from_ref(&row))?;
        let bytes = fs::read(fixture.cache())?;
        let result = status(root, &json!({"id":row.id}))?;
        assert_eq!(result["archive_unavailable"], true);
        assert_eq!(result["items"][0]["snapshot"], row.snapshot);
        assert_eq!(result["items"][0]["checked"], 2000);
        assert!(!result.to_string().contains("local-only-private-test"));
        assert!(!local(root).exists());
        assert_eq!(fs::read(fixture.cache())?, bytes);
        Ok(())
    }

    #[test]
    fn streamed_index_stays_readable_above_the_old_limit_and_rejects_bad_replacements() -> Result<()>
    {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().to_owned();
        let repo = Repository {
            settings: Settings {
                keep: 90,
                ..Default::default()
            },
            pass: tempfile::NamedTempFile::new_in(&dir)?,
            location: "index-fixture".into(),
            dir,
        };
        let exports = (1..=480)
            .map(|id| format!("sqlite-{id:04}.db"))
            .collect::<Vec<_>>();
        let rows = (0..2700)
            .map(|i| Snapshot {
                id: format!("group{}:prod", i / 90),
                snapshot: digest(format!("entry-{i}")),
                release: "a".repeat(32),
                fingerprint: digest(format!("deployment-{i}")),
                created: 5000 - i,
                checked: if i == 2699 { 8000 } else { 0 },
                verification: (i == 2699).then_some(Verification {
                    archive: 7000,
                    services: 7100,
                    data: 8000,
                    ..Default::default()
                }),
                exports: exports.clone(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        repo.save(&rows)?;
        assert!(repo.cache().metadata()?.len() > 16 * 1024 * 1024);
        let expected = rows.last().unwrap().clone();
        drop(rows);
        let last = repo.select(&expected.id, &expected.snapshot)?;
        assert!(last.verified() && last.same_archive(&expected));
        let mut page = json!({});
        listing::Query::parse(&json!({"id":expected.id,"limit":1,"offset":89}))?.page_from(
            &mut page,
            &[],
            90,
            Some(&repo.cache()),
        )?;
        assert_eq!(page["total"], 90);
        assert_eq!(page["items"][0]["snapshot"], expected.snapshot);
        assert_eq!(page["items"][0]["checked"], 8000);
        assert_eq!(page["instances"].as_array().unwrap().len(), 30);
        assert!(repo.save(&[Snapshot::default()]).is_err());
        assert!(repo.save(&[expected.clone(), expected.clone()]).is_err());
        assert!(repo.select(&expected.id, &expected.snapshot)?.verified());
        fs::write(repo.cache(), "{}")?;
        assert!(invalid_index(
            &repo.entries().err().context("invalid cache accepted")?
        ));
        Ok(())
    }

    #[test]
    fn keep_one_retains_the_last_verified_copy_until_a_new_check_succeeds() {
        let mut rows: Vec<_> = (1..=4)
            .rev()
            .map(|n| Snapshot {
                id: "one:dev".into(),
                lineage: "a".repeat(32),
                snapshot: digest(format!("row-{n}")),
                created: n,
                checked: if n == 1 { 2 } else { 0 },
                ..Default::default()
            })
            .collect();
        rows[1].id = "two:prod".into();
        let old = rows[3].snapshot.clone();
        let failed = rows[2].snapshot.clone();
        assert!(expired(&rows[2..], &rows[2], 1).is_empty());
        assert_eq!(
            expired(&rows, &rows[0], 1),
            BTreeSet::from([failed.as_str()])
        );
        assert!(expired(&rows, &rows[0], 2).is_empty());
        rows[0].checked = 5;
        rows[0].verification = Some(Verification {
            archive: 4,
            services: 5,
            data: 5,
            ..Default::default()
        });
        assert_eq!(
            expired(&rows, &rows[0], 1),
            BTreeSet::from([old.as_str(), failed.as_str()])
        );
    }
    #[test]
    fn destinations_and_secret_boundaries() -> Result<()> {
        let d = tempfile::tempdir()?;
        assert_eq!(status(d.path(), &json!({}))?["backup_window"], true);
        for (kind, options) in [
            (
                "s3",
                json!({"endpoint":"https://storage.example.org:9000","bucket":"arivo-storage","region":"eu","access_key":"AKEY","secret_key":"BSECRET"}),
            ),
            (
                "sftp",
                json!({"endpoint":"backup.example.org","login":"archive"}),
            ),
        ] {
            let mut cfg = local_settings()["settings"].clone();
            cfg["kind"] = json!(kind);
            cfg.as_object_mut()
                .unwrap()
                .extend(options.as_object().unwrap().clone());
            let mut s: Settings = serde_json::from_value(cfg)?;
            s.validate()?;
            let reply = s.public(d.path()).to_string();
            assert!(
                !reply.contains("testing-secret")
                    && !reply.contains("AKEY")
                    && !reply.contains("BSECRET")
            );
            assert!(s.location(d.path()).starts_with(kind));
            for bad in [
                "http://insecure.example.org",
                "example.org;touch",
                "https://person@storage.example.org",
                "https://storage.example.org?cmd=one",
            ] {
                s.endpoint = bad.into();
                assert!(s.validate().is_err());
            }
        }
        let mut bad: Settings = serde_json::from_value(local_settings()["settings"].clone())?;
        bad.namespace = "../escape".into();
        assert!(bad.validate().is_err());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires disposable TLS S3 and SFTP fixtures from tests/backup_providers.py"]
    async fn loopback_only_providers() -> Result<()> {
        let port = std::env::var("ARIVO_TEST_S3_PORT")?.parse::<u16>()?;
        ensure!(
            std::env::var_os("ARIVO_TEST_RESTIC").is_some(),
            "Use the loopback fixture"
        );
        let s3 = json!({"kind":"s3","endpoint":format!("https://127.0.0.1:{port}"),"bucket":"arivo-fixture","region":"us-east-1","access_key":"testing","secret_key":"testing"});
        let ssh = json!({"kind":"sftp","endpoint":"backup.invalid","login":"archive"});
        for config in [s3, ssh] {
            let d = tempfile::tempdir()?;
            let root = d.path();
            let mut opts = local_settings();
            opts["settings"]
                .as_object_mut()
                .unwrap()
                .extend(config.as_object().unwrap().clone());
            let kind = config["kind"].as_str().unwrap();
            configure(root, &opts)
                .await
                .with_context(|| format!("Opening {kind}"))?;
            let repo = Repository::open(root)?;
            let data = stage(root)?;
            write_atomic(
                &data.path().join("proof"),
                format!("verified-{kind}"),
                0o600,
            )?;
            let row = Snapshot {
                id: "test:prod".into(),
                fingerprint: digest(kind),
                release: "b".repeat(32),
                lineage: "a".repeat(32),
                created: now(),
                ..Default::default()
            };
            let saved = repo.archive(data.path(), row).await?;
            assert!(!saved.index_pending);
            fs::remove_file(repo.cache())?;
            assert_eq!(repo.sync().await?.len(), 1);
            assert!(repo.select(&saved.id, &saved.snapshot)?.history_uncertain());
            let restored = stage(root)?;
            repo.unpack(&saved, restored.path()).await?;
            assert_eq!(
                regular(restored.path(), "proof", 256)?,
                format!("verified-{kind}").as_bytes()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn encrypted_roundtrip_retention_and_damaged_credentials() -> Result<()> {
        if !restic().is_file() {
            ensure!(
                std::env::var_os("GITHUB_ACTIONS").is_none(),
                "CI needs restic"
            );
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let reply = configure(root, &local_settings()).await?;
        assert!(reply["installed"] == true && !reply.to_string().contains("testing-secret"));
        let revision = reply["destination"].clone();
        assert_eq!(status(root, &json!({}))?["destination"], revision);
        let mut reconnect = local_settings();
        reconnect["initialize"] = json!(false);
        let new = configure(root, &reconnect).await?;
        assert_ne!(new["destination"], revision);
        assert_eq!(new["settings"], reply["settings"]);
        assert_eq!(
            fs::metadata(work(root)?.join(SETTINGS))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let mut bad = local_settings();
        bad["initialize"] = json!(false);
        bad["settings"]["password"] = json!("incorrect-password-for-test");
        assert!(configure(root, &bad).await.is_err());
        let repo = Repository::open(root)?;
        let mut saved = Vec::new();
        for (n, id) in ["one:dev", "two:prod", "one:dev"].iter().enumerate() {
            let stage = stage(root)?;
            write_atomic(&stage.path().join("proof"), format!("data-{n}"), 0o600)?;
            let info = Snapshot {
                id: id.to_string(),
                lineage: "a".repeat(32),
                fingerprint: digest(format!("release-{n}")),
                release: "a".repeat(32),
                created: now(),
                ..Default::default()
            };
            saved.push(repo.archive(stage.path(), info).await?);
        }
        let latest = &saved[2];
        assert!(repo.select("one:dev", &saved[0].snapshot).is_err());
        assert!(repo.select("two:prod", &latest.snapshot).is_err());
        fs::remove_file(repo.cache())?;
        assert_eq!(repo.sync().await?.len(), 2);
        let mut restored = repo.select("one:dev", &latest.snapshot)?;
        let dest = stage(root)?;
        repo.unpack(&restored, dest.path()).await?;
        assert_eq!(regular(dest.path(), "proof", 256)?, b"data-2");
        assert_eq!(restored.checked, 0);
        assert!(repo.verified(&mut restored, true).await.is_err());
        restored.verification = Some(Verification {
            archive: now(),
            services: now(),
            data: 0,
            ..Default::default()
        });
        repo.verified(&mut restored, true).await?;
        assert!(repo.select("one:dev", &latest.snapshot)?.checked > 0);
        // A failed check never enters verified(). Both the failed snapshot
        // and a later replacement must leave the known-good copy available.
        for n in 3..=4 {
            let stage = stage(root)?;
            write_atomic(&stage.path().join("proof"), format!("data-{n}"), 0o600)?;
            let mut next = repo
                .archive(
                    stage.path(),
                    Snapshot {
                        id: "one:dev".into(),
                        lineage: "a".repeat(32),
                        fingerprint: digest(format!("release-{n}")),
                        release: "b".repeat(32),
                        created: now(),
                        ..Default::default()
                    },
                )
                .await?;
            assert_eq!(repo.sync().await?.len(), 3);
            assert!(repo.select("one:dev", &latest.snapshot)?.verified());
            if n == 4 {
                let check = super::super::stage(root)?;
                repo.unpack(&next, check.path()).await?;
                assert_eq!(regular(check.path(), "proof", 256)?, b"data-4");
                next.verification = Some(Verification {
                    archive: now(),
                    services: now(),
                    data: 0,
                    ..Default::default()
                });
                repo.verified(&mut next, true).await?;
                assert!(repo.select("one:dev", &next.snapshot)?.verified());
                assert!(repo.select("one:dev", &latest.snapshot).is_err());
                assert_eq!(repo.sync().await?.len(), 2);
            }
        }
        assert!(repo.select("two:prod", &saved[1].snapshot).is_ok());
        use std::io::Write;
        let known = repo
            .entries()?
            .into_iter()
            .find(Snapshot::verified)
            .context("no verified snapshot")?;
        fs::OpenOptions::new()
            .append(true)
            .open(repo.cache())?
            .write_all(b"truncated")?;
        let partial = status(root, &json!({}))?;
        assert_eq!(partial["index_error"], true);
        assert!(
            partial["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["snapshot"] == known.snapshot)
        );
        assert!(repo.sync_index(false).await.is_err());
        assert!(repo.entries().is_err());
        assert_eq!(repo.sync().await?.len(), 2);
        assert!(repo.select(&known.id, &known.snapshot)?.verified());
        assert_eq!(repo.entries()?.len(), 2);
        Ok(())
    }
}
