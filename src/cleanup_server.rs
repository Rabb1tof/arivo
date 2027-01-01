//! Server-wide retention. Rules contain a supported source and a minimum
//! age, never a shell command, glob or recursive deletion request.
use super::*;
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};

pub(super) const JOURNAL: usize = 4;
const LOGS: usize = 5;
const APT: usize = 6;
const CUSTOM: usize = 7;
const CACHE: &str = "/var/cache/apt/archives";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Sources {
    journal: Option<u16>,
    rotated: Option<u16>,
    apt: Option<u16>,
    folders: Vec<Folder>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Folder {
    path: String,
    days: u16,
    kind: Kind,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Rotated,
    Logs,
    Temporary,
    Cache,
}

impl Sources {
    pub(super) fn retention_text(&self) -> Vec<crate::language::Text> {
        use crate::language::Text;
        let mut lines = vec![];
        for (key, age) in [
            ("server.approval_cleanup.journal", self.journal),
            ("server.approval_cleanup.rotated", self.rotated),
            ("server.approval_cleanup.apt", self.apt),
        ] {
            if let Some(days) = age {
                lines.push(Text {
                    key,
                    args: json!({"days":days}),
                });
            }
        }
        for f in &self.folders {
            let key = match f.kind {
                Kind::Rotated => "server.approval_cleanup.folder_rotated",
                Kind::Logs => "server.approval_cleanup.folder_log",
                Kind::Temporary => "server.approval_cleanup.folder_temp",
                Kind::Cache => "server.approval_cleanup.folder_cache",
            };
            lines.push(Text {
                key,
                args: json!({"path":f.path,"days":f.days}),
            });
        }
        lines
    }
    pub(super) fn retention(&self) -> Vec<String> {
        let mut rows = Vec::new();
        for (name, age) in [
            (
                "Ротация журнала systemd всех служб, включая SSH",
                self.journal,
            ),
            ("Прежние журналы /var/log", self.rotated),
            ("Кэш APT", self.apt),
        ] {
            if let Some(d) = age {
                rows.push(format!("{name} · {d} дн."));
            }
        }
        for f in &self.folders {
            let kind = match f.kind {
                Kind::Rotated => "логи после ротации",
                Kind::Logs => "логи, включая закрытые .log",
                Kind::Temporary => "временные файлы",
                Kind::Cache => "файлы .cache",
            };
            rows.push(format!("{} · {kind} · {} дн.", f.path, f.days));
        }
        rows
    }
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.journal.is_some()
                || self.rotated.is_some()
                || self.apt.is_some()
                || !self.folders.is_empty(),
            crate::language::Msg("server.ops.file_source")
        );
        ensure!(
            [self.journal, self.rotated, self.apt]
                .into_iter()
                .flatten()
                .chain(self.folders.iter().map(|f| f.days))
                .all(|d| (1..=3650).contains(&d)),
            crate::language::Msg("server.ops.file_retention")
        );
        ensure!(
            self.folders.len() <= 12,
            crate::language::Msg("server.ops.folder_count")
        );
        let mut paths = BTreeSet::new();
        for f in &self.folders {
            let Some(relative) = f.path.strip_prefix('/') else {
                bail!(crate::language::Msg("server.ops.folder_path"))
            };
            let parts: Vec<_> = relative.split('/').collect();
            let leaf = match f.kind {
                Kind::Rotated | Kind::Logs => matches!(parts.last(), Some(&"logs" | &"log")),
                Kind::Temporary => matches!(parts.last(), Some(&"tmp" | &"temp")),
                Kind::Cache => parts.last() == Some(&"cache"),
            };
            ensure!(
                crate::util::safe_file(relative).is_ok()
                    && relative.len() <= 240
                    && (3..=8).contains(&parts.len())
                    && matches!(parts[0], "srv" | "opt")
                    && leaf
                    && !parts.iter().any(|p| p.starts_with('.')
                        || matches!(*p, "arivo" | "backups" | "docker" | "volumes" | "secrets")),
                crate::language::Msg("server.ops.folder_suffix")
            );
            ensure!(
                paths.insert(&f.path),
                crate::language::Msg("server.ops.chosen")
            );
        }
        Ok(())
    }
}

fn rotated(name: &str) -> bool {
    let (base, compressed) = [".gz", ".xz", ".zst", ".bz2"]
        .iter()
        .find_map(|ext| name.strip_suffix(ext).map(|s| (s, true)))
        .unwrap_or((name, false));
    if compressed && base.ends_with(".log") {
        return true;
    }
    for sep in ['.', '-'] {
        if let Some((log, suffix)) = base.rsplit_once(sep)
            && (log.ends_with(".log")
                || matches!(log, "syslog" | "messages" | "daemon" | "debug" | "kern"))
            && (suffix == "old"
                || ((1..=8).contains(&suffix.len()) && suffix.bytes().all(|b| b.is_ascii_digit())))
        {
            return true;
        }
    }
    false
}

fn matches_name(name: &str, kind: usize, rule: Kind) -> bool {
    if name.starts_with('.')
        || name.len() > 240
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.+%~:".contains(&c))
    {
        return false;
    }
    if kind == APT {
        return name.ends_with(".deb") && name.matches('_').count() >= 2;
    }
    if kind == LOGS
        && ["auth.", "audit.", "secure.", "fail2ban."]
            .iter()
            .any(|s| name.starts_with(s))
    {
        return false;
    }
    match rule {
        Kind::Rotated => rotated(name),
        Kind::Logs => rotated(name) || name.ends_with(".log"),
        Kind::Temporary => [".tmp", ".part", ".temp"].iter().any(|s| name.ends_with(s)),
        Kind::Cache => name.ends_with(".cache"),
    }
}

fn path(dir: &fs::File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

fn local(mounts: &str, base: &Path, relative: &str) -> bool {
    let boundary = match relative.split('/').next() {
        Some("srv") => "srv",
        Some("opt") => "opt",
        Some("var") if relative.starts_with("var/log") => "var/log",
        Some("var") => "var/cache",
        _ => return false,
    };
    crate::disks::local_directory(
        mounts,
        &base.join(relative),
        &base.join(boundary),
        matches!(boundary, "opt" | "srv"),
    )
}

// Walk from a trusted root. Check the mount table before even opening
// a potentially remote path. Never follow symbolic links.
fn pin(base: &Path, folder: &str, mounts: &str) -> Result<fs::File> {
    let relative = folder
        .strip_prefix('/')
        .ok_or(crate::language::Msg("server.ops.path"))?;
    crate::util::safe_file(relative)?;
    ensure!(
        local(mounts, base, relative),
        crate::language::Text {
            key: "server.checks.mounts",
            args: serde_json::json!({"folder": folder.to_string()})
        }
    );
    crate::sources::open(base, relative, false).map_err(|_| {
        anyhow::anyhow!(crate::language::Text {
            key: "server.checks.directory",
            args: serde_json::json!({"folder": folder.to_string()})
        })
    })
}

type Inode = (u64, u64);
fn open_files() -> Result<BTreeSet<Inode>> {
    let mut files = BTreeSet::new();
    let mut left = 262144usize;
    for proc in fs::read_dir("/proc")? {
        let proc = proc?;
        if proc.file_name().to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        #[cfg(test)]
        if proc.file_name().to_string_lossy() != std::process::id().to_string() {
            continue;
        }
        let fds = match fs::read_dir(proc.path().join("fd")) {
            Ok(fds) => fds,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                bail!(crate::language::Msg("server.ops.open_files"))
            }
        };
        for fd in fds {
            left = left
                .checked_sub(1)
                .ok_or(crate::language::Msg("server.ops.open_limit"))?;
            match fs::metadata(fd?.path()) {
                Ok(m) if m.is_file() => {
                    files.insert((m.dev(), m.ino()));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    bail!(crate::language::Msg("server.ops.in_use"))
                }
            }
        }
    }
    Ok(files)
}

fn identity(name: &str, m: &fs::Metadata) -> String {
    digest(format!(
        "server:{name}:{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec(),
        m.mtime(),
        m.mtime_nsec()
    ))
}

#[derive(Default, Serialize)]
pub(super) struct Inspection {
    rotated: usize,
    apt: usize,
    custom: usize,
    active: usize,
    recent: usize,
    unrotated: usize,
    skipped: usize,
    journal_usage: Option<u64>,
    #[serde(skip)]
    inspected: usize,
    #[serde(skip)]
    busy: Option<BTreeSet<Inode>>,
}

impl Inspection {
    fn folder(
        &mut self,
        base: &Path,
        rule: &Folder,
        mounts: &str,
        kind: usize,
        items: &mut Vec<Candidate>,
    ) -> Result<()> {
        let dir = pin(base, &rule.path, mounts)?;
        for entry in fs::read_dir(path(&dir))? {
            self.inspected += 1;
            ensure!(
                self.inspected <= 50000,
                crate::language::Msg("server.ops.file_count")
            );
            let e = entry?;
            let name = e.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !matches_name(name, kind, rule.kind) {
                if kind == LOGS && (name.ends_with(".log") || name == "syslog") {
                    self.unrotated += 1;
                }
                continue;
            }
            let m = fs::symlink_metadata(e.path())?;
            if !m.is_file() || m.nlink() != 1 || m.dev() != dir.metadata()?.dev() {
                self.skipped += 1;
                continue;
            }
            if age(&m) < i64::from(rule.days) {
                self.recent += 1;
                continue;
            }
            if self.busy.is_none() {
                self.busy = Some(open_files()?);
            }
            if self
                .busy
                .as_ref()
                .is_some_and(|busy| busy.contains(&(m.dev(), m.ino())))
            {
                self.active += 1;
                continue;
            }
            let name = format!("{}/{name}", rule.path);
            items.push(Candidate {
                kind,
                id: identity(&name, &m),
                name,
                age: age(&m),
                bytes: m.blocks().saturating_mul(512),
                paths: vec![],
                native: false,
                tags: BTreeMap::new(),
                caption: None,
            });
            match kind {
                LOGS => self.rotated += 1,
                APT => self.apt += 1,
                _ => self.custom += 1,
            }
        }
        Ok(())
    }
}

// Use the allocated blocks of local journal files, not a localized
// journalctl summary. Bytes in active files are NOT a deletion estimate.
fn journal_usage(base: &Path) -> Result<u64> {
    let mut bytes = 0u64;
    let machine = fs::read_to_string(base.join("etc/machine-id"))?;
    let machine = machine.trim();
    ensure!(
        machine.len() == 32 && machine.bytes().all(|b| b.is_ascii_hexdigit()),
        crate::language::Msg("server.ops.node_id")
    );
    for folder in ["var/log/journal", "run/log/journal"] {
        let local = base.join(folder).join(machine);
        if !local.try_exists()? {
            continue;
        }
        for e in fs::read_dir(&local)?.take(10000) {
            let e = e?;
            if e.file_type()?.is_file() && e.file_name().to_string_lossy().ends_with(".journal") {
                bytes = bytes.saturating_add(e.metadata()?.blocks().saturating_mul(512));
            }
        }
    }
    Ok(bytes)
}

pub(super) fn scan(base: &Path, rules: &Sources, items: &mut Vec<Candidate>) -> Result<Inspection> {
    let mut found = Inspection::default();
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    if let Some(days) = rules.rotated {
        let rule = Folder {
            path: "/var/log".into(),
            days,
            kind: Kind::Rotated,
        };
        found.folder(base, &rule, &mounts, LOGS, items)?;
        let dir = pin(base, "/var/log", &mounts)?;
        for entry in fs::read_dir(path(&dir))? {
            let e = entry?;
            let name = e.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !e.file_type()?.is_dir()
                || matches!(name, "audit" | "private" | "journal" | "installer")
                || name.starts_with('.')
                || crate::util::safe_file(name).is_err()
            {
                continue;
            }
            if !local(&mounts, base, &format!("var/log/{name}")) {
                found.skipped += 1;
                continue;
            }
            found.folder(
                base,
                &Folder {
                    path: format!("/var/log/{name}"),
                    days,
                    kind: Kind::Rotated,
                },
                &mounts,
                LOGS,
                items,
            )?;
        }
    }
    if let Some(days) = rules.apt
        && local(&mounts, base, &CACHE[1..])
        && base.join(&CACHE[1..]).try_exists()?
    {
        found.folder(
            base,
            &Folder {
                path: CACHE.into(),
                days,
                kind: Kind::Cache,
            },
            &mounts,
            APT,
            items,
        )?;
    }
    for f in &rules.folders {
        found.folder(base, f, &mounts, CUSTOM, items)?;
    }
    if let Some(days) = rules.journal {
        ensure!(
            base.join("usr/bin/journalctl").is_file()
                && base.join("run/systemd/journal/socket").try_exists()?,
            crate::language::Msg("server.ops.journal")
        );
        found.journal_usage = journal_usage(base).ok();
        items.push(Candidate {
            kind: JOURNAL,
            name: format!(
                "Ротация и очистка системного журнала за пределами срока хранения · {days} дн."
            ),
            bytes: 0,
            age: days.into(),
            id: digest(format!("systemd-journal:{days}")),
            caption: Some(Text {
                key: "server.clean_run.rotate",
                args: json!({"count":days}),
            }),
            paths: vec![],
            native: false,
            tags: BTreeMap::new(),
        });
    }
    Ok(found)
}

// APT uses a POSIX record lock rather than flock(2). An OFD lock conflicts
// with that lock and lives for the full cleanup even if another FD closes.
fn apt_lock(base: &Path) -> Result<fs::File> {
    let dir = pin(base, CACHE, &fs::read_to_string("/proc/self/mountinfo")?)?;
    let fd = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o640)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path(&dir).join("lock"))?;
    ensure!(
        fd.metadata()?.is_file(),
        crate::language::Msg("server.ops.apt_lock")
    );
    // SAFETY: all-zero is a valid, whole-file flock. The fd and struct
    // are valid for the duration of this synchronous fcntl request.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    let result = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_OFD_SETLK, &lock) };
    ensure!(result == 0, super::Failure::AptBusy);
    Ok(fd)
}

fn checked(
    base: &Path,
    c: &Candidate,
    busy: &BTreeSet<Inode>,
    mounts: &str,
) -> Result<(fs::File, PathBuf)> {
    let (parent, name) = c
        .name
        .rsplit_once('/')
        .ok_or(crate::language::Msg("server.ops.file_name"))?;
    let dir = pin(base, parent, mounts)?;
    let file = path(&dir).join(name);
    let meta = fs::symlink_metadata(&file)?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && !busy.contains(&(meta.dev(), meta.ino()))
            && c.id == identity(&c.name, &meta),
        crate::language::Msg("server.ops.file_changed")
    );
    Ok((dir, file))
}

pub(super) fn remove(
    base: &Path,
    items: &[Candidate],
    deadline: Option<i64>,
    started: &mut bool,
) -> Result<bool> {
    let files = items.iter().filter(|c| c.kind > JOURNAL);
    if files.clone().next().is_none() {
        return Ok(true);
    }
    let _lock = items
        .iter()
        .any(|c| c.kind == APT)
        .then(|| apt_lock(base))
        .transpose()?;
    let busy = open_files()?;
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    for c in files.clone() {
        checked(base, c, &busy, &mounts)?;
    }
    if deadline.is_some_and(|end| now() >= end) {
        return Ok(false);
    }
    for c in files {
        let (_dir, file) = checked(base, c, &busy, &mounts)?;
        fs::remove_file(file).map_err(|error| {
            Text {
                key: "server.clean_run.file",
                args: json!({"path":c.name}),
            }
            .because(error)
        })?;
        *started = true;
    }
    Ok(true)
}

pub(super) async fn rotate(base: &Path, days: i64) -> Result<Option<u64>> {
    ensure!(
        base == Path::new("/") && (1..=3650).contains(&days),
        crate::language::Msg("server.ops.journal_retention")
    );
    let before = journal_usage(base).ok();
    output(
        program("/usr/bin/journalctl").args(["--rotate", &format!("--vacuum-time={days}days")]),
        60,
        1024 * 1024,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ops.rotation").because(error))?;
    Ok(before
        .zip(journal_usage(base).ok())
        .map(|(a, b)| a.saturating_sub(b)))
}

#[cfg(test)]
#[path = "../tests/cases/cleanup_server.rs"]
mod tests;
