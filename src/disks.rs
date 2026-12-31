//! Read-only disk inventory with a bounded rotation for large directory
//! trees. A sample is absent, never zero, when a measurement fails.
use crate::{
    broker::{Task, output, program},
    language::{Msg, Text},
    node::Node,
    now, runtime,
    util::{digest, field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::{Instant, timeout};

#[path = "storage_devices.rs"]
mod devices;
pub(crate) use devices::mount_unit;

const REPORT: &str = "disk-report";
const HISTORY: &str = "disk-series";
// The original directory names participate in disk-series keys and
// rotation order. Match stored readings by key, never by translated text.
const LOG_AREAS: [(&str, &str, Msg); 3] = [
    ("Системные журналы", "/var/log", Msg("server.storage.logs")),
    (
        "В том числе журнал systemd",
        "/var/log/journal",
        Msg("server.storage.journal"),
    ),
    (
        "Журнал systemd в памяти",
        "/run/log/journal",
        Msg("server.storage.volatile"),
    ),
];
const MAX_TREES: usize = 256;
const PER_PASS: usize = 12;
#[derive(Clone, Default, Deserialize, Serialize)]
struct Area {
    key: String,
    name: String,
    kind: String,
    project: String,
    source: String,
    filesystem: String,
    size: Option<u64>,
    free: Option<u64>,
    used: Option<u64>,
    inodes: Option<u64>,
    inodes_free: Option<u64>,
    warning: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    warning_key: Option<String>,
    #[serde(default)]
    previous: Option<Reading>,
    #[serde(default)]
    change: Option<i64>,
    #[serde(default)]
    trend: Option<Trend>,
}
#[derive(Default, Serialize, Deserialize)]
struct Report {
    checked: i64,
    items: Vec<Area>,
    warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    warning_labels: Vec<Value>,
    cursor: usize,
    total: usize,
    visited: usize,
}
#[derive(Serialize, Deserialize, Clone, Copy)]
struct Reading {
    at: i64,
    bytes: u64,
}
#[derive(Serialize, Deserialize, Clone, Copy)]
struct Trend {
    per_day: i64,
    days_left: Option<u64>,
    span_days: f64,
}
type History = BTreeMap<String, VecDeque<Reading>>;

impl Area {
    fn warn(&mut self, message: Msg) {
        self.warning = message.english();
        self.warning_key = Some(message.0.into());
    }
}

impl Report {
    fn warn(&mut self, message: impl Into<Text>) {
        let label = message.into();
        self.warnings.push(label.english());
        self.warning_labels.push(json!(label));
    }
}

// Project only the displayed copy. Neither the stored report nor its sample
// cursor is modified when a reader changes language or requests history.
pub(crate) fn present(action: &str, data: &mut Value) {
    if !matches!(action, "disk-overview" | "disk-scan") {
        return;
    }
    if let Some(items) = data.get_mut("items").and_then(Value::as_array_mut) {
        for row in items {
            let Some(fields) = row.as_object_mut() else {
                continue;
            };
            fields.remove("labels");
            let warning = fields.remove("warning_key");
            if row["kind"] == "logs"
                && let Some((_, _, name)) = LOG_AREAS
                    .iter()
                    .find(|(wire, path, _)| row["key"] == directory("logs", wire, "", path).key)
            {
                row["name"] = json!(name);
                row["labels"]["name"] = json!(name.presentation());
            }
            if let Some(original) = row["warning"].as_str().filter(|value| !value.is_empty()) {
                let label = warning
                    .as_ref()
                    .and_then(Value::as_str)
                    .filter(|key| key.starts_with("server.storage."))
                    .and_then(Msg::known)
                    .map(Msg::presentation)
                    .unwrap_or_else(|| Text::original(original));
                row["warning"] = json!(label.to_string());
                row["labels"]["warning"] = json!(label);
            }
        }
    }
    if let Some(warnings) = data["warnings"].as_array() {
        let labels = warnings
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                Text::from_server(&data["warning_labels"][i])
                    .filter(|t| t.key.starts_with("server.storage."))
                    .unwrap_or_else(|| Text::original(raw.as_str().unwrap_or_default()))
            })
            .collect::<Vec<_>>();
        data["warnings"] = json!(labels.iter().map(Text::to_string).collect::<Vec<_>>());
        data["warning_labels"] = json!(labels);
    }
}

fn trend(points: &VecDeque<Reading>, free: Option<u64>) -> Option<Trend> {
    if points.len() < 4 {
        return None;
    }
    let start = points.front()?.at;
    let end = points.back()?.at;
    if end - start < 86400 {
        return None;
    }
    let n = points.len() as f64;
    let average = points.iter().map(|p| p.bytes as f64).sum::<f64>() / n;
    let center = points.iter().map(|p| (p.at - start) as f64).sum::<f64>() / n;
    let (mut variance, mut scatter, mut cov) = (0.0, 0.0, 0.0);
    for p in points {
        let x = (p.at - start) as f64 - center;
        let y = p.bytes as f64 - average;
        variance += x * x;
        scatter += y * y;
        cov += x * y;
    }
    let daily = cov / variance * 86400.0;
    let predictable = scatter > 0.0 && cov * cov / (variance * scatter) >= 0.7;
    // Do not turn a single bulk copy, cleanup or noisy measurements into
    // an exact date. Use only a stable trend spread across multiple samples.
    let increasing = points
        .iter()
        .zip(points.iter().skip(1))
        .filter(|(a, b)| b.bytes > a.bytes)
        .count();
    let days_left = free
        .filter(|_| predictable && daily >= 1.0 && increasing >= 3)
        .map(|v| (v as f64 / daily).ceil() as u64)
        .filter(|v| *v <= 3650);
    Some(Trend {
        per_day: daily.round() as i64,
        days_left,
        span_days: (end - start) as f64 / 86400.0,
    })
}
fn remember(history: &mut History, report: &mut Report) {
    let at = report.checked;
    history.retain(|_, points| {
        points.retain(|p| p.at > at - 30 * 86400 && p.at <= at);
        !points.is_empty()
    });
    // Preserve the last successful series through a temporary Docker or
    // inventory outage. Trim disappeared objects first when space is tight.
    if report.warnings.is_empty() || history.len() > MAX_TREES + 128 {
        let present = report
            .items
            .iter()
            .map(|v| v.key.clone())
            .collect::<BTreeSet<_>>();
        history.retain(|key, _| present.contains(key));
    }
    for row in &mut report.items {
        let pts = history.entry(row.key.clone()).or_default();
        row.previous = pts.back().copied();
        let Some(bytes) = row.used else { continue };
        if let Some(previous) = row.previous {
            row.change = Some(
                (i128::from(bytes) - i128::from(previous.bytes))
                    .clamp(i64::MIN.into(), i64::MAX.into()) as i64,
            );
        }
        if pts.back().is_some_and(|p| p.at / 3600 == at / 3600) {
            pts.pop_back();
        }
        pts.push_back(Reading { at, bytes });
        while pts.len() > 240 {
            pts.pop_front();
        }
        row.trend = trend(pts, row.free);
    }
}

fn local_filesystem(fs: &str) -> bool {
    matches!(
        fs,
        "ext2"
            | "ext3"
            | "ext4"
            | "xfs"
            | "btrfs"
            | "zfs"
            | "vfat"
            | "exfat"
            | "f2fs"
            | "ntfs3"
            | "bcachefs"
    )
}
fn unescape(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}
// Check the mount table before touching the directory: even stat(2) can
// block on a disconnected network share. Do not descend into bind mounts.
fn local_tree(raw: &str, dir: &Path, is_volume: bool) -> bool {
    let Some(boundary) = (if is_volume { dir.parent() } else { Some(dir) }) else {
        return false;
    };
    local_directory(raw, dir, boundary, true)
}

// A cleanup rule may cover files in a directory on a separate local /srv
// or /var/log, but never a nested mount of a different application's data.
pub(crate) fn local_directory(raw: &str, dir: &Path, boundary: &Path, recursive: bool) -> bool {
    let mut matched = false;
    for line in raw.lines() {
        let Some((head, tail)) = line.split_once(" - ") else {
            continue;
        };
        let Some(target) = head.split_ascii_whitespace().nth(4) else {
            continue;
        };
        let point = PathBuf::from(unescape(target));
        if recursive && point != dir && point.starts_with(dir) {
            return false;
        }
        if dir.starts_with(&point) {
            let fs = tail.split_ascii_whitespace().next().unwrap_or("");
            if !boundary.starts_with(&point)
                || !local_filesystem(fs)
                    && !matches!(fs, "overlay" | "tmpfs" | "rootfs" | "ramfs" | "virtiofs")
            {
                return false;
            }
            matched = true;
        }
    }
    matched
}
fn mounts(raw: &str) -> Vec<Area> {
    let mut result = BTreeMap::new();
    for line in raw.lines() {
        let Some((head, tail)) = line.split_once(" - ") else {
            continue;
        };
        let tokens = head.split_ascii_whitespace().collect::<Vec<_>>();
        let mut details = tail.split_ascii_whitespace();
        let (Some(raw_target), Some(dev), Some(fs), Some(source)) =
            (tokens.get(4), tokens.get(2), details.next(), details.next())
        else {
            continue;
        };
        let name = unescape(raw_target);
        if !name.starts_with('/')
            || name.len() > 320
            || name.starts_with("/var/lib/docker/")
            || name.starts_with("/run/")
            || name.starts_with("/sys/")
            || name.starts_with("/proc/")
            || name.starts_with("/dev/")
            || name.starts_with("/var/lib/containers/")
        {
            continue;
        }
        let local = local_filesystem(fs);
        let remote = matches!(fs, "nfs" | "nfs4" | "cifs" | "smb3" | "ceph" | "fuse.sshfs");
        if name != "/" && !local && !remote {
            continue;
        }
        let src = if source.starts_with("/dev/") && source.len() <= 160 {
            source
        } else {
            fs
        };
        let mut row = Area {
            name: name.clone(),
            key: digest(format!("mount:{dev}:{source}:{name}:{fs}")),
            kind: "mount".into(),
            filesystem: fs.into(),
            source: src.into(),
            ..Default::default()
        };
        if remote {
            row.warn(Msg("server.storage.network"));
        } else if let Ok(stat) = crate::metrics::filesystem(Path::new(&name)) {
            if stat.f_blocks > 0 && stat.f_frsize > 0 {
                row.size = stat.f_blocks.checked_mul(stat.f_frsize);
                row.used = stat
                    .f_blocks
                    .saturating_sub(stat.f_bfree)
                    .checked_mul(stat.f_frsize);
                row.free = stat.f_bavail.checked_mul(stat.f_frsize);
            }
            if stat.f_files > 0 {
                row.inodes = Some(stat.f_files);
                row.inodes_free = Some(stat.f_favail);
            }
        } else {
            row.warn(Msg("server.storage.unreadable"));
        }
        result.insert(name, row);
    }
    result.into_values().take(128).collect()
}

pub(crate) fn volume_key(name: &str, identity: &str) -> String {
    directory("volume", name, "", identity).key
}
fn directory(kind: &str, name: &str, project: &str, identity: &str) -> Area {
    Area {
        kind: kind.into(),
        name: name.into(),
        project: project.into(),
        key: digest(format!("{kind}:{name}:{identity}")),
        ..Default::default()
    }
}
async fn size(dir: &Path) -> Result<u64> {
    ensure!(
        dir.canonicalize()? == dir && fs::symlink_metadata(dir)?.is_dir(),
        crate::language::Msg("server.ops.unsupported_path")
    );
    let mut cmd = if Path::new("/usr/bin/ionice").is_file() {
        let mut cmd = program("/usr/bin/ionice");
        cmd.args(["-c", "3", "/usr/bin/nice"]);
        cmd
    } else {
        program("/usr/bin/nice")
    };
    let raw = output(
        cmd.args([
            "-n",
            "19",
            "/usr/bin/du",
            "--summarize",
            "--block-size=1",
            "--one-file-system",
            "--",
        ])
        .arg(dir),
        3,
        65536,
    )
    .await?;
    Ok(std::str::from_utf8(&raw)?
        .split_whitespace()
        .next()
        .ok_or(crate::language::Msg("server.ops.missing_size"))?
        .parse()?)
}

type Tree = (Area, Option<PathBuf>);
type Owners = BTreeMap<String, (String, String)>;

fn projects(root: &Path, trees: &mut Vec<Tree>) -> Result<Owners> {
    let mut owners = BTreeMap::new();
    for (id, entry) in runtime::deployment_index(root)? {
        let Some(fingerprint) = entry else { continue };
        let item = runtime::active(root, &id)?;
        ensure!(
            item.fingerprint()? == fingerprint,
            crate::language::Msg("server.ops.app_list")
        );
        let key = item.config.runtime();
        let dir = Path::new(runtime::APPS).join(&key);
        trees.push((directory("project", &id, &id, &key), Some(dir)));
        if item.config.method == crate::deploy::Method::Compose {
            let model: Value = serde_json::from_slice(&runtime::read_limited(
                &runtime::control_dir(root, &item).join("compose.json"),
                4 * 1024 * 1024,
            )?)?;
            if let Some(volumes) = model["volumes"].as_object() {
                for (suffix, opts) in volumes {
                    if crate::util::ident(suffix).is_ok()
                        && (opts.is_null() || opts.as_object().is_some_and(|o| o.is_empty()))
                    {
                        owners.insert(format!("{key}_{suffix}"), (key.clone(), id.clone()));
                    }
                }
            }
        }
    }
    Ok(owners)
}

fn volume(v: &Value, owners: &Owners) -> Result<Tree> {
    let name = text(v, "Name")?;
    ensure!(
        (1..=255).contains(&name.len())
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        crate::language::Msg("server.ops.volume_name")
    );
    let Ok((stamp, path)) = crate::uninstall::local_volume(v, name) else {
        let mut row = directory("volume", name, "", "unsupported");
        row.warn(Msg("server.storage.driver"));
        return Ok((row, None));
    };
    let project = owners
        .get(name)
        .filter(|(key, _)| crate::uninstall::volume_identity(v, key, name).is_ok())
        .map_or("", |(_, id)| id);
    Ok((directory("volume", name, project, &stamp), Some(path)))
}

async fn volumes(owners: &Owners) -> Result<Vec<Tree>> {
    let docker = "/usr/bin/docker";
    if !Path::new(docker).is_file() {
        return Ok(vec![]);
    }
    let list = String::from_utf8(
        output(
            program(docker).args(["volume", "ls", "--quiet"]),
            3,
            256 * 1024,
        )
        .await?,
    )?;
    let mut names = list
        .lines()
        .filter(|n| !n.is_empty() && !n.starts_with('-'))
        .collect::<Vec<_>>();
    names.sort_by_key(|name| (!owners.contains_key(*name), *name));
    let mut result = Vec::new();
    for part in names[..names.len().min(MAX_TREES + 1)].chunks(32) {
        let response = String::from_utf8(
            output(
                program(docker)
                    .args(["volume", "inspect", "--format", "{{json .}}", "--"])
                    .args(part),
                3,
                2 * 1024 * 1024,
            )
            .await?,
        )?;
        for line in response.lines() {
            let v: Value = serde_json::from_str(line)?;
            if part.contains(&field(&v, "Name")) {
                result.push(volume(&v, owners)?);
            }
        }
    }
    Ok(result)
}

async fn measure(report: &mut Report, mut trees: Vec<Tree>, cursor: usize) {
    // Give managed volumes priority over unrelated Docker assets if the cap
    // is reached. The cursor advances even after a timeout.
    trees.sort_by_cached_key(|(item, _)| {
        (
            match item.kind.as_str() {
                "volume" if !item.project.is_empty() => 0,
                "logs" => 1,
                "project" => 2,
                _ => 3,
            },
            item.name.clone(),
        )
    });
    if trees.len() > MAX_TREES {
        trees.truncate(MAX_TREES);
        report.warn(Text {
            key: "server.storage.limit",
            args: json!({"count":MAX_TREES}),
        });
    }
    let indices = trees
        .iter()
        .enumerate()
        .filter(|(_, (_, dir))| dir.is_some())
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    report.total = indices.len();
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let deadline = Instant::now() + Duration::from_secs(12);
    for offset in 0..indices.len().min(PER_PASS) {
        let pos = (cursor % indices.len() + offset) % indices.len();
        let (row, dir) = &mut trees[indices[pos]];
        let Some(dir) = dir else { continue };
        if Instant::now() >= deadline {
            break;
        }
        report.visited += 1;
        report.cursor = (pos + 1) % indices.len();
        let read = async {
            ensure!(
                local_tree(&mountinfo, dir, row.kind == "volume"),
                crate::language::Msg("server.ops.nested")
            );
            size(dir).await
        };
        match tokio::time::timeout_at(deadline, read).await {
            Ok(Ok(bytes)) => row.used = Some(bytes),
            _ => row.warn(Msg("server.storage.failed")),
        }
    }
    report.items.extend(trees.into_iter().map(|(mut row, dir)| {
        if dir.is_some() && row.used.is_none() && row.warning.is_empty() {
            row.warn(Msg("server.storage.waiting"));
        }
        row
    }));
}

async fn scan(root: &Path, cursor: usize) -> Result<Report> {
    let table = fs::read_to_string("/proc/self/mountinfo")?;
    let mut report = Report {
        items: mounts(&table),
        ..Default::default()
    };
    let mut trees = Vec::new();
    for (name, path, _) in LOG_AREAS {
        if !local_tree(&table, Path::new(path), false)
            || Path::new(path).try_exists().unwrap_or(true)
        {
            trees.push((directory("logs", name, "", path), Some(path.into())));
        }
    }
    let owners = projects(root, &mut trees).unwrap_or_else(|_| {
        report.warn(Msg("server.storage.projects"));
        Owners::new()
    });
    match timeout(Duration::from_secs(6), volumes(&owners)).await {
        Ok(Ok(list)) => trees.extend(list),
        _ => report.warn(Msg("server.storage.docker")),
    }
    measure(&mut report, trees, cursor).await;
    report.checked = now();
    Ok(report)
}

pub async fn executor(root: &Path, op: &str, data: &Value) -> Result<Value> {
    match op {
        "disk-scan" => Ok(json!(
            scan(root, data["cursor"].as_u64().unwrap_or(0) as usize).await?
        )),
        "disk-devices" | "disk-mount-plan" | "disk-mount" => devices::execute(root, op, data).await,
        _ => bail!(crate::language::Msg("server.ops.disk_op")),
    }
}

pub async fn call(node: &Node, op: &str, data: Value) -> Result<Value> {
    if op == "disk-overview" {
        return Ok(json!(
            node.db.load::<Report>(REPORT).await?.unwrap_or_default()
        ));
    }
    if op == "disk-history" {
        let key = text(&data, "key")?;
        let history = node.db.load::<History>(HISTORY).await?.unwrap_or_default();
        return Ok(
            json!({"key":key,"points":history.get(key).context(Msg("server.storage.first"))?}),
        );
    }
    let _hold = node
        .checks
        .try_acquire()
        .map_err(|e| crate::language::Msg("server.ops.disk_busy").because(e))?;
    let _lock = if op == "disk-mount" {
        Some(node.write_slot().await?)
    } else {
        None
    };
    let params = if op == "disk-scan" {
        json!({"cursor":node.db.load::<Report>(REPORT).await?.unwrap_or_default().cursor})
    } else {
        data
    };
    let result = node
        .broker
        .run(Task::Disks {
            action: op.into(),
            data: params,
        })
        .await?;
    if op == "disk-mount" {
        node.db
            .record_text(
                "disk-mount",
                None,
                Text {
                    key: "server.storage.mounted",
                    args: json!({"target":text(&result,"target")?}),
                },
            )
            .await?;
    }
    if op != "disk-scan" {
        return Ok(result);
    }
    let mut report: Report = serde_json::from_value(result)?;
    node.db
        .run(move |c| {
            let tx = c.transaction()?;
            let mut history: History = crate::store::get(&tx, HISTORY)?.unwrap_or_default();
            remember(&mut history, &mut report);
            crate::store::put(&tx, HISTORY, &history)?;
            crate::store::put(&tx, REPORT, &report)?;
            tx.commit()?;
            Ok(json!(report))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn stored_log_readings_keep_the_original_key_cursor_and_previous_value() -> Result<()> {
        let id = digest("logs:Системные журналы:/var/log");
        let mut area = directory("logs", "Системные журналы", "", "/var/log");
        assert_eq!(area.key, id);
        area.warn(Msg("server.storage.waiting"));
        let mut report = Report {
            checked: 10800,
            cursor: 12,
            items: vec![area],
            ..Default::default()
        };
        report.warn(Msg("server.storage.projects"));
        let mut history = History::from([(
            id.clone(),
            VecDeque::from([Reading {
                at: 7200,
                bytes: 42,
            }]),
        )]);
        remember(&mut history, &mut report);
        let source = json!(report);
        for (tag, name, warning) in [
            ("en", "System logs", "Waiting"),
            ("ru", "Системные журналы", "Замер по очереди"),
            ("de", "Systemprotokolle", "Messung steht"),
        ] {
            let mut view = source.clone();
            crate::language::resolve("panel", tag)
                .scope(async { present("disk-overview", &mut view) })
                .await;
            let row = &view["items"][0];
            assert_eq!(row["key"], id);
            assert_eq!(row["name"], name);
            assert!(field(row, "warning").contains(warning));
            assert_eq!(row["previous"]["bytes"], 42);
            assert_eq!(view["cursor"], 12);
            assert!(row["used"].is_null());
            assert_eq!(view["warning_labels"][0]["key"], "server.storage.projects");
            assert_eq!(json!(report), source);
        }
        let mut old = json!({"items":[{"kind":"logs","name":"Системные журналы","key":id},
            {"kind":"volume","name":"System logs","key":id,"labels":{"name":Msg("server.storage.logs").presentation()}}],"warnings":["older report"]});
        crate::language::resolve("panel", "de")
            .scope(async { present("disk-scan", &mut old) })
            .await;
        assert_eq!(old["items"][0]["name"], "Systemprotokolle");
        assert_eq!(old["items"][1]["name"], "System logs");
        assert_eq!(old["warning_labels"][0]["args"]["text"], "older report");
        Ok(())
    }

    #[test]
    fn forecast_needs_sustained_growth_and_enough_time() {
        let series = |values: &[u64]| {
            values
                .iter()
                .enumerate()
                .map(|(i, &bytes)| Reading {
                    at: i as i64 * 28800,
                    bytes,
                })
                .collect::<VecDeque<_>>()
        };
        let mut points = series(&[10, 20, 30, 40]);
        let forecast = trend(&points, Some(91)).unwrap();
        assert_eq!((forecast.per_day, forecast.days_left), (30, Some(4)));
        assert_eq!(trend(&points, None).unwrap().days_left, None);
        points[3].at -= 1;
        assert!(trend(&points, Some(10)).is_none());
        for v in [
            &[1, 2],
            &[1, 1, 1, 1][..],
            &[10, 10, 90, 90],
            &[50, 40, 30, 20],
            &[1, 90, 91, 92, 4],
        ] {
            assert!(trend(&series(v), Some(100)).is_none_or(|f| f.days_left.is_none()));
        }
    }
    #[test]
    fn missed_sample_uses_last_good_reading_and_history_is_bounded() {
        let mut history = History::new();
        let mut record = |checked, used| {
            let mut r = Report {
                checked,
                items: vec![Area {
                    used,
                    ..Default::default()
                }],
                ..Default::default()
            };
            remember(&mut history, &mut r);
            r.items.remove(0)
        };
        assert_eq!(record(1, Some(40)).change, None);
        assert_eq!(record(2, Some(44)).change, Some(4));
        let missed = record(3605, None);
        assert!(missed.used.is_none() && missed.change.is_none());
        assert_eq!(missed.previous.unwrap().bytes, 44);
        assert_eq!(record(7200, Some(34)).change, Some(-10));
        for n in 3..300 {
            record(n * 3600, Some(n as u64));
        }
        assert_eq!(history[""].len(), 240);
        let mut report = Report {
            checked: 70 * 86400,
            ..Default::default()
        };
        remember(&mut history, &mut report);
        assert!(history.is_empty());
    }
    #[test]
    fn untrusted_sources_are_not_walked_or_exposed() {
        let data = "1 2 3:4 / / rw - ext4 /dev/fixture rw\n2 1 1:5 / /mnt/test\\040one rw - cifs //secret.example/share rw\n3 1 0:0 / /proc rw - proc proc rw\n";
        assert!(local_tree(data, Path::new("/var/log"), false));
        assert!(!local_tree(data, Path::new("/mnt/test one/apps"), false));
        assert!(!local_tree(data, Path::new("/mnt"), false));
        let local = "1 2 3:4 / /var/log rw - ext4 /dev/fixture rw";
        assert!(local_tree(local, Path::new("/var/log"), false));
        assert!(!local_tree(local, Path::new("/var/log"), true));
        let rows = mounts(data);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].size.is_some() && rows[0].free.is_some());
        assert_eq!(rows[1].name, "/mnt/test one");
        assert!(rows[1].used.is_none() && rows[1].inodes_free.is_none());
        assert!(
            !serde_json::to_string(&rows)
                .unwrap()
                .contains("secret.example")
        );
    }
    #[tokio::test]
    async fn compose_volume_growth_matches_manifest_and_both_labels() -> Result<()> {
        use crate::deploy::{Deployment, Runtime};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let app = Deployment {
            config: serde_json::from_value(
                json!({"project":"site","instance":"prod","method":"compose","service":"web","source":"compose.yml"}),
            )?,
            runtime: Runtime {
                release: uuid::Uuid::new_v4().simple().to_string(),
                ..Default::default()
            },
        };
        let key = app.config.runtime();
        let name = format!("{key}_data");
        let dir = runtime::control_dir(root, &app);
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.parent().unwrap().join("active.json"),
            serde_json::to_vec(&app)?,
        )?;
        fs::write(
            dir.join("compose.json"),
            serde_json::to_vec(&json!({"volumes":{"data":{},"foreign":{"external":true}}}))?,
        )?;
        let mut paths = Vec::new();
        let owners = projects(root, &mut paths)?;
        assert_eq!(owners.len(), 1);
        let path = root.join("volumes").join(&name).join("_data");
        fs::create_dir_all(&path)?;
        let mut raw = json!({"Name":name,"Driver":"local","Scope":"local","Mountpoint":path,"CreatedAt":"test",
            "Labels":{"com.docker.compose.project":key,"com.docker.compose.volume":"data"}});
        let mut history = History::new();
        for n in 0..=1 {
            if n > 0 {
                fs::write(path.join("growth"), vec![1u8; 2 * 1024 * 1024])?;
            }
            let mut result = Report {
                checked: now() + n,
                ..Default::default()
            };
            measure(&mut result, vec![volume(&raw, &owners)?], 0).await;
            remember(&mut history, &mut result);
            let area = &result.items[0];
            assert_eq!(area.project, "site:prod");
            let (identity, _) = crate::uninstall::local_volume(&raw, &name)?;
            assert_eq!(area.key, volume_key(&name, &identity));
            assert_ne!(area.key, volume_key(&name, "another-identity"));
            assert!(area.used.is_some(), "{}", area.warning);
            if n > 0 {
                assert!(area.change.is_some_and(|v| v > 0));
            }
        }
        raw["Labels"]["com.docker.compose.volume"] = json!("wrong");
        assert!(volume(&raw, &owners)?.0.project.is_empty());
        raw["Options"] = json!({"device":"external"});
        assert!(volume(&raw, &owners)?.1.is_none());
        Ok(())
    }
    #[tokio::test]
    async fn low_priority_measurement_rotates_and_rejects_symlink_targets() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let link = tmp.path().join("external");
        std::os::unix::fs::symlink("/", &link)?;
        assert!(size(&link).await.is_err());
        let mut report = Report::default();
        let dirs = (0..=PER_PASS)
            .map(|pos| {
                (
                    directory("project", &format!("{pos:02}"), "", ""),
                    Some(tmp.path().to_owned()),
                )
            })
            .collect::<Vec<_>>();
        measure(&mut report, dirs.clone(), 0).await;
        assert_eq!((report.visited, report.cursor), (PER_PASS, PER_PASS));
        assert!(report.items.last().unwrap().used.is_none());
        let mut later = Report::default();
        measure(&mut later, dirs, report.cursor).await;
        assert!(later.items.last().unwrap().used.is_some());
        assert!(
            executor(tmp.path(), "disk-format", &json!({}))
                .await
                .is_err()
        );
        Ok(())
    }
}
