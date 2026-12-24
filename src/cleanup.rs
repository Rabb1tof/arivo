use crate::{
    broker::{Task, output, program},
    deploy::Deployment,
    node::Node,
    now,
    runtime::{APPS, read_limited},
    util::{digest, field},
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct Policy {
    mode: String,
    days: [i64; 4],
    selected: [bool; 4],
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
            weekday: 7,
            hour: 4,
            minute: 0,
        }
    }
}
impl Policy {
    fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.mode.as_str(), "off" | "report" | "auto")
                && self.hour < 24
                && self.minute < 60
                && self.weekday <= 7,
            "Проверьте расписание"
        );
        ensure!(
            self.days.iter().all(|d| (1..=3650).contains(d)),
            "Срок хранения от 1 до 3650 дней"
        );
        ensure!(
            self.mode != "auto" || self.selected.iter().any(|b| *b),
            "Выберите категории для очистки"
        );
        Ok(())
    }
    fn due(&self, t: i64) -> bool {
        if self.mode == "off" {
            return false;
        }
        let Some(local) = Utc.timestamp_opt(t + 10800, 0).single() else {
            return false;
        };
        (self.weekday == 0 || self.weekday as u32 == local.weekday().number_from_monday())
            && self.hour as u32 == local.hour()
            && self.minute as u32 == local.minute()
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
}
fn age(meta: &fs::Metadata) -> i64 {
    (now() - meta.mtime()).max(0) / 86400
}
fn total(dir: &Path, depth: u8, left: &mut usize) -> Result<u64> {
    ensure!(
        depth < 40 && *left > 0,
        "Слишком большой каталог для автоочистки"
    );
    *left -= 1;
    let meta = fs::symlink_metadata(dir)?;
    let mut size = meta.blocks() * 512;
    if meta.is_dir() {
        for f in fs::read_dir(dir)? {
            size += total(&f?.path(), depth + 1, left)?;
        }
    }
    Ok(size)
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
fn file_candidates(root: &Path, apps: &Path, rules: &Policy) -> Result<Vec<Candidate>> {
    let mut out = vec![];
    for (kind, folder, suffixes) in [
        (0, "archives", &[".log.gz", ".log.old"][..]),
        (2, "cache", &[".part", ".tmp"][..]),
    ] {
        let dir = root.join(folder);
        if !dir.is_dir() {
            continue;
        }
        for e in fs::read_dir(dir)?.take(10000) {
            let f = e?;
            let name = f.file_name().to_string_lossy().to_string();
            if !f.file_type()?.is_file() || !suffixes.iter().any(|suffix| name.ends_with(suffix)) {
                continue;
            }
            let m = f.metadata()?;
            if age(&m) < rules.days[kind] {
                continue;
            }
            let id = digest(format!(
                "{kind}:{name}:{}:{}:{}",
                m.ino(),
                m.mtime(),
                m.len()
            ));
            out.push(Candidate {
                kind,
                name,
                bytes: m.len(),
                age: age(&m),
                id,
                paths: vec![f.path()],
            });
        }
    }
    for dir in directories(&root.join("instances"))? {
        let active = dir.join("active.json");
        if !active.is_file() {
            continue;
        }
        let current: Deployment = serde_json::from_slice(&read_limited(&active, 256 * 1024)?)?;
        let instance = current.config.runtime();
        if dir.file_name().and_then(|v| v.to_str()) != Some(instance.as_str()) {
            continue;
        }
        let mut protected = BTreeSet::from([current.runtime.release]);
        if let Some(id) = current.runtime.previous {
            protected.insert(id);
        }
        let mut versions = vec![];
        for rel in directories(&dir)? {
            let Some(name) = rel.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if uuid::Uuid::try_parse(name).is_err() {
                continue;
            }
            let manifest = rel.join("manifest.json");
            if manifest.exists() {
                let item: Deployment =
                    serde_json::from_slice(&read_limited(&manifest, 256 * 1024)?)?;
                ensure!(
                    item.config.runtime() == instance && item.runtime.release == name,
                    "Неизвестный владелец релиза"
                );
                versions.push((
                    item.runtime.changed,
                    name.to_owned(),
                    item.config.version.clone(),
                ));
            } else if age(&fs::symlink_metadata(&rel)?) >= rules.days[2] {
                let target = apps.join(&instance).join(name);
                let mut paths = vec![rel.clone()];
                if target.is_dir() {
                    paths.push(target)
                }
                let bytes = paths
                    .iter()
                    .map(|p| total(p, 0, &mut 100_000))
                    .collect::<Result<Vec<_>>>()?
                    .into_iter()
                    .sum();
                out.push(Candidate {
                    kind: 2,
                    id: digest(format!("{instance}:{name}")),
                    name: format!("{} · незавершённая сборка", current.config.id()),
                    age: age(&fs::symlink_metadata(&rel)?),
                    bytes,
                    paths,
                });
            }
        }
        versions.sort_by_key(|v| std::cmp::Reverse(v.0));
        for (_, release, _) in versions.iter().take(3) {
            protected.insert(release.clone());
        }
        for (ts, name, version) in versions {
            let days = (now() - ts) / 86400;
            if protected.contains(&name) || days < rules.days[3] {
                continue;
            }
            let mut paths = vec![dir.join(&name)];
            let base = apps.join(&instance);
            for p in [base.join(&name), base.join(format!("{name}.sh"))] {
                if p.exists() {
                    paths.push(p)
                }
            }
            let bytes = paths
                .iter()
                .map(|p| total(p, 0, &mut 100_000))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .sum();
            out.push(Candidate {
                kind: 3,
                id: digest(format!("{instance}:{name}")),
                name: format!("{} · {version}", current.config.id()),
                age: days,
                bytes,
                paths,
            });
        }
    }
    Ok(out)
}
async fn images(rules: &Policy, root: &Path) -> Result<Vec<Candidate>> {
    if !Path::new("/var/run/docker.sock").exists() {
        return Ok(vec![]);
    }
    let ids = output(
        program("/usr/bin/docker").args([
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
    let mut referenced = BTreeSet::new();
    for dir in directories(&root.join("instances"))? {
        for rel in directories(&dir)? {
            if let Ok(value) = fs::read_to_string(rel.join("image")) {
                referenced.insert(value);
            }
        }
    }
    let mut rows = vec![];
    for id in std::str::from_utf8(&ids)?.lines().take(500) {
        if !id.starts_with("sha256:") || id.len() != 71 || referenced.contains(id) {
            continue;
        }
        let used = output(
            program("/usr/bin/docker").args([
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
            program("/usr/bin/docker").args([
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
        let Some((date, size)) = std::str::from_utf8(&raw)?.trim().split_once(' ') else {
            continue;
        };
        let days = (now() - chrono::DateTime::parse_from_rfc3339(date)?.timestamp()) / 86400;
        if days >= rules.days[1] {
            rows.push(Candidate {
                kind: 1,
                id: id.into(),
                name: id[..19].into(),
                age: days,
                bytes: size.parse()?,
                paths: vec![],
            })
        }
    }
    Ok(rows)
}
pub async fn execute(root: &Path, rules: Policy, confirm: Option<String>) -> Result<Value> {
    rules.validate()?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("deployment.lock"))?;
    guard
        .try_lock()
        .context("Уже выполняется задание на узле")?;
    let mut items = file_candidates(root, Path::new(APPS), &rules)?;
    if rules.selected[1] {
        items.extend(images(&rules, root).await?);
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    items.truncate(1000);
    let selected = items
        .iter()
        .filter(|v| rules.selected[v.kind])
        .collect::<Vec<_>>();
    let hash = digest(serde_json::to_vec(&(&rules, &selected))?);
    let bytes = selected.iter().map(|c| c.bytes).sum::<u64>();
    if let Some(expected) = confirm {
        ensure!(
            hash == expected,
            "Список изменился. Откройте предпросмотр заново"
        );
        ensure!(rules.mode != "report", "В режиме отчёта удаление отключено");
        for candidate in &selected {
            if candidate.kind == 1 {
                output(
                    program("/usr/bin/docker").args(["image", "rm", &candidate.id]),
                    60,
                    16384,
                )
                .await?;
            } else {
                for path in &candidate.paths {
                    let meta = fs::symlink_metadata(path)?;
                    if meta.is_dir() {
                        fs::remove_dir_all(path)?
                    } else {
                        fs::remove_file(path)?
                    }
                }
            }
        }
        return Ok(json!({"count":selected.len(),"bytes":bytes}));
    }
    Ok(json!({"items":items,"confirmed":hash,"bytes":bytes,"count":selected.len()}))
}
impl Node {
    pub async fn maintenance(&self, op: &str, data: Value) -> Result<Value> {
        let policy: Policy = self.db.load("cleanup").await?.unwrap_or_default();
        match op {
            "cleanup-policy" => Ok(
                json!({"policy":policy,"events":self.db.events(Some("cleanup".into()),12).await?}),
            ),
            "save-cleanup" => {
                let policy: Policy = serde_json::from_value(data["policy"].clone())?;
                policy.validate()?;
                self.db.save("cleanup", &policy).await?;
                self.db
                    .audit(
                        "cleanup",
                        format!(
                            "Расписание очистки · {}",
                            match policy.mode.as_str() {
                                "auto" => "автоматическое удаление",
                                "report" => "только отчёт",
                                _ => "выключено",
                            }
                        ),
                    )
                    .await?;
                Ok(json!(true))
            }
            "cleanup-preview" | "cleanup-run" => {
                let _slot = self.jobs.try_acquire().context("Задание уже выполняется")?;
                let confirm = if op == "cleanup-run" {
                    Some(field(&data, "confirmed").to_owned())
                } else {
                    None
                };
                let r = self
                    .broker
                    .run(Task::Cleanup {
                        rules: policy,
                        confirm,
                    })
                    .await?;
                if op == "cleanup-run" {
                    self.db
                        .audit("cleanup", format!("Удалено объектов: {}", r["count"]))
                        .await?;
                }
                Ok(r)
            }
            _ => bail!("Недоступно"),
        }
    }
    pub async fn cleanup_tick(&self) -> Result<()> {
        self.cleanup_at(now()).await
    }
    async fn cleanup_at(&self, ts: i64) -> Result<()> {
        let Some(rules) = self.db.load::<Policy>("cleanup").await? else {
            return Ok(());
        };
        if !rules.due(ts) || self.db.load::<i64>("last_cleanup").await? == Some(ts / 60) {
            return Ok(());
        }
        let _slot = self.jobs.try_acquire().context("Узел занят")?;
        self.db.save("last_cleanup", &(ts / 60)).await?;
        let r = self
            .broker
            .run(Task::Cleanup {
                rules: rules.clone(),
                confirm: None,
            })
            .await?;
        if rules.mode == "auto" {
            let result = self
                .broker
                .run(Task::Cleanup {
                    rules,
                    confirm: Some(field(&r, "confirmed").into()),
                })
                .await?;
            self.db
                .audit(
                    "cleanup",
                    format!("Автоочистка · удалено объектов: {}", result["count"]),
                )
                .await?;
        } else {
            self.db
                .audit(
                    "cleanup",
                    format!("Отчёт · объектов: {}, байт: {}", r["count"], r["bytes"]),
                )
                .await?
        }
        Ok(())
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
