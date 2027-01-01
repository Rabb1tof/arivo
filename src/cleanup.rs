use crate::{
    broker::{Task, output, program},
    deploy::Deployment,
    language::{Msg, Text},
    node::Node,
    now,
    runtime::{APPS, read_limited},
    util::{digest, field},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[path = "cleanup_schedule.rs"]
mod schedule;
#[path = "cleanup_server.rs"]
mod server;

// An opaque directory cookie can exceed JavaScript's safe integer range.
// The client never supplies a path. Each position belongs to one directory
// and to the exact settings under which it was inspected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Position {
    offset: String,
    stamp: String,
}
type Positions = [Option<Position>; 2];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    directories: Option<Positions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    images: Option<Position>,
    skip: usize,
    batch: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct Policy {
    mode: String,
    days: [i64; 4],
    selected: [bool; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<server::Sources>,
    // Server-assigned salt for the manual broker plan. Never accepted
    // from a client or persisted as part of the settings.
    #[serde(rename = "_approval", skip_serializing_if = "Option::is_none")]
    approval: Option<uuid::Uuid>,
    #[serde(rename = "_cursor", skip_serializing_if = "Option::is_none")]
    cursor: Option<Cursor>,
    weekday: u8,
    hour: u8,
    minute: u8,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            mode: "off".into(),
            days: [14, 30, 7, 30],
            selected: [true, false, true, false],
            server: None,
            approval: None,
            cursor: None,
            weekday: 7,
            hour: 4,
            minute: 0,
        }
    }
}
impl Policy {
    fn positions(&self) -> Option<&Positions> {
        self.cursor.as_ref()?.directories.as_ref()
    }

    fn image_position(&self) -> Option<&Position> {
        self.cursor.as_ref()?.images.as_ref()
    }

    fn continuing(&self) -> bool {
        self.positions().is_some() || self.image_position().is_some()
    }

    fn submitted(value: &Value) -> Result<Self> {
        ensure!(
            value.get("_approval").is_none() && value.get("_cursor").is_none(),
            crate::language::Msg("server.ops.reload_policy")
        );
        let p: Self = serde_json::from_value(value.clone())
            .map_err(|error| crate::language::Msg("server.ops.cleanup_config").because(error))?;
        p.validate()?;
        Ok(p)
    }

    fn frequency(&self) -> String {
        let days = [
            "Ежедневно",
            "Понедельник",
            "Вторник",
            "Среда",
            "Четверг",
            "Пятница",
            "Суббота",
            "Воскресенье",
        ];
        if self.mode == "off" {
            return "Вручную, без расписания".to_owned();
        }
        let mode = if self.automatic() {
            "Автоочистка"
        } else {
            "Только отчёт"
        };
        format!(
            "{mode} · {} · {:02}:{:02} МСК",
            days[usize::from(self.weekday)],
            self.hour,
            self.minute
        )
    }
    fn retention(&self) -> String {
        let mut lines = [
            "Архивы Arivo",
            "Образы Docker",
            "Временные файлы и незавершённые сборки Arivo",
            "Старые версии приложений",
        ]
        .into_iter()
        .enumerate()
        .filter(|(i, _)| self.selected[*i])
        .map(|(i, label)| format!("{label} · {} дн.", self.days[i]))
        .collect::<Vec<_>>();
        if let Some(server) = &self.server {
            lines.extend(server.retention());
        }
        if lines.is_empty() {
            "Нет выбранных источников".to_owned()
        } else {
            lines.join("\n")
        }
    }
    fn frequency_text(&self) -> crate::language::Text {
        use crate::language::{Msg, Text};
        if self.mode == "off" {
            return Msg("server.approval_cleanup.manual").into();
        }
        let day = Msg([
            "server.approval_cleanup.daily",
            "server.approval_cleanup.mon",
            "server.approval_cleanup.tue",
            "server.approval_cleanup.wed",
            "server.approval_cleanup.thu",
            "server.approval_cleanup.fri",
            "server.approval_cleanup.sat",
            "server.approval_cleanup.sun",
        ][usize::from(self.weekday)]);
        Text {
            key: if self.automatic() {
                "server.approval_cleanup.auto"
            } else {
                "server.approval_cleanup.report"
            },
            args: json!({"day":day.presentation(),"time":format!("{:02}:{:02}",self.hour,self.minute)}),
        }
    }
    fn retention_text(&self) -> Vec<crate::language::Text> {
        use crate::language::{Msg, Text};
        let mut lines = [
            "server.approval_cleanup.archive",
            "server.approval_cleanup.images",
            "server.approval_cleanup.temp",
            "server.approval_cleanup.releases",
        ]
        .into_iter()
        .enumerate()
        .filter(|(index, _)| self.selected[*index])
        .map(|(index, key)| Text {
            key,
            args: json!({"days":self.days[index]}),
        })
        .collect::<Vec<_>>();
        if let Some(host) = &self.server {
            lines.extend(host.retention_text());
        }
        if lines.is_empty() {
            lines.push(Msg("server.approval_cleanup.empty").into());
        }
        lines
    }
    pub(crate) fn review(
        current: &Value,
        request: &Value,
        labels: &mut crate::review_text::ReviewText,
    ) -> Result<(Value, bool)> {
        let prev = Self::submitted(&current["policy"])?;
        let next = Self::submitted(&request["policy"])?;
        ensure!(
            current["revision"].is_string(),
            crate::language::Msg("server.ops.cleanup_agent")
        );
        if let Some(value) = request.get("expected") {
            ensure!(
                Self::submitted(value)? == prev,
                crate::language::Msg("server.ops.rules_changed")
            );
        }
        ensure!(
            request
                .get("expected_revision")
                .is_none_or(|v| *v == current["revision"]),
            crate::language::Msg("server.ops.schedule_changed")
        );
        labels.set("Сейчас", prev.frequency_text());
        labels.set("После сохранения", next.frequency_text());
        labels.lines("Текущие сроки", prev.retention_text());
        labels.lines("Новые сроки", next.retention_text());
        labels.set(
            "Удаление",
            crate::language::Msg(if next.automatic() {
                "server.approval_cleanup.automatic"
            } else if next.mode == "report" {
                "server.review_value.off"
            } else {
                "server.approval_cleanup.confirm"
            }),
        );
        Ok((
            json!({
                "Сейчас":prev.frequency(),"Текущие сроки":prev.retention(),
                "После сохранения":next.frequency(),"Новые сроки":next.retention(),
                "Удаление":if next.automatic(){"По расписанию без дополнительных подтверждений"}else if next.mode=="report"{"Выключено"}else{"Только после отдельного просмотра и подтверждения"}
            }),
            next.automatic(),
        ))
    }
    pub(crate) fn host_files(&self) -> bool {
        self.server.is_some()
    }
    pub(crate) fn automatic(&self) -> bool {
        self.mode == "auto"
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.mode.as_str(), "off" | "report" | "auto")
                && self.hour < 24
                && self.minute < 60
                && self.weekday <= 7,
            crate::language::Msg("server.ops.schedule")
        );
        ensure!(
            self.days.iter().all(|d| (1..=3650).contains(d)),
            crate::language::Msg("server.ops.days")
        );
        if let Some(server) = &self.server {
            server.validate()?;
        }
        ensure!(
            self.mode == "off" || self.host_files() || self.selected.iter().any(|b| *b),
            crate::language::Msg("server.ops.categories")
        );
        Ok(())
    }
    fn due(&self, t: i64) -> bool {
        self.slot(t).is_some_and(|slot| t - slot < 60)
    }
}
#[derive(Serialize)]
struct Candidate {
    kind: usize,
    name: String,
    bytes: u64,
    age: i64,
    id: String,
    #[serde(skip)]
    paths: Vec<PathBuf>,
    #[serde(skip)]
    native: bool,
    #[serde(skip)]
    tags: BTreeMap<String, String>,
    // Excluded from the serialized v1 candidate and its confirmation hash.
    #[serde(skip)]
    caption: Option<Text>,
}
impl Candidate {
    fn release(
        dir: &Path,
        apps: &Path,
        account: (&str, &str),
        name: &str,
        version: Option<String>,
        age: i64,
        native: bool,
    ) -> Result<Self> {
        let (owner, instance) = account;
        let control = dir.join(name);
        let tags = crate::containers::release_images(&control, instance, name)?;
        let mut signature = Sha256::new();
        signature.update(serde_json::to_vec(&(instance, name, &tags))?);
        let mut paths = vec![control];
        let base = apps.join(instance);
        for p in [base.join(name), base.join(format!("{name}.sh"))] {
            if p.try_exists()? {
                paths.push(p);
            }
        }
        let bytes = paths
            .iter()
            .try_fold(0u64, |sum, path| {
                total(path, 0, &mut 100_000, &mut signature).map(|size| sum.saturating_add(size))
            })
            .map_err(|error| {
                let key = match crate::problem::presentation(&error).map(|p| p.key) {
                    Some("server.ops.auto_dir") => "server.ops.release_dir",
                    Some("server.ops.objects") => "server.ops.release_objects",
                    _ => return anyhow::anyhow!("{owner} · {name}. {error}"),
                };
                anyhow::Error::new(crate::language::Text {
                    key,
                    args: json!({"owner":owner,"release":name}),
                })
            })?;
        let id = data_encoding::HEXLOWER.encode(&signature.finalize());
        let kind = if version.is_some() { 3 } else { 2 };
        let mut caption = match version.as_deref() {
            Some(version) => Text::literal(format!("{owner} · {version}")),
            None => Text {
                key: "server.clean_run.aborted_build",
                args: json!({"owner":owner}),
            },
        };
        // Open previews also bind these original, byte-exact names.
        let mut name = format!(
            "{owner} · {}",
            version.as_deref().unwrap_or("незавершённая сборка")
        );
        if !tags.is_empty() {
            name.push_str(&format!(" · тегов релиза: {}", tags.len()));
            caption = Text {
                key: "server.clean_run.tags",
                args: json!({"message":caption,"count":tags.len()}),
            };
        }
        Ok(Self {
            kind,
            id,
            name,
            bytes,
            age,
            paths,
            native,
            tags,
            caption: Some(caption),
        })
    }
}
fn age(meta: &fs::Metadata) -> i64 {
    (now() - meta.mtime()).max(0) / 86400
}
fn total(dir: &Path, depth: u8, left: &mut usize, state: &mut Sha256) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    ensure!(
        depth < 40 && *left > 0,
        crate::language::Msg("server.ops.auto_dir")
    );
    *left -= 1;
    let m = fs::symlink_metadata(dir)?;
    let path = dir.as_os_str().as_bytes();
    state.update((path.len() as u64).to_le_bytes());
    state.update(path);
    for value in [
        m.dev(),
        m.ino(),
        m.len(),
        m.blocks(),
        m.ctime() as u64,
        m.ctime_nsec() as u64,
        m.mtime() as u64,
        m.mtime_nsec() as u64,
    ] {
        state.update(value.to_le_bytes());
    }
    let mut bytes = m.blocks().saturating_mul(512);
    if m.is_dir() {
        if depth == 0 {
            crate::uninstall::check_tree(dir)?;
        }
        let mut files = fs::read_dir(dir)?
            .take(*left + 1)
            .collect::<std::io::Result<Vec<_>>>()?;
        ensure!(
            files.len() <= *left,
            crate::language::Msg("server.ops.objects")
        );
        files.sort_by_key(|f| f.file_name());
        for file in files {
            bytes = bytes.saturating_add(total(&file.path(), depth + 1, left, state)?);
        }
    }
    Ok(bytes)
}
fn directories(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.exists() {
        return Ok(vec![]);
    }
    let mut res = vec![];
    for e in fs::read_dir(path)? {
        let entry = e?;
        if entry.file_type()?.is_dir() {
            res.push(entry.path())
        }
    }
    Ok(res)
}
// A systemd process may write databases and other user state anywhere
// below its working directory. Git builds are not disposable checkouts
// here. Only a documented single-file install can have an expendable app.
fn native_disposable(work: &Path, copy: bool) -> Result<bool> {
    if work.is_symlink() {
        return Ok(false);
    }
    if !work.try_exists()? {
        return Ok(true);
    }
    if !fs::symlink_metadata(work)?.is_dir() {
        return Ok(false);
    }
    for entry in fs::read_dir(work)? {
        let entry = entry?;
        let m = fs::symlink_metadata(entry.path())?;
        if !copy
            || entry.file_name() != "app"
            || !m.is_file()
            || m.nlink() != 1
            || m.mode() & 0o777 != 0o500
        {
            return Ok(false);
        }
    }
    Ok(true)
}

// Never remove this tree recursively. If any file arrives after review,
// remove_dir fails and the release metadata is retained for inspection.
fn remove_native(work: &Path) -> Result<()> {
    ensure!(
        native_disposable(work, true)?,
        crate::language::Msg("server.ops.changed_dir")
    );
    let app = work.join("app");
    if app.try_exists()? {
        fs::remove_file(app)?;
    }
    fs::remove_dir(work)?;
    Ok(())
}
fn pending_migration(dir: &Path) -> Result<bool> {
    let file = dir.join(crate::backups::migration::PENDING);
    Ok(file.is_symlink() || file.try_exists()?)
}

#[cfg(test)]
fn file_candidates(root: &Path, apps: &Path, rules: &Policy) -> Result<Vec<Candidate>> {
    discover_files(
        root,
        apps,
        rules,
        &mut Vec::new(),
        &mut 0,
        &mut Positions::default(),
    )
}

fn discover_files(
    root: &Path,
    apps: &Path,
    rules: &Policy,
    protected_migrations: &mut Vec<String>,
    protected_work: &mut usize,
    next: &mut Positions,
) -> Result<Vec<Candidate>> {
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    const LIMIT: usize = 10_000;
    const CHANGED: Msg = Msg("server.clean_run.dir");
    let mut basis = rules.clone();
    basis.cursor = None;
    let mut out = vec![];
    for (kind, folder, suffixes) in [
        (0, "archives", &[".log.gz", ".log.old"][..]),
        (2, "cache", &[".part", ".tmp"][..]),
    ] {
        let resume = rules.positions().and_then(|c| c[kind / 2].as_ref());
        if rules.continuing() && resume.is_none() {
            continue;
        }
        if !rules.selected[kind] {
            ensure!(resume.is_none(), CHANGED);
            continue;
        }
        let dir = root.join(folder);
        if !dir.try_exists()? {
            ensure!(resume.is_none(), CHANGED);
            continue;
        }
        ensure!(
            dir.canonicalize()? == dir,
            crate::language::Msg("server.ops.redirected")
        );
        let handle = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(&dir)?;
        let stamp = |m: &fs::Metadata, offset: i64| -> Result<_> {
            Ok(digest(serde_json::to_vec(&(
                &basis,
                kind,
                offset,
                m.dev(),
                m.ino(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            ))?))
        };
        let before = handle.metadata()?;
        let mut entries = rustix::fs::Dir::read_from(&handle)?;
        if let Some(position) = resume {
            let offset = position
                .offset
                .parse::<i64>()
                .map_err(|error| CHANGED.because(error))?;
            ensure!(
                offset > 0 && position.stamp == stamp(&before, offset)?,
                CHANGED
            );
            entries.seek(offset)?;
        }
        let mut seen = 0;
        let mut offset = 0;
        while let Some(entry) = entries.read() {
            let entry = entry?;
            let raw = entry.file_name().to_bytes();
            if matches!(raw, b"." | b"..") {
                continue;
            }
            if seen == LIMIT {
                ensure!(offset > 0, CHANGED);
                next[kind / 2] = Some(Position {
                    offset: offset.to_string(),
                    stamp: stamp(&before, offset)?,
                });
                break;
            }
            seen += 1;
            offset = entry.offset();
            let name = std::ffi::OsStr::from_bytes(raw);
            let Some(name) = name.to_str() else { continue };
            if !suffixes.iter().any(|suffix| name.ends_with(suffix)) {
                continue;
            }
            let path = dir.join(name);
            let m = fs::symlink_metadata(&path)?;
            if !m.is_file() || age(&m) < rules.days[kind] {
                continue;
            }
            let id = digest(format!(
                "{kind}:{name}:{}:{}:{}:{}:{}:{}:{}",
                m.dev(),
                m.ino(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                m.len()
            ));
            out.push(Candidate {
                kind,
                name: name.into(),
                bytes: m.len(),
                age: age(&m),
                id,
                paths: vec![path],
                native: false,
                tags: BTreeMap::new(),
                caption: None,
            });
        }
        ensure!(
            stamp(&before, 0)? == stamp(&fs::symlink_metadata(&dir)?, 0)?,
            CHANGED
        );
    }
    if rules.continuing() || !rules.selected[2] && !rules.selected[3] {
        return Ok(out);
    }
    for dir in directories(&root.join("instances"))? {
        // A missing active.json is not evidence that a transfer failed
        // before first launch. Keep all release data, including its tags.
        if pending_migration(&dir)? {
            if protected_migrations.len() < 128
                && let Some(key) = dir.file_name().and_then(|n| n.to_str())
                && key
                    .strip_prefix("arivo-")
                    .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                protected_migrations.push(format!(
                    "/var/lib/arivo-executor/instances/{key}/{}",
                    crate::backups::migration::PENDING
                ));
            }
            continue;
        }
        let active = dir.join("active.json");
        let mut protected = BTreeSet::new();
        let activated = active.try_exists()?;
        // A native cutover or interrupted instance removal needs a fresh
        // ownership check. No part of it belongs in routine retention.
        if dir
            .join(crate::runtime::native_activation::PENDING)
            .try_exists()?
            || dir.join("retained.json").try_exists()? && !activated
        {
            continue;
        }
        let (owner, native) = if activated {
            let current: Deployment = serde_json::from_slice(&read_limited(&active, 1024 * 1024)?)?;
            protected.insert(current.runtime.release);
            protected.extend(current.runtime.previous);
            (
                current.config.id(),
                current.config.method == crate::deploy::Method::Systemd,
            )
        } else {
            // Staging records ownership before the first clone/build. Without an
            // active release only unfinished, expired work can be proposed.
            let receipt = dir.join("owner");
            if !receipt.try_exists()? {
                continue;
            }
            let text = String::from_utf8(read_limited(&receipt, 256)?)?;
            let Some((id, kind @ ("systemd" | "docker" | "compose"))) = text.split_once('\n')
            else {
                continue;
            };
            if !id.split_once(':').is_some_and(|(project, instance)| {
                crate::util::ident(project).is_ok() && crate::util::ident(instance).is_ok()
            }) {
                continue;
            }
            (id.to_owned(), kind == "systemd")
        };
        let instance = crate::runtime::workload_id(&owner);
        if dir.file_name().and_then(|v| v.to_str()) != Some(instance.as_str()) {
            continue;
        }
        if native {
            // Older versions could replace the unit before writing any
            // activation receipt. Keep its script even while disabled.
            #[cfg(test)]
            let units = root.join("system");
            #[cfg(not(test))]
            let units = Path::new("/etc/systemd/system");
            let path = units.join(format!("{instance}.service"));
            if path.is_symlink() || (activated && !path.try_exists()?) {
                continue;
            }
            if path.try_exists()? {
                let Ok(release) = read_limited(&path, 128 * 1024).and_then(|bytes| {
                    crate::runtime::native_activation::selected(
                        std::str::from_utf8(&bytes)?,
                        &instance,
                    )
                }) else {
                    continue;
                };
                protected.insert(release);
            }
        }
        let mut versions = vec![];
        for rel in directories(&dir)? {
            let Some(name) = rel.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if name.len() != 32 || uuid::Uuid::try_parse(name).is_err() {
                continue;
            }
            let manifest = rel.join("manifest.json");
            if manifest.try_exists()? {
                if !rules.selected[3] || !activated {
                    continue;
                }
                let item: Deployment =
                    serde_json::from_slice(&read_limited(&manifest, 1024 * 1024)?)?;
                ensure!(
                    item.config.runtime() == instance && item.runtime.release == name,
                    crate::language::Msg("server.ops.owner")
                );
                versions.push((
                    item.runtime.changed,
                    name.to_owned(),
                    item.config.version.clone(),
                    item.config.method == crate::deploy::Method::Systemd,
                    item.config.repo.is_empty(),
                ));
            } else if rules.selected[2]
                && !protected.contains(name)
                && age(&fs::symlink_metadata(&rel)?) >= rules.days[2]
            {
                let is_native = native
                    || apps
                        .join(&instance)
                        .join(format!("{name}.sh"))
                        .try_exists()?;
                if is_native && !native_disposable(&apps.join(&instance).join(name), false)? {
                    *protected_work += 1;
                    continue;
                }
                out.push(Candidate::release(
                    &dir,
                    apps,
                    (&owner, &instance),
                    name,
                    None,
                    age(&fs::symlink_metadata(&rel)?),
                    is_native,
                )?);
            }
        }
        versions.sort_by_key(|v| std::cmp::Reverse(v.0));
        for (_, release, ..) in versions.iter().take(3) {
            protected.insert(release.clone());
        }
        for (ts, name, version, native_release, local) in versions {
            let days = (now() - ts) / 86400;
            if protected.contains(&name) || days < rules.days[3] {
                continue;
            }
            let is_native = native || native_release;
            if is_native
                && !native_disposable(&apps.join(&instance).join(&name), native_release && local)?
            {
                *protected_work += 1;
                continue;
            }
            out.push(Candidate::release(
                &dir,
                apps,
                (&owner, &instance),
                &name,
                Some(version),
                days,
                is_native,
            )?);
        }
    }
    Ok(out)
}
// A release awaiting migration recovery may only have its frozen image
// receipts. A missing tag must not turn that local image into garbage.
fn referenced_images(root: &Path) -> Result<BTreeSet<String>> {
    let mut referenced = BTreeSet::new();
    for dir in directories(&root.join("instances"))? {
        for rel in directories(&dir)? {
            let image = rel.join("image");
            if image.is_symlink() || image.try_exists()? {
                let id = String::from_utf8(read_limited(&image, 128)?)?;
                referenced.insert(id.trim().to_ascii_lowercase());
            }
            let pins = rel.join("compose-images.json");
            if pins.is_symlink() || pins.try_exists()? {
                let images: BTreeMap<String, String> =
                    serde_json::from_slice(&read_limited(&pins, 64 * 1024)?)?;
                referenced.extend(images.into_values().map(|id| id.to_ascii_lowercase()));
            }
        }
    }
    ensure!(
        referenced.iter().all(|id| crate::versions::image_id(id)),
        crate::language::Msg("server.ops.image_link")
    );
    Ok(referenced)
}

async fn images(
    rules: &Policy,
    root: &Path,
    next: &mut Option<Position>,
) -> Result<(Vec<Candidate>, Option<String>)> {
    const LIMIT: usize = 64;
    const CHANGED: Msg = Msg("server.clean_run.images");
    let socket = Path::new("/var/run/docker.sock");
    #[cfg(test)]
    let socket = crate::runtime::lifecycle_tests::SANDBOX
        .try_with(|dir| dir.join("docker.sh"))
        .unwrap_or_else(|_| socket.to_owned());
    if !socket.exists() {
        ensure!(rules.image_position().is_none(), CHANGED);
        return Ok((vec![], None));
    }
    let ids = output(
        crate::containers::docker().args([
            "image",
            "ls",
            "--no-trunc",
            "--quiet",
            "--filter",
            "dangling=true",
            "--filter",
            "label=io.arivo.managed=true",
        ]),
        15,
        1024 * 1024,
    )
    .await?;
    let referenced = referenced_images(root)?;
    // Docker does not guarantee a stable order. Filter inexpensive local
    // receipts before budgeting the per-image daemon queries.
    let listed = std::str::from_utf8(&ids)?.lines().collect::<BTreeSet<_>>();
    ensure!(
        listed
            .iter()
            .all(|id| crate::versions::image_id(id) && !id.bytes().any(|b| b.is_ascii_uppercase())),
        crate::language::Msg("server.ops.docker_images")
    );
    let mut basis = rules.clone();
    basis.cursor = None;
    let stamp = |offset: usize| -> Result<_> {
        Ok(digest(serde_json::to_vec(&(
            "images",
            &basis,
            &listed,
            &referenced,
            offset,
        ))?))
    };
    let candidates: Vec<_> = listed
        .iter()
        .copied()
        .filter(|id| !referenced.contains(*id))
        .collect();
    let offset = if let Some(position) = rules.image_position() {
        let n = position
            .offset
            .parse::<usize>()
            .map_err(|error| CHANGED.because(error))?;
        ensure!(
            n > 0 && n < candidates.len() && n.is_multiple_of(LIMIT) && position.stamp == stamp(n)?,
            CHANGED
        );
        n
    } else {
        0
    };
    let end = (offset + LIMIT).min(candidates.len());
    if end < candidates.len() {
        *next = Some(Position {
            offset: end.to_string(),
            stamp: stamp(end)?,
        });
    }
    let mut rows = vec![];
    for &id in &candidates[offset..end] {
        let used = output(
            crate::containers::docker().args([
                "ps",
                "--all",
                "--quiet",
                "--filter",
                &format!("ancestor={id}"),
            ]),
            15,
            65536,
        )
        .await?;
        if !used.is_empty() {
            continue;
        }
        let raw = output(
            crate::containers::docker().args([
                "image",
                "inspect",
                "--format",
                "{{.Created}} {{.Size}}",
                id,
            ]),
            10,
            4096,
        )
        .await?;
        let (date, size) = std::str::from_utf8(&raw)?
            .trim()
            .split_once(' ')
            .ok_or(crate::language::Msg("server.ops.docker_age"))?;
        let days = (now()
            - time::OffsetDateTime::parse(date, &time::format_description::well_known::Rfc3339)?
                .unix_timestamp())
            / 86400;
        if days >= rules.days[1] {
            rows.push(Candidate {
                kind: 1,
                id: id.into(),
                name: id[..19].into(),
                age: days,
                bytes: size.parse()?,
                paths: vec![],
                native: false,
                tags: BTreeMap::new(),
                caption: None,
            })
        }
    }
    Ok((rows, Some(stamp(offset)?)))
}
pub async fn execute(root: &Path, rules: Policy, confirm: Option<String>) -> Result<Value> {
    selected(root, rules, confirm, None).await
}

pub(crate) async fn selected(
    root: &Path,
    rules: Policy,
    confirm: Option<String>,
    only: Option<Vec<String>>,
) -> Result<Value> {
    before_deadline(root, rules, confirm, only, None).await
}

pub(crate) async fn before_deadline(
    root: &Path,
    rules: Policy,
    confirm: Option<String>,
    only: Option<Vec<String>>,
    deadline: Option<i64>,
) -> Result<Value> {
    let mut started = false;
    let result = inspect_and_apply(root, rules, confirm, only, deadline, &mut started).await;
    match result {
        Err(_) if started => Err(Failure::Partial.into()),
        Err(e) if deadline.is_some() && !e.is::<Failure>() => Err(Failure::Rejected.into()),
        other => other,
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    Denied,
    Changed,
    AptBusy,
    Rejected,
    Partial,
}
impl Failure {
    pub(crate) fn label(self) -> Msg {
        Msg(match self {
            Self::Denied => "server.clean_run.denied",
            Self::Changed => "server.clean_run.changed",
            Self::AptBusy => "server.clean_run.apt",
            Self::Rejected => "server.clean_run.rejected",
            Self::Partial => "server.clean_run.partial",
        })
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.label(), f)
    }
}
impl std::error::Error for Failure {}

// Keep each leaf within the nested message limit, even with a byte unit,
// a schedule heading and the complete set of follow-up warnings.
fn result_details(first: Text, result: &Value) -> Text {
    let mut parts = vec![first];
    if let Some(change) = result["free_change"].as_i64() {
        parts.push(Text{
            key:"server.clean_run.free",args:json!({"sign":if change<0 {"−"}else{"+"},"size":crate::util::size_text(change.unsigned_abs())})
        });
    }
    if let Some(left) = result["remaining"].as_u64().filter(|n| *n > 0) {
        parts.push(Text {
            key: "server.clean_run.left",
            args: json!({"count":left}),
        });
    }
    if result["journal"] == true {
        parts.push(Msg("server.clean_run.estimate").into());
    }
    if result["journal_done"] == true {
        parts.push(match result["journal_freed"].as_u64() {
            Some(bytes) => Text {
                key: "server.clean_run.released",
                args: json!({"size":crate::util::size_text(bytes)}),
            },
            None => Msg("server.clean_run.unknown_size").into(),
        });
    }
    if result["incomplete"] == true {
        parts.push(Msg("server.clean_run.more").into());
    }
    fn join(parts: &[Text]) -> Text {
        match parts {
            [only] => only.clone(),
            [a, b] => Text {
                key: "server.detail.also",
                args: json!({"first":a,"second":b}),
            },
            [a, b, c] => Text {
                key: "server.detail.three",
                args: json!({"first":a,"second":b,"third":c}),
            },
            _ => {
                let (left, right) = parts.split_at(parts.len() / 2);
                Text {
                    key: "server.detail.also",
                    args: json!({"first":join(left),"second":join(right)}),
                }
            }
        }
    }
    join(&parts)
}

// Only compare the same mounted filesystems. Candidate sizes remain a
// separate estimate (sparse files, shared image layers and concurrent writers).
fn free_sample(root: &Path, base: &Path, items: &[Candidate]) -> BTreeMap<u64, (PathBuf, u64)> {
    let mut dirs = BTreeSet::from([root.to_owned()]);
    for c in items {
        if c.kind > server::JOURNAL {
            if let Some(dir) = base.join(c.name.trim_start_matches('/')).parent() {
                dirs.insert(dir.to_owned());
            }
        } else if c.kind == server::JOURNAL {
            dirs.extend([base.join("var/log"), base.join("run/log")]);
        } else {
            dirs.extend(
                c.paths
                    .iter()
                    .filter_map(|p| p.parent().map(Path::to_owned)),
            );
        }
    }
    let mut sample = BTreeMap::new();
    for dir in dirs {
        if let Ok(meta) = fs::symlink_metadata(&dir)
            && meta.is_dir()
            && !sample.contains_key(&meta.dev())
            && let Ok((_, _, available, _)) = crate::metrics::space(&dir)
        {
            sample.insert(meta.dev(), (dir, available));
        }
    }
    sample
}
fn free_change(sample: BTreeMap<u64, (PathBuf, u64)>) -> Option<i64> {
    if sample.is_empty() {
        return None;
    }
    let mut change = 0i128;
    for (device, (dir, before)) in sample {
        if fs::symlink_metadata(&dir).ok()?.dev() != device {
            return None;
        }
        change += crate::metrics::space(&dir).ok()?.2 as i128 - before as i128;
    }
    change.try_into().ok()
}

async fn inspect_and_apply(
    root: &Path,
    rules: Policy,
    confirm: Option<String>,
    only: Option<Vec<String>>,
    deadline: Option<i64>,
    started: &mut bool,
) -> Result<Value> {
    rules.validate()?;
    if let Some(cursor) = &rules.cursor {
        ensure!(
            deadline.is_none()
                && cursor
                    .directories
                    .as_ref()
                    .is_none_or(|dirs| dirs.iter().any(Option::is_some))
                && (cursor.images.is_none() || rules.selected[1])
                && (rules.continuing() || cursor.skip > 0)
                && cursor.skip.is_multiple_of(1000)
                && (cursor.skip > 0) == cursor.batch.is_some(),
            crate::language::Msg("server.ops.restart_preview")
        );
    }
    let guard = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("deployment.lock"))?;
    guard
        .try_lock()
        .map_err(|error| crate::language::Msg("server.ops.node_task").because(error))?;
    let mut protected = Vec::new();
    let mut protected_work = 0;
    let mut next = Positions::default();
    let mut items = discover_files(
        root,
        Path::new(APPS),
        &rules,
        &mut protected,
        &mut protected_work,
        &mut next,
    )?;
    protected.sort();
    let mut next_images = None;
    let image_stamp =
        if rules.selected[1] && (!rules.continuing() || rules.image_position().is_some()) {
            let (rows, stamp) = images(&rules, root, &mut next_images).await?;
            items.extend(rows);
            stamp
        } else {
            None
        };
    items.retain(|v| rules.selected[v.kind]);
    #[cfg(test)]
    let base = &root.join("host");
    #[cfg(not(test))]
    let base = Path::new("/");
    let inspection = rules
        .server
        .as_ref()
        .filter(|_| !rules.continuing())
        .map(|settings| server::scan(base, settings, &mut items))
        .transpose()?;
    // The single journal action must remain visible even on a large host.
    items.sort_by_key(|item| (item.kind != server::JOURNAL, item.id.clone()));
    // Exhaust the sorted candidates from this scan before seeking further
    // into the directories. Recheck the entire batch on every page, even in
    // report-only mode. A displayed subset never stands for the next page.
    let mut basis = rules.clone();
    let cursor = basis.cursor.take();
    // Keep file-only pages compatible with a preview opened before the
    // upgrade. Every Docker scan also binds its listing and release pins.
    let batch = if image_stamp.is_none() && next_images.is_none() {
        digest(serde_json::to_vec(&(
            &basis,
            rules.positions(),
            &items,
            &next,
        ))?)
    } else {
        digest(serde_json::to_vec(&(
            &basis,
            rules.positions(),
            image_stamp,
            &items,
            &next,
            &next_images,
        ))?)
    };
    let skip = cursor.as_ref().map_or(0, |c| c.skip);
    if skip > 0 {
        ensure!(
            skip < items.len() && cursor.as_ref().and_then(|c| c.batch.as_ref()) == Some(&batch),
            Failure::Changed
        );
        items.drain(..skip);
    }
    let remaining = items.len().saturating_sub(1000);
    let all = digest(format!("{batch}:{skip}"));
    let next = if remaining > 0 {
        Some(Cursor {
            directories: rules.positions().cloned(),
            images: rules.image_position().cloned(),
            skip: skip + 1000,
            batch: Some(batch),
        })
    } else if next_images.is_some() || next.iter().any(Option::is_some) {
        Some(Cursor {
            directories: next.iter().any(Option::is_some).then_some(next),
            images: next_images,
            skip: 0,
            batch: None,
        })
    } else {
        None
    };
    items.truncate(1000);
    // A selected preview is tied to both the full candidate snapshot and
    // the exact selected IDs. Dropping "only" invalidates its token.
    let hash = if let Some(ids) = only {
        ensure!(
            !ids.is_empty() && ids.len() <= 1000,
            crate::language::Msg("server.ops.select_item")
        );
        let choices = ids.iter().collect::<BTreeSet<_>>();
        ensure!(
            choices.len() == ids.len(),
            crate::language::Msg("server.ops.duplicate")
        );
        items.retain(|candidate| choices.contains(&candidate.id));
        ensure!(
            items.len() == choices.len(),
            crate::language::Msg("server.ops.changed")
        );
        digest(serde_json::to_vec(&(&all, choices))?)
    } else {
        all.clone()
    };
    let journal = items.iter().find(|c| c.kind == server::JOURNAL);
    let bytes = items
        .iter()
        .map(|c| c.bytes)
        .fold(0u64, u64::saturating_add);
    if let Some(expected) = confirm {
        ensure!(hash == expected, Failure::Changed);
        ensure!(
            rules.mode != "report",
            crate::language::Msg("server.ops.report_only")
        );
        for candidate in &items {
            if let Some(dir) = candidate.paths.first().and_then(|p| p.parent())
                && dir.parent() == Some(root.join("instances").as_path())
            {
                ensure!(
                    !pending_migration(dir)?,
                    crate::language::Msg("server.ops.migration")
                );
            }
        }
        let before = free_sample(root, base, &items);
        if deadline.is_some_and(|end| now() >= end)
            || !server::remove(base, &items, deadline, started)?
        {
            return Ok(json!({"expired":true}));
        }
        for candidate in items.iter().filter(|c| c.kind < server::JOURNAL) {
            *started = true;
            if candidate.kind == 1 {
                output(
                    crate::containers::docker().args(["image", "rm", "--no-prune", &candidate.id]),
                    60,
                    16384,
                )
                .await?;
            } else {
                crate::containers::remove_release_tags(&candidate.tags).await?;
                for (idx, path) in candidate.paths.iter().enumerate().rev() {
                    let meta = fs::symlink_metadata(path)?;
                    if candidate.native && idx > 0 && meta.is_dir() {
                        remove_native(path)?;
                    } else if meta.is_dir() {
                        fs::remove_dir_all(path)?
                    } else {
                        fs::remove_file(path)?
                    }
                }
            }
        }
        let journal_freed = if let Some(action) = journal {
            *started = true;
            server::rotate(base, action.age).await?
        } else {
            None
        };
        return Ok(
            json!({"count":items.len(),"bytes":bytes,"remaining":remaining,"incomplete":next.is_some(),"journal_done":journal.is_some(),"journal_freed":journal_freed,"free_change":free_change(before),"server":inspection}),
        );
    }
    let rows = items
        .iter()
        .map(|candidate| {
            let mut row = json!(candidate);
            if let Some(text) = &candidate.caption {
                row["labels"] = json!({"name":text});
            }
            row
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"items":rows,"confirmed":hash,"snapshot":all,"bytes":bytes,"count":items.len(),"remaining":remaining,"incomplete":next.is_some(),"next_cursor":next,"selectable":true,"protected":protected,"protected_work":protected_work,"server":inspection,"journal":journal.is_some()}),
    )
}
impl Node {
    async fn cleanup_settings(&self) -> Result<(Policy, Option<uuid::Uuid>)> {
        self.db
            .run(|db| {
                Ok((
                    crate::store::get(db, "cleanup")?.unwrap_or_default(),
                    crate::store::get(db, "cleanup-revision")?,
                ))
            })
            .await
    }
    pub async fn maintenance(&self, op: &str, data: Value) -> Result<Value> {
        // Keep the preview cancellable. Only the final decision and a
        // settings commit exclude each other, including manual removals.
        let _admission = if matches!(op, "save-cleanup" | "cleanup-run") {
            Some(
                self.cleanup_gate
                    .try_lock()
                    .map_err(|_| crate::language::Msg("server.ops.cleanup_busy"))?,
            )
        } else {
            None
        };
        let (policy, revision) = self.cleanup_settings().await?;
        match op {
            "cleanup-policy" => self.cleanup_status(now()).await,
            "save-cleanup" => {
                if let Some(expected) = data.get("expected") {
                    ensure!(
                        serde_json::from_value::<Policy>(expected.clone())? == policy,
                        crate::language::Msg("server.ops.refresh_rules")
                    );
                }
                ensure!(
                    data.get("expected_revision")
                        .is_none_or(|v| v == &json!(revision.unwrap_or_default())),
                    crate::language::Msg("server.ops.refresh_rules")
                );
                let policy = Policy::submitted(&data["policy"])?;
                if policy.host_files() && policy.mode != "off" {
                    self.require_feature(crate::local_policy::Feature::HostCleanup)
                        .await?;
                }
                if policy.automatic() {
                    ensure!(
                        self.broker.enabled(),
                        crate::language::Msg("server.ops.executor")
                    );
                    self.require_feature(crate::local_policy::Feature::AutoCleanup)
                        .await?;
                }
                let event = crate::store::Store::text_writer(
                    "cleanup",
                    None,
                    Msg(match policy.mode.as_str() {
                        "auto" => "server.clean_run.auto_set",
                        "report" => "server.clean_run.report_set",
                        _ => "server.clean_run.off",
                    })
                    .into(),
                    Value::Null,
                );
                self.db
                    .run(move |db| {
                        let tx = db.transaction()?;
                        ensure!(
                            crate::store::get::<uuid::Uuid>(&tx, "cleanup-revision")? == revision,
                            crate::language::Msg("server.ops.refresh_rules")
                        );
                        crate::store::put(&tx, "cleanup", &policy)?;
                        crate::store::put(&tx, "cleanup-revision", &uuid::Uuid::new_v4())?;
                        crate::store::put(&tx, "cleanup-since", &now())?;
                        event(&tx)?;
                        tx.commit()?;
                        Ok(())
                    })
                    .await?;
                Ok(json!(true))
            }
            "cleanup-preview" | "cleanup-run" => {
                let draft = data.get("policy");
                ensure!(
                    draft.is_none() || op == "cleanup-preview" && data.get("only").is_none(),
                    crate::language::Msg("server.ops.draft")
                );
                let mut policy = if let Some(value) = draft {
                    Policy::submitted(value)?
                } else {
                    policy
                };
                policy.approval = revision;
                if let Some(value) = data.get("cursor") {
                    ensure!(
                        draft.is_none(),
                        crate::language::Msg("server.ops.save_first")
                    );
                    policy.cursor =
                        Some(serde_json::from_value(value.clone()).map_err(|error| {
                            crate::language::Msg("server.ops.restart_preview").because(error)
                        })?);
                }
                let _slot = self
                    .jobs
                    .try_acquire()
                    .map_err(|_| crate::language::Msg("server.job.running"))?;
                let confirm = if op == "cleanup-run" {
                    Some(field(&data, "confirmed").to_owned())
                } else {
                    None
                };
                let task = if let Some(only) = data.get("only") {
                    let ids: Vec<String> =
                        serde_json::from_value(only.clone()).map_err(|error| {
                            crate::language::Msg("server.ops.preview_ids").because(error)
                        })?;
                    ensure!(
                        !ids.is_empty() && ids.len() <= 1000 && ids.iter().all(|id| id.len() <= 72),
                        crate::language::Msg("server.ops.selection")
                    );
                    Task::SelectedCleanup {
                        rules: policy,
                        confirm,
                        only: ids,
                    }
                } else {
                    Task::Cleanup {
                        rules: policy,
                        confirm,
                    }
                };
                let mut r = self.broker.run(task).await?;
                if draft.is_some() {
                    let obj = r
                        .as_object_mut()
                        .ok_or(crate::language::Msg("server.ops.preview"))?;
                    obj.remove("confirmed");
                    obj.remove("snapshot");
                    obj.insert("selectable".into(), json!(false));
                    obj.insert("draft".into(), json!(true));
                }
                if op == "cleanup-run" {
                    let message = result_details(
                        Text {
                            key: "server.clean_run.manual",
                            args: json!({"count":r["count"]}),
                        },
                        &r,
                    );
                    self.db
                        .record_text("cleanup", None, message)
                        .await
                        .context(crate::broker::MissingMutationReply)?;
                }
                Ok(r)
            }
            _ => bail!(crate::language::Msg("server.ops.unavailable")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_rules_and_moscow_schedule() {
        let mut r = Policy::default();
        assert!(!r.due(3600));
        r.mode = "report".into();
        r.weekday = 0;
        assert!(r.due(3600));
        assert!(!r.due(3700));
        r.days[1] = 0;
        assert!(r.validate().is_err());
    }
    #[tokio::test]
    async fn preview_rechecks_identity_and_excludes_foreign_files() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let dir = root.join("cache");
        fs::create_dir(&dir)?;
        let p = dir.join("old.part");
        let timestamp = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400);
        for f in [&p, &dir.join("data.sqlite"), &dir.join("backup.tgz")] {
            fs::File::create(f)?.set_modified(timestamp)?;
        }
        std::os::unix::fs::symlink(&p, dir.join("link.tmp"))?;
        let rules = Policy::default();
        let reply = execute(root, rules.clone(), None).await?;
        assert_eq!(reply["count"], 1);
        assert!(p.exists());
        fs::write(&p, "new")?;
        assert!(
            execute(root, rules.clone(), Some(field(&reply, "confirmed").into()))
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(&p)?, "new");
        fs::File::open(&p)?.set_modified(timestamp)?;
        let reply = execute(root, rules.clone(), None).await?;
        let result = execute(root, rules, Some(field(&reply, "confirmed").into())).await?;
        assert_eq!(result["count"], 1);
        assert!(dir.join("data.sqlite").exists() && dir.join("backup.tgz").exists() && !p.exists());
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/cases/cleanup.rs"]
mod scenarios;

#[cfg(test)]
mod cleanup_regressions {
    use super::*;
    #[test]
    fn first_failed_build_is_visible_in_expired_temporary_files() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let apps = root.join("apps");
        let key = crate::runtime::workload_id("api:prod");
        let release = uuid::Uuid::new_v4().simple().to_string();
        let dir = root.join("instances").join(&key);
        let rel = dir.join(&release);
        fs::create_dir_all(&rel)?;
        fs::write(dir.join("owner"), "api:prod\ncompose")?;
        let work = apps.join(key).join(release);
        fs::create_dir_all(&work)?;
        fs::write(work.join("partial"), "test")?;
        fs::File::open(&rel)?.set_modified(
            std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400),
        )?;
        let items = file_candidates(root, &apps, &Policy::default())?;
        assert!(
            items.iter().any(|c| c.kind == 2 && c.paths.contains(&work)),
            "8-day old build absent from cleanup preview"
        );
        fs::write(dir.join("owner"), "other:prod\ncompose")?;
        assert!(file_candidates(root, &apps, &Policy::default())?.is_empty());
        fs::write(dir.join("owner"), "api:prod\ncompose")?;
        fs::write(rel.join("manifest.json"), "{}")?;
        assert!(file_candidates(root, &apps, &Policy::default())?.is_empty());
        Ok(())
    }
    #[tokio::test]
    async fn selected_files_are_not_starved_by_unselected_category() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        for dir in ["cache", "archives"] {
            fs::create_dir(root.join(dir))?;
        }
        let stamp = std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 86400);
        for i in 0..1500 {
            fs::File::create(root.join("archives").join(format!("{i}.log.gz")))?
                .set_modified(stamp)?;
        }
        // Include a file that sorts after the first page of unselected entries.
        let cutoff = {
            let mut entries = file_candidates(root, &root.join("apps"), &Policy::default())?;
            entries.sort_by(|a, b| a.id.cmp(&b.id));
            entries[999].id.clone()
        };
        let mut late = false;
        for i in 0..256 {
            let name = format!("{i}.tmp");
            let file = fs::File::create(root.join("cache").join(&name))?;
            file.set_modified(stamp)?;
            let m = file.metadata()?;
            if digest(format!("2:{name}:{}:{}:{}", m.ino(), m.mtime(), m.len())) > cutoff {
                late = true;
                break;
            }
        }
        assert!(late, "fixture did not include a late-sorting file");
        let p = Policy {
            selected: [false, false, true, false],
            ..Default::default()
        };
        for _ in 0..2 {
            let v = execute(root, p.clone(), None).await?;
            execute(root, p.clone(), Some(field(&v, "confirmed").into())).await?;
        }
        let count = fs::read_dir(root.join("cache"))?.count();
        assert_eq!(
            count, 0,
            "after two runs unselected logs still hide temporary files"
        );
        Ok(())
    }
}
