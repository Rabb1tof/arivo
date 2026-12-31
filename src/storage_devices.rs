//! Optional SMART reads and a narrow, preconfigured systemd mount.
//! Neither device paths nor mount options are supplied by the caller.
use crate::{
    broker::{output, program},
    runtime,
    util::{digest, field, text},
};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    time::{Instant, timeout},
};

const SMART: &str = "/usr/sbin/smartctl";
const CTL: &str = "/usr/bin/systemctl";

fn physical(v: &Value) -> Option<&str> {
    let name = field(v, "kname");
    let plain = (1..=48).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_alphanumeric());
    let disk = matches!(field(v, "tran"), "sata" | "ata" | "sas" | "nvme" | "scsi");
    (v["type"] == "disk" && plain && disk).then_some(name)
}
fn health(v: &Value) -> Value {
    // Bit 3 (failing health) is a valid response, not an I/O failure.
    // Avoid returning serial numbers, paths or smartctl's free-form fields.
    json!({"passed":v["smart_status"]["passed"].as_bool(),
        "celsius":v["temperature"]["current"].as_i64().filter(|v|(-60..=200).contains(v)),
        "hours":v["power_on_time"]["hours"].as_u64()})
}
async fn smart(name: &str) -> Result<Value> {
    let path = Path::new("/dev").join(name);
    ensure!(
        fs::symlink_metadata(&path)?.file_type().is_block_device(),
        crate::language::Msg("server.ops.device")
    );
    let mut child = program(SMART)
        .args(["-j", "-n", "standby", "-H", "-A", "-i"])
        .arg(path)
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut buf = Vec::new();
    child
        .stdout
        .take()
        .ok_or(crate::language::Msg("server.ops.smart_channel"))?
        .take(256 * 1024 + 1)
        .read_to_end(&mut buf)
        .await?;
    ensure!(
        buf.len() <= 256 * 1024,
        crate::language::Msg("server.ops.smart_report")
    );
    let status = child.wait().await?;
    ensure!(
        status.code().is_some_and(|s| s & 3 == 0),
        crate::language::Msg("server.ops.asleep")
    );
    Ok(health(&serde_json::from_slice(&buf)?))
}
async fn devices() -> Result<Vec<Value>> {
    let raw = output(
        program("/usr/bin/lsblk").args(["--nodeps", "--json", "--output", "KNAME,TYPE,TRAN"]),
        3,
        256 * 1024,
    )
    .await?;
    let data: Value = serde_json::from_slice(&raw)?;
    let mut disks = Vec::new();
    let until = Instant::now() + Duration::from_secs(10);
    for name in data["blockdevices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(physical)
        .take(16)
    {
        let info = if Path::new(SMART).is_file() && Instant::now() < until {
            timeout(Duration::from_secs(3), smart(name))
                .await
                .ok()
                .and_then(Result::ok)
        } else {
            None
        };
        disks.push(json!({"name":name,"smart":info}));
    }
    Ok(disks)
}

#[derive(Clone, Serialize)]
struct Prepared {
    target: String,
    uuid: String,
    fs: String,
    unit: String,
}
impl Prepared {
    fn source(&self) -> PathBuf {
        Path::new("/dev/disk/by-uuid").join(&self.uuid)
    }
}
pub(crate) fn mount_unit(target: &str) -> Result<String> {
    let name = target
        .strip_prefix("/mnt/")
        .ok_or(crate::language::Msg("server.ops.mount_point"))?;
    ensure!(
        (1..=64).contains(&name.len())
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        crate::language::Msg("server.ops.prepared")
    );
    Ok(format!("mnt-{name}.mount"))
}
fn options_valid(opts: &str, fstab: bool) -> bool {
    let opts = opts.split(',').collect::<BTreeSet<_>>();
    let safe = ["noauto", "ro", "nosuid", "nodev", "noexec", "noload"];
    opts.iter().all(|s| safe.contains(s) && !s.is_empty())
        && safe
            .iter()
            .all(|s| opts.contains(s) || (*s == "noauto" && !fstab))
}

fn prepared(raw: &str) -> Vec<Prepared> {
    let mut dirs = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    let mut rows = Vec::new();
    for line in raw.lines() {
        let parts = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace()
            .collect::<Vec<_>>();
        let [device, target, kind, options, dump, fsck] = parts.as_slice() else {
            continue;
        };
        if !dirs.insert(*target) {
            duplicates.insert(*target);
            continue;
        }
        let (Ok(unit), Some(uuid)) = (mount_unit(target), device.strip_prefix("UUID=")) else {
            continue;
        };
        if *kind == "ext4"
            && *dump == "0"
            && *fsck == "0"
            && options_valid(options, true)
            && uuid::Uuid::try_parse(uuid).is_ok_and(|v| v.to_string() == uuid)
        {
            rows.push(Prepared {
                target: (*target).into(),
                uuid: uuid.into(),
                fs: (*kind).into(),
                unit,
            });
        }
    }
    rows.retain(|row| !duplicates.contains(row.target.as_str()));
    rows.truncate(16);
    rows
}
fn settings() -> Result<Vec<Prepared>> {
    let table = Path::new("/etc/fstab");
    let meta = fs::symlink_metadata(table)?;
    ensure!(
        meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
        crate::language::Msg("server.ops.fstab_owner")
    );
    Ok(prepared(std::str::from_utf8(&runtime::read_limited(
        table,
        256 * 1024,
    )?)?))
}
fn check_props(entry: &Prepared, props: &str) -> Result<()> {
    let p = props
        .lines()
        .filter_map(|s| s.split_once('='))
        .collect::<BTreeMap<_, _>>();
    let get = |key| p.get(key).copied().unwrap_or("");
    ensure!(
        get("Id") == entry.unit
            && get("Where") == entry.target
            && get("Type") == entry.fs
            && get("SourcePath") == "/etc/fstab"
            && get("FragmentPath") == format!("/run/systemd/generator/{}", entry.unit)
            && get("DropInPaths").is_empty()
            && get("NeedDaemonReload") == "no"
            && get("LoadState") == "loaded"
            && get("ActiveState") == "inactive"
            && get("What") == entry.source().as_os_str()
            && options_valid(get("Options"), false),
        crate::language::Msg("server.ops.fstab")
    );
    Ok(())
}
async fn review(entry: &Prepared) -> Result<String> {
    let target = Path::new(&entry.target);
    let meta = fs::symlink_metadata(target)?;
    let base = fs::symlink_metadata("/mnt")?;
    ensure!(
        target.canonicalize()? == target
            && [&meta, &base]
                .into_iter()
                .all(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0),
        crate::language::Msg("server.ops.root_directory")
    );
    let device = entry.source().canonicalize()?;
    let block = fs::symlink_metadata(&device)?;
    ensure!(
        block.file_type().is_block_device() && device.starts_with("/dev"),
        crate::language::Msg("server.ops.uuid")
    );
    let dev = format!(
        "{}:{}",
        libc::major(block.rdev()),
        libc::minor(block.rdev())
    );
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    ensure!(
        !mounts.lines().any(|line| {
            let mut words = line.split_ascii_whitespace();
            words.nth(2) == Some(dev.as_str()) || words.nth(1) == Some(entry.target.as_str())
        }) && fs::read_dir(target)?.next().is_none(),
        crate::language::Msg("server.ops.device_busy")
    );
    let props=String::from_utf8(output(program(CTL).args(["show","--property=Id,Where,What,Type,Options,SourcePath,FragmentPath,DropInPaths,ActiveState,LoadState,NeedDaemonReload","--",&entry.unit]),3,65536).await?)?;
    check_props(entry, &props)?;
    Ok(digest(serde_json::to_vec(&(
        entry,
        props,
        dev,
        meta.ino(),
        meta.dev(),
        block.ino(),
    ))?))
}

pub(super) async fn execute(root: &Path, op: &str, data: &Value) -> Result<Value> {
    if op == "disk-devices" {
        let result = devices().await;
        let mut choices = vec![];
        let ready = settings();
        let readable = ready.is_ok();
        for entry in ready.unwrap_or_default() {
            if review(&entry).await.is_ok() {
                choices.push(entry);
            }
        }
        return Ok(
            json!({"supported":Path::new(SMART).is_file(),"detected":result.is_ok(),
            "smart_install":crate::packages::manager().is_ok(),
            "devices":result.unwrap_or_default(),"table":readable,"prepared":choices}),
        );
    }
    let target = text(data, "target")?;
    mount_unit(target)?;
    let _hold = runtime::lock(root)?;
    let entry = settings()?
        .into_iter()
        .find(|row| row.target == target)
        .ok_or(crate::language::Msg("server.ops.unprepared"))?;
    let token = review(&entry).await?;
    if op == "disk-mount-plan" {
        return Ok(
            json!({"plan":token,"target":target,"uuid":entry.uuid,"fs":entry.fs,"readonly":true}),
        );
    }
    ensure!(
        op == "disk-mount" && data["confirm"] == true && data["plan"] == token,
        crate::language::Msg("server.ops.mount_changed")
    );
    output(program(CTL).args(["start", "--", &entry.unit]), 95, 65536)
        .await
        .map_err(|error| crate::language::Msg("server.ops.mount_failed").because(error))?;
    let actual = fs::read_to_string("/proc/self/mountinfo")?;
    let dev = fs::metadata(entry.source())?.rdev();
    let number = format!("{}:{}", libc::major(dev), libc::minor(dev));
    ensure!(
        actual.lines().any(|line| {
            let p = line.split_ascii_whitespace().collect::<Vec<_>>();
            p.get(2) == Some(&number.as_str())
                && p.get(4) == Some(&target)
                && p.get(5).is_some_and(|s| {
                    let flags = s.split(',').collect::<BTreeSet<_>>();
                    ["ro", "nosuid", "nodev", "noexec"]
                        .iter()
                        .all(|f| flags.contains(f))
                })
        }),
        crate::language::Msg("server.ops.mount_options")
    );
    Ok(json!({"target":target,"readonly":true,"verified":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_readonly_no_recovery_mounts_from_generator() -> Result<()> {
        let id = "fbe78cff-0000-4000-8000-000000000001";
        let flags = "noauto,ro,nodev,noexec,nosuid,noload";
        let row = format!("UUID={id} /mnt/archive ext4 {flags} 0 0");
        let mut list = prepared(&row);
        assert_eq!(list.len(), 1);
        let entry = list.pop().unwrap();
        assert_eq!(entry.unit, "mnt-archive.mount");
        let p = format!(
            "Id=mnt-archive.mount\nWhere=/mnt/archive\nType=ext4\nWhat=/dev/disk/by-uuid/{id}\nActiveState=inactive\nLoadState=loaded\nSourcePath=/etc/fstab\nFragmentPath=/run/systemd/generator/mnt-archive.mount\nNeedDaemonReload=no\nOptions={flags}"
        );
        check_props(&entry, &p)?;
        for (from, to) in [
            ("inactive", "active"),
            ("noauto,ro", "noauto,rw"),
            ("=no\n", "=yes\n"),
            ("/run/systemd/generator", "/etc/systemd/system"),
            (id, "deadbeef"),
        ] {
            assert!(check_props(&entry, &p.replace(from, to)).is_err())
        }
        assert!(check_props(&entry, &format!("{p}\nDropInPaths=/etc/override")).is_err());
        assert!(prepared(&format!("{row}\n{row}")).is_empty());
        for (from, to) in [
            ("noauto,", ""),
            ("ro,", "rw,"),
            ("noload", "exec"),
            ("ext4", "vfat"),
            ("/mnt/archive", "/mnt/../etc"),
            ("0 0", "0 2"),
            (id, "invalid"),
        ] {
            assert!(prepared(&row.replace(from, to)).is_empty());
        }
        Ok(())
    }
    #[tokio::test]
    async fn private_device_fields_stay_local_and_bad_targets_are_rejected() -> Result<()> {
        assert_eq!(
            physical(&json!({"kname":"sda","type":"disk","tran":"sata"})),
            Some("sda")
        );
        for name in ["sda/../tty", "--all", "/dev/loop0", "x;rm"] {
            assert!(physical(&json!({"kname":name,"type":"disk","tran":"sata"})).is_none());
        }
        let d = health(
            &json!({"serial_number":"hidden","temperature":{"current":39},"smart_status":{"passed":false}}),
        );
        assert_eq!(d, json!({"passed":false,"celsius":39,"hours":null}));
        assert!(smart("arivodeviceabsent").await.is_err());
        let tmp = tempfile::tempdir()?;
        assert!(
            execute(
                tmp.path(),
                "disk-mount",
                &json!({"target":"/etc","confirm":true})
            )
            .await
            .is_err()
        );
        // Missing paths are rejected before invoking systemctl.
        let missing = Prepared {
            target: tmp.path().join("missing").display().to_string(),
            uuid: "invalid".into(),
            fs: "ext4".into(),
            unit: "invalid".into(),
        };
        assert!(review(&missing).await.is_err());
        Ok(())
    }
}
