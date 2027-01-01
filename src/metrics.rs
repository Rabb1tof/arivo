use crate::{now, store::Store};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, RwLock, watch};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Host {
    pub name: String,
    pub os: String,
    pub cores: usize,
    pub arch: String,
    pub total: u64,
    pub capacity: u64,
    pub interface: String,
    pub boot_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    pub cpu: Option<f64>,
    pub ram: Option<u64>,
    pub disk: Option<u64>,
    pub rx: Option<u64>,
    pub tx: Option<u64>,
    pub rd: Option<u64>,
    pub wr: Option<u64>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privileges: Option<serde_json::Value>,
    pub ts: i64,
    pub uptime: u64,
    pub host: Host,
    #[serde(flatten)]
    pub usage: Usage,
    pub swap: u64,
    pub swap_total: u64,
    pub load: [f64; 3],
    pub steal: Option<f64>,
    pub iowait: Option<f64>,
    pub psi: Option<f64>,
    pub free: u64,
    pub inodes_free: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filesystems: Option<HostSpace>,
    pub rss: u64,
    pub peak: u64,
    pub overhead: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<f64>,
    #[serde(default)]
    pub logical_cpus: usize,
    #[serde(skip)]
    pub(crate) capacity_since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovery: Option<Value>,
    #[serde(default)]
    pub inventory_version: u64,
    pub services: BTreeMap<String, Usage>,
}
#[derive(Clone, Copy, Debug, Default)]
struct Cpu {
    total: u64,
    idle: u64,
    steal: u64,
    wait: u64,
}
#[derive(Clone, Copy, Debug, Default)]
struct Counters {
    cpu: Option<u64>,
    ram: Option<u64>,
    rx: Option<u64>,
    tx: Option<u64>,
    rd: Option<u64>,
    wr: Option<u64>,
    inode: u64,
}
struct Raw {
    stamp: Instant,
    host: Host,
    sys: Cpu,
    usage: Counters,
    proc_ticks: Option<u64>,
    net: BTreeMap<String, (u64, u64)>,
    groups: BTreeMap<String, Counters>,
    recorded: std::collections::BTreeSet<String>,
    snapshot: Snapshot,
}
#[derive(Clone)]
pub struct Target {
    pub id: String,
    pub path: PathBuf,
    pub record: bool,
}
fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}
fn num(s: &str) -> u64 {
    s.trim().parse().unwrap_or_default()
}
fn entry(s: &str, field: &str) -> Option<u64> {
    s.lines().find_map(|l| {
        let mut p = l.split_whitespace();
        (p.next()? == field)
            .then(|| p.next()?.parse().ok())
            .flatten()
    })
}
fn kb(s: &str, field: &str) -> u64 {
    entry(s, field).unwrap_or(0) * 1024
}
fn cpu(s: &str) -> Result<Cpu> {
    let mut it = s.split_ascii_whitespace();
    ensure!(it.next() == Some("cpu"), "/proc/stat: CPU unavailable");
    let a: Vec<u64> = it.take(8).map(str::parse).collect::<Result<_, _>>()?;
    ensure!(a.len() == 8, "/proc/stat: incomplete CPU");
    Ok(Cpu {
        total: a.iter().sum(),
        idle: a[3] + a[4],
        steal: a[7],
        wait: a[4],
    })
}
fn cpu_ratio(now: u64, before: u64, elapsed: u64) -> Option<f64> {
    if elapsed == 0 {
        return None;
    }
    Some((now.checked_sub(before)? as f64 * 100. / elapsed as f64).clamp(0., 100.))
}
fn netdev(s: &str) -> BTreeMap<String, (u64, u64)> {
    s.lines()
        .filter_map(|line| {
            let (name, values) = line.split_once(':')?;
            let mut it = values.split_ascii_whitespace();
            let rx = it.next()?.parse().ok()?;
            let tx = it.nth(7)?.parse().ok()?;
            let name = name.trim();
            (name != "lo").then(|| (name.to_string(), (rx, tx)))
        })
        .collect()
}
fn default_iface() -> String {
    let routes = read("/proc/net/route");
    if let Some(name) = routes
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_ascii_whitespace();
            let name = cols.next()?;
            (cols.next()? == "00000000"
                && cols.next().is_some()
                && u16::from_str_radix(cols.next()?, 16).ok()? & 1 != 0)
                .then(|| (num(cols.nth(2).unwrap_or("0")), name.to_owned()))
        })
        .min()
        .map(|(_, n)| n)
    {
        return name;
    }
    netdev(&read("/proc/net/dev"))
        .into_keys()
        .min_by_key(|name| {
            !["en", "eth", "wl"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .unwrap_or_default()
}
fn disks(s: &str, devices: &[String]) -> (Option<u64>, Option<u64>) {
    let (mut r, mut w, mut any) = (0, 0, false);
    for line in s.lines() {
        let mut parts = line.split_ascii_whitespace();
        let Some(name) = parts.nth(2) else { continue };
        if !devices.iter().any(|d| d == name) {
            continue;
        }
        if let (Some(a), Some(b)) = (parts.nth(2), parts.nth(3)) {
            r += num(a) * 512;
            w += num(b) * 512;
            any = true;
        }
    }
    (any.then_some(r), any.then_some(w))
}
fn system_disks() -> Vec<String> {
    fs::read_dir("/sys/block")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| {
            let name = d.file_name().to_str()?.to_owned();
            if ["loop", "ram", "zram", "dm-", "md", "sr"]
                .iter()
                .any(|p| name.starts_with(p))
            {
                None
            } else {
                Some(name)
            }
        })
        .collect()
}
fn group(path: &Path) -> Option<Counters> {
    use std::os::unix::fs::MetadataExt;
    let inode = fs::metadata(path).ok()?.ino();
    let cpu = entry(&read(path.join("cpu.stat")), "usage_usec");
    let ram = read(path.join("memory.current")).trim().parse().ok();
    let io = fs::read_to_string(path.join("io.stat")).ok();
    let (mut rd, mut wr) = match &io {
        Some(s) if s.trim().is_empty() => (Some(0), Some(0)),
        _ => (None, None),
    };
    for kv in io.as_deref().unwrap_or_default().split_whitespace() {
        if let Some(v) = kv.strip_prefix("rbytes=") {
            *rd.get_or_insert(0) += num(v)
        }
        if let Some(v) = kv.strip_prefix("wbytes=") {
            *wr.get_or_insert(0) += num(v)
        }
    }
    // Never attribute the entire host interface to a process in the host namespace.
    let network = || -> Option<(u64, u64)> {
        let pid = fs::read_to_string(path.join("cgroup.procs"))
            .ok()?
            .lines()
            .next()?
            .parse::<u32>()
            .ok()?;
        let ns = fs::read_link(format!("/proc/{pid}/ns/net")).ok()?;
        if ns == fs::read_link("/proc/self/ns/net").ok()? {
            return None;
        }
        let interfaces = netdev(&fs::read_to_string(format!("/proc/{pid}/net/dev")).ok()?);
        if interfaces.is_empty() {
            return None;
        }
        Some(
            interfaces
                .values()
                .fold((0, 0), |(r, t), (a, b)| (r + a, t + b)),
        )
    };
    let (rx, tx) = network()
        .map(|(r, t)| (Some(r), Some(t)))
        .unwrap_or_default();
    Some(Counters {
        cpu,
        ram,
        rd,
        wr,
        inode,
        rx,
        tx,
    })
}
pub(crate) fn filesystem(path: &Path) -> Result<libc::statvfs> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut out = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: CString remains live, and a successful call initializes all fields.
    let st = unsafe {
        if libc::statvfs(path.as_ptr(), out.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        out.assume_init()
    };
    Ok(st)
}
pub fn space(path: &Path) -> Result<(u64, u64, u64, u64)> {
    let st = filesystem(path)?;
    Ok((
        st.f_blocks * st.f_frsize,
        (st.f_blocks - st.f_bfree) * st.f_frsize,
        st.f_bavail * st.f_frsize,
        st.f_favail,
    ))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Partition {
    path: PathBuf,
    capacity: u64,
    used: u64,
    free: u64,
    inodes_free: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostSpace {
    ts: i64,
    root: Partition,
    data: Option<Partition>,
    docker: Option<Partition>,
}

pub(crate) fn host_space(docker: Option<&str>) -> Result<Value> {
    let read = |path: &Path| -> Result<Partition> {
        let (capacity, used, free, inodes_free) = space(path)?;
        Ok(Partition {
            path: path.to_owned(),
            capacity,
            used,
            free,
            inodes_free,
        })
    };
    let docker = docker
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .and_then(|path| read(path).ok());
    Ok(json!(HostSpace {
        ts: now(),
        root: read(Path::new("/"))?,
        data: read(Path::new("/var/lib/arivo")).ok(),
        docker
    }))
}

impl Snapshot {
    fn host_storage(&mut self, report: Option<HostSpace>, isolated: bool) {
        if let Some(report) = report.filter(|s| {
            s.root.path == Path::new("/")
                && s.root.capacity > 0
                && s.root.used <= s.root.capacity
                && s.root.free <= s.root.capacity
                && (self.ts - 90..=self.ts + 10).contains(&s.ts)
        }) {
            self.host.capacity = report.root.capacity;
            self.usage.disk = Some(report.root.used);
            self.free = report.root.free;
            self.inodes_free = report.root.inodes_free;
            self.filesystems = Some(report);
        } else if isolated {
            // The container's writable layer is not the host root. A missing
            // measurement must not satisfy a threshold or look like a full disk.
            self.host.capacity = 0;
            self.usage.disk = None;
            self.free = 0;
            self.inodes_free = 0;
            self.filesystems = None;
        }
    }
}

fn info() -> Host {
    let name = read("/proc/sys/kernel/hostname").trim().to_owned();
    let os = read("/etc/os-release")
        .lines()
        .find_map(|s| s.strip_prefix("PRETTY_NAME="))
        .unwrap_or("Linux")
        .trim_matches('"')
        .to_owned();
    Host {
        name,
        os,
        cores: std::thread::available_parallelism().map_or(1, usize::from),
        arch: std::env::consts::ARCH.into(),
        boot_id: read("/proc/sys/kernel/random/boot_id").trim().into(),
        interface: default_iface(),
        ..Default::default()
    }
}
fn collect(mut host: Host, devices: &[String], targets: &[Target], isolated: bool) -> Result<Raw> {
    let stats = fs::read_to_string("/proc/stat")?;
    let sys = cpu(&stats)?;
    let logical_cpus = stats
        .lines()
        .filter(|l| {
            l.strip_prefix("cpu")
                .is_some_and(|s| s.as_bytes().first().is_some_and(u8::is_ascii_digit))
        })
        .count();
    // Host utilization uses all per-CPU rows of /proc/stat. The process
    // affinity or cgroup quota used by available_parallelism is a different base.
    if logical_cpus > 0 {
        host.cores = logical_cpus;
    }
    let mem = fs::read_to_string("/proc/meminfo")?;
    host.total = kb(&mem, "MemTotal:");
    ensure!(host.total > 0, "/proc/meminfo: total unavailable");
    let ram = entry(&mem, "MemAvailable:").map(|v| host.total.saturating_sub(v * 1024));
    let swap_total = kb(&mem, "SwapTotal:");
    let net = netdev(&read("/proc/net/dev"));
    if !net.contains_key(&host.interface) {
        host.interface = default_iface()
    }
    let (rx, tx) = net
        .get(&host.interface)
        .map(|&(r, t)| (Some(r), Some(t)))
        .unwrap_or_default();
    let (rd, wr) = disks(&read("/proc/diskstats"), devices);
    let (total, used, free, inodes_free) = if isolated {
        (0, 0, 0, 0)
    } else {
        space(Path::new("/"))?
    };
    host.capacity = total;
    let mut load = [0.; 3];
    for (val, s) in load
        .iter_mut()
        .zip(read("/proc/loadavg").split_ascii_whitespace())
    {
        *val = s.parse().unwrap_or_default();
    }
    let psi = read("/proc/pressure/io")
        .split_ascii_whitespace()
        .find_map(|s| s.strip_prefix("avg10=")?.parse().ok());
    let status = read("/proc/self/status");
    let proc_ticks = read("/proc/self/stat").rsplit_once(')').and_then(|(_, s)| {
        let mut fields = s.split_ascii_whitespace().skip(11);
        fields
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_add(fields.next()?.parse().ok()?)
    });
    let groups = targets
        .iter()
        .filter_map(|target| Some((target.id.clone(), group(&target.path)?)))
        .collect();
    let snapshot = Snapshot {
        ts: now(),
        logical_cpus,
        uptime: read("/proc/uptime")
            .split('.')
            .next()
            .map(num)
            .unwrap_or_default(),
        swap: swap_total.saturating_sub(kb(&mem, "SwapFree:")),
        swap_total,
        load,
        psi,
        free,
        inodes_free,
        rss: kb(&status, "VmRSS:"),
        peak: kb(&status, "VmHWM:"),
        usage: Usage {
            disk: Some(used),
            ram,
            ..Default::default()
        },
        host: host.clone(),
        ..Default::default()
    };
    Ok(Raw {
        stamp: Instant::now(),
        host,
        sys,
        usage: Counters {
            ram,
            rx,
            tx,
            rd,
            wr,
            ..Default::default()
        },
        proc_ticks,
        net,
        recorded: targets
            .iter()
            .filter(|t| t.record)
            .map(|t| t.id.clone())
            .collect(),
        groups,
        snapshot,
    })
}
fn delta(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    a?.checked_sub(b?)
}
fn rate(bytes: Option<u64>, elapsed: f64) -> Option<u64> {
    (elapsed > 0.)
        .then(|| bytes.map(|v| (v as f64 / elapsed).round() as u64))
        .flatten()
}
fn diff(a: Counters, b: Counters, elapsed: f64) -> Usage {
    let prev = if a.inode == b.inode {
        b
    } else {
        Counters::default()
    };
    Usage {
        ram: a.ram,
        cpu: delta(a.cpu, prev.cpu).map(|v| v as f64 / 10000. / elapsed),
        rx: rate(delta(a.rx, prev.rx), elapsed),
        tx: rate(delta(a.tx, prev.tx), elapsed),
        rd: rate(delta(a.rd, prev.rd), elapsed),
        wr: rate(delta(a.wr, prev.wr), elapsed),
        disk: None,
    }
}
impl Raw {
    fn compare(&self, prev: Option<&Self>) -> Snapshot {
        let mut s = self.snapshot.clone();
        let elapsed = prev.map_or(1., |p| {
            self.stamp.duration_since(p.stamp).as_secs_f64().max(0.001)
        });
        if let Some(p) = prev {
            let time = self.sys.total.saturating_sub(p.sys.total);
            let mut u = diff(self.usage, p.usage, elapsed);
            if self.host.interface != p.host.interface {
                u.rx = None;
                u.tx = None
            }
            u.cpu = cpu_ratio(self.sys.idle, p.sys.idle, time).map(|v| 100. - v);
            u.disk = s.usage.disk;
            s.usage = u;
            s.steal = cpu_ratio(self.sys.steal, p.sys.steal, time);
            s.iowait = cpu_ratio(self.sys.wait, p.sys.wait, time);
            // SAFETY: sysconf has no pointer arguments.
            let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
            s.interval = Some(elapsed);
            s.overhead = self
                .proc_ticks
                .zip(p.proc_ticks)
                .and_then(|(a, b)| a.checked_sub(b))
                .map(|v| v as f64 * 100. / (elapsed * ticks));
        }
        for (id, a) in &self.groups {
            let b = prev
                .and_then(|p| p.groups.get(id))
                .copied()
                .unwrap_or_default();
            s.services.insert(id.clone(), diff(*a, b, elapsed));
        }
        s
    }
}

#[derive(Default, Debug)]
struct Average {
    sum: f64,
    seconds: f64,
    max: Option<f64>,
}
impl Average {
    fn add(&mut self, v: Option<f64>, seconds: f64) {
        if let Some(n) = v {
            self.sum += n * seconds;
            self.seconds += seconds;
            self.max = Some(self.max.map_or(n, |m| n.max(m)))
        }
    }
    fn mean(&self) -> Option<f64> {
        (self.seconds > 0.).then(|| self.sum / self.seconds)
    }
    fn count(&self) -> Option<i64> {
        (self.seconds > 0.).then_some(self.sum.round() as i64)
    }
}
#[derive(Default)]
struct Bucket {
    cpu: Average,
    ram: Average,
    disk: Average,
    rx: Average,
    tx: Average,
    rd: Average,
    wr: Average,
    duration: f64,
}
impl Bucket {
    // The stored elapsed column covers the whole bucket. If the cgroup
    // counter reset mid-minute, a mean over fewer seconds would be compared
    // to the full host window. Keep other independent measurements intact.
    fn comparable_cpu(&self) -> Option<f64> {
        if self.cpu.seconds == self.duration {
            self.cpu.mean()
        } else {
            None
        }
    }
    fn push(&mut self, u: &Usage, seconds: f64) {
        self.duration += seconds;
        self.cpu.add(u.cpu, seconds);
        self.ram.add(u.ram.map(|n| n as f64), seconds);
        self.disk.add(u.disk.map(|n| n as f64), seconds);
        self.rx.add(u.rx.map(|n| n as f64), seconds);
        self.tx.add(u.tx.map(|n| n as f64), seconds);
        self.rd.add(u.rd.map(|n| n as f64), seconds);
        self.wr.add(u.wr.map(|n| n as f64), seconds);
    }
}
#[derive(Default)]
struct Batch {
    ts: i64,
    values: BTreeMap<String, Bucket>,
    traffic: BTreeMap<String, (u64, u64)>,
}
impl Batch {
    fn add(&mut self, s: &Snapshot, raw: &Raw, prev: Option<&Raw>) {
        let Some(prev) = prev else { return };
        let secs = raw.stamp.duration_since(prev.stamp).as_secs_f64();
        if secs < 0.01 || secs > 35. {
            return;
        }
        self.values
            .entry("host".into())
            .or_default()
            .push(&s.usage, secs);
        for (id, u) in &s.services {
            if raw.recorded.contains(id) {
                self.values.entry(id.clone()).or_default().push(u, secs)
            }
        }
        for (name, (rx, tx)) in &raw.net {
            if let Some((r, t)) = prev.net.get(name) {
                let item = self.traffic.entry(name.clone()).or_default();
                let receive = rx.saturating_sub(*r);
                let send = tx.saturating_sub(*t);
                item.0 += receive;
                item.1 += send;
                let sample = self.values.entry(format!("nic:{name}")).or_default();
                sample.rx.sum += receive as f64;
                sample.rx.seconds += secs;
                sample.tx.sum += send as f64;
                sample.tx.seconds += secs;
                sample.duration += secs;
            }
        }
    }
    async fn save_all(
        db: &Store,
        batches: Vec<impl std::borrow::Borrow<Self> + Send + 'static>,
    ) -> Result<()> {
        db.run(move|c|{
            let tx=c.transaction()?;
            for item in batches{
                let batch=item.borrow();
                let ts=batch.ts;
                let points=batch.values.iter().map(|(key,b)|(
                    key,b.comparable_cpu(),b.ram.mean().map(|n|n as i64),b.disk.mean().map(|n|n as i64),
                    b.rx.count(),b.tx.count(),b.rd.count(),b.wr.count(),b.cpu.max,b.ram.max.map(|n|n as i64),b.duration
                ));
                let traffic=&batch.traffic;
                let mut stmt=tx.prepare_cached("INSERT INTO samples VALUES(60,?,?,?,?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(resolution,ts,series) DO UPDATE SET
                 cpu=(cpu*elapsed+excluded.cpu*excluded.elapsed)/(elapsed+excluded.elapsed),
                 ram=coalesce(round((ram*elapsed+excluded.ram*excluded.elapsed)/(elapsed+excluded.elapsed)),excluded.ram,ram),
                 disk=coalesce(round((disk*elapsed+excluded.disk*excluded.elapsed)/(elapsed+excluded.elapsed)),excluded.disk,disk),
                 rx=coalesce(rx+excluded.rx,excluded.rx,rx), tx=coalesce(tx+excluded.tx,excluded.tx,tx),
                 rd=coalesce(rd+excluded.rd,excluded.rd,rd), wr=coalesce(wr+excluded.wr,excluded.wr,wr),
                 cpu_max=coalesce(max(cpu_max,excluded.cpu_max),excluded.cpu_max,cpu_max),
                 ram_max=coalesce(max(ram_max,excluded.ram_max),excluded.ram_max,ram_max),
                 elapsed=elapsed+excluded.elapsed")?;
                for (id,cpu,ram,disk,rx,send,read,write,max_cpu,max_ram,duration) in points{
                    stmt.execute(params![ts,id,cpu,ram,disk,rx,send,read,write,max_cpu,max_ram,duration])?;
                }
                let mut net=tx.prepare_cached("INSERT INTO daily VALUES(?1,?2,?3,?4)
                    ON CONFLICT(day,iface) DO UPDATE SET received=received+excluded.received,sent=sent+excluded.sent")?;
                for (iface,(received,sent)) in traffic{net.execute(params![ts/86400*86400,iface,i64::try_from(*received)?,i64::try_from(*sent)?])?;}
            }
            tx.commit()?;Ok(())
        }).await
    }
}
// Revisit the last aggregated hour for delayed flushes and include every
// still-unaggregated minute, even after the sampler was offline for days.
async fn compact(db: &Store, ts: i64) -> Result<bool> {
    let end = ts / 3600 * 3600;
    db.run(move |c| {
        let tx = c.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO samples
             SELECT 3600,ts/3600*3600,series,
               CASE WHEN count(cpu)=count(*) THEN sum(cpu*elapsed)/sum(elapsed) END,
               cast(round(sum(ram*elapsed)/sum(elapsed) FILTER (WHERE ram IS NOT NULL)) as integer),
               cast(round(sum(disk*elapsed)/sum(elapsed) FILTER (WHERE disk IS NOT NULL)) as integer),
               sum(rx),sum(tx),sum(rd),sum(wr),max(cpu_max),max(ram_max),sum(elapsed)
             FROM samples WHERE resolution=60 AND ts>=coalesce(
               (SELECT max(ts) FROM samples WHERE resolution=3600 AND ts<?1),0)
               AND ts<?1 GROUP BY ts/3600,series",
            [end],
        )?;
        tx.execute("DELETE FROM daily WHERE day<?1", [ts - 400 * 86400])?;
        tx.execute("DELETE FROM operations WHERE ts<?1", [ts - 7 * 86400])?;
        tx.commit()?;
        Ok(())
    }).await?;

    // Each batch releases the shared SQLite connection. Bound the work on a
    // busy host, continuing next minute instead of waiting a whole hour.
    let mut more = false;
    for (step, days) in [(60, 7), (3600, 90)] {
        for batch in 0..4 {
            let removed = db.run(move |c| {
                Ok(c.execute(
                    "DELETE FROM samples WHERE (resolution,ts,series) IN
                       (SELECT resolution,ts,series FROM samples WHERE resolution=?1 AND ts<?2 LIMIT 4096)",
                    params![step, ts - days * 86400],
                )?)
            }).await?;
            if removed < 4096 {
                break;
            }
            more |= batch == 3;
        }
    }
    Ok(more)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Point {
    pub ts: i64,
    pub step: i64,
    #[serde(flatten)]
    pub usage: Usage,
    pub cpu_max: Option<f64>,
    pub ram_max: Option<u64>,
}

pub type Feed = (watch::Receiver<Arc<Snapshot>>, Option<watch::Receiver<()>>);

// A live CPU point is addressed by its whole-second timestamp. Reopening a
// stream must not put a different measurement behind the same selected point.
fn collector_wake_delay(age: Duration) -> Duration {
    Duration::from_secs(1)
        .saturating_sub(age)
        .max(Duration::from_millis(350))
}

#[path = "history_cache.rs"]
mod history_cache;
#[path = "cpu_interval.rs"]
mod intervals;

#[derive(Clone)]
pub struct Metrics {
    cache: history_cache::Cache,
    pub(crate) executor: crate::broker::Client,
    pub latest: watch::Sender<Arc<Snapshot>>,
    pub wake: Arc<Notify>,
    pub targets: Arc<RwLock<Vec<Target>>>,
    live_services: watch::Sender<()>,
    pub inventory_version: Arc<AtomicU64>,
    pub discovery: Arc<RwLock<Option<Value>>>,
    windows: Arc<RwLock<VecDeque<intervals::Window>>>,
    recent: Arc<RwLock<VecDeque<Point>>>,
    pending: Arc<RwLock<Vec<Arc<Batch>>>>,
    db: Store,
}
impl Metrics {
    pub fn new(db: Store) -> Self {
        Self {
            cache: Default::default(),
            executor: Default::default(),
            latest: watch::channel(Arc::new(Snapshot::default())).0,
            wake: Default::default(),
            targets: Default::default(),
            live_services: watch::channel(()).0,
            inventory_version: Default::default(),
            discovery: Default::default(),
            windows: Default::default(),
            recent: Default::default(),
            pending: Default::default(),
            db,
        }
    }
    pub fn subscribe(&self, services: bool) -> Feed {
        let rx = self.latest.subscribe();
        let interest = services.then(|| self.live_services.subscribe());
        if self.latest.receiver_count() == 1
            || (services && self.live_services.receiver_count() == 1)
        {
            self.wake.notify_one()
        }
        (rx, interest)
    }
    async fn flush(&self) -> Result<()> {
        let mut pending = self.pending.write().await;
        Batch::save_all(&self.db, pending.clone()).await?;
        pending.clear();
        Ok(())
    }
    pub async fn run(self, mut stop: watch::Receiver<bool>) {
        let isolated = Path::new("/.dockerenv").is_file()
            || std::env::current_exe().is_ok_and(|p| p == Path::new("/arivo"));
        let (tx, space_rx) = watch::channel((None, None));
        if self.executor.enabled() {
            let executor = self.executor.clone();
            let wake = self.wake.clone();
            let mut shutdown = stop.clone();
            tokio::spawn(async move {
                loop {
                    let report = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        executor.run(crate::broker::Task::HostSpace),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok);
                    let privileges = report.as_ref().and_then(|v| v.get("privileges")).cloned();
                    let space = report.and_then(|v| serde_json::from_value::<HostSpace>(v).ok());
                    if tx.send((space, privileges)).is_err() {
                        break;
                    }
                    wake.notify_one();
                    tokio::select! {
                        _=shutdown.changed()=>break,
                        _=tokio::time::sleep(std::time::Duration::from_secs(30))=>{}
                    }
                }
            });
        }
        let mut host = info();
        let quota = intervals::quota();
        let mut devices = system_disks();
        let mut batch = Batch {
            ts: now() / 60 * 60,
            ..Default::default()
        };
        let mut previous: Option<Raw> = None;
        let mut last_hour = 0;
        let mut retry_compact = false;
        let mut first = true;
        loop {
            let show_all = self.live_services.receiver_count() > 0;
            let targets = self
                .targets
                .read()
                .await
                .iter()
                .filter(|t| show_all || t.record)
                .cloned()
                .collect::<Vec<_>>();
            let h = host.clone();
            let d = devices.clone();
            match tokio::task::spawn_blocking(move || collect(h, &d, &targets, isolated)).await {
                Ok(Ok(raw)) => {
                    let mut s = raw.compare(previous.as_ref());
                    let (storage, privileges) = space_rx.borrow().clone();
                    s.host_storage(storage, isolated);
                    s.privileges = privileges;
                    s.cpu_limit = quota;
                    {
                        let older = self.latest.borrow();
                        s.capacity_since = older.capacity_since;
                        if older.ts > 0 && older.logical_cpus != s.logical_cpus {
                            s.capacity_since = s.ts;
                            s.usage.cpu = None;
                        }
                    }
                    s.discovery = self.discovery.read().await.clone();
                    s.inventory_version = self.inventory_version.load(Ordering::Acquire);
                    host = raw.host.clone();
                    let minute = s.ts / 60 * 60;
                    if batch.ts != minute {
                        if !batch.values.is_empty() {
                            let mut queued = self.pending.write().await;
                            // A permanently unavailable disk cannot grow the buffer indefinitely.
                            if queued.len() >= 10 {
                                queued.remove(0);
                            }
                            queued.push(Arc::new(batch));
                        }
                        batch = Batch {
                            ts: minute,
                            ..Default::default()
                        };
                        let interval = self
                            .db
                            .load::<u32>("flush")
                            .await
                            .unwrap_or_default()
                            .unwrap_or(1)
                            .clamp(1, 5);
                        let waiting = self.pending.read().await.len();
                        if waiting > 0
                            && (waiting >= interval as usize || last_hour != minute / 3600)
                            && let Err(e) = self.flush().await
                        {
                            eprintln!("metrics flush: {e}");
                            let _ = self
                                .db
                                .record_text(
                                    "error",
                                    None,
                                    crate::language::Msg("server.storage.history"),
                                )
                                .await;
                        }
                        if last_hour != minute / 3600 || retry_compact {
                            retry_compact = compact(&self.db, minute).await.unwrap_or_else(|e| {
                                eprintln!("metrics retention: {e}");
                                true
                            });
                        }
                        if last_hour != minute / 3600 {
                            last_hour = minute / 3600;
                            host.interface = default_iface();
                            devices = system_disks();
                        }
                    }
                    batch.add(&s, &raw, previous.as_ref());
                    {
                        let mut windows = self.windows.write().await;
                        while windows.len() >= 120 {
                            windows.pop_front();
                        }
                        windows.push_back(intervals::Window::from_sample(&s, &raw.recorded));
                    }
                    previous = Some(raw);
                    {
                        let mut q = self.recent.write().await;
                        while q.len() >= 1801 || q.front().is_some_and(|p| p.ts <= s.ts - 3600) {
                            q.pop_front();
                        }
                        q.push_back(Point {
                            ts: s.ts,
                            step: s.interval.unwrap_or(10.).round().clamp(1., 35.) as i64,
                            usage: s.usage.clone(),
                            cpu_max: s.usage.cpu,
                            ram_max: s.usage.ram,
                        });
                    }
                    self.latest.send_replace(Arc::new(s));
                }
                Ok(Err(e)) => eprintln!("metrics: {e}"),
                Err(e) => eprintln!("metrics task: {e}"),
            }
            let secs = if first {
                1
            } else if self.latest.receiver_count() > 0 {
                2
            } else {
                10
            };
            first = false;
            let wake = async {
                self.wake.notified().await;
                let age = previous
                    .as_ref()
                    .map_or(Duration::MAX, |raw| raw.stamp.elapsed());
                tokio::time::sleep(collector_wake_delay(age)).await;
            };
            tokio::select! {
                _=stop.changed()=>break,
                _=tokio::time::sleep(Duration::from_secs(secs))=>{},
                _=wake=>{},
            }
        }
        self.pending.write().await.push(Arc::new(batch));
        if let Err(e) = self.flush().await {
            eprintln!("last flush: {e}")
        }
    }
    pub async fn history(&self, id: &str, range: i64) -> Result<Vec<Point>> {
        self.history_at(id, range, now()).await
    }
    async fn history_at(&self, id: &str, range: i64, at: i64) -> Result<Vec<Point>> {
        ensure!(
            (60..=90 * 86400).contains(&range) && !id.is_empty() && id.len() <= 150,
            crate::language::Msg("server.ops.range")
        );
        let start = at - range;
        let live = if id == "host" && range <= 3600 {
            self.recent
                .read()
                .await
                .iter()
                .filter(|x| x.ts >= start)
                .cloned()
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let end = live.first().map_or(at + 1, |p| p.ts / 60 * 60);
        let id = id.to_string();
        let (step, bucket) = if range > 604800 {
            (3600, 3600)
        } else if range > 86400 {
            (60, 600)
        } else {
            (60, 60)
        };
        // Keep the read lock until SQLite returns: a concurrent flush must
        // never cause a missing minute or count the same completed batch twice.
        let queued = self.pending.read().await;
        let pending = queued
            .iter()
            .filter(|b| step == 60 && b.ts >= start && b.ts < end)
            .filter_map(|b| {
                b.values.get(&id).map(|v| {
                    json!([
                        b.ts,
                        v.comparable_cpu(),
                        v.ram.mean().map(|n| n as i64),
                        v.disk.mean().map(|n| n as i64),
                        v.rx.count(),
                        v.tx.count(),
                        v.rd.count(),
                        v.wr.count(),
                        v.cpu.max,
                        v.ram.max.map(|n| n as i64),
                        v.duration
                    ])
                })
            })
            .collect::<Vec<_>>();
        let mut history=self.db.run(move|c|{
            let mut s=c.prepare_cached("WITH measured AS (
              SELECT ts,cpu,ram,disk,rx,tx,rd,wr,cpu_max,ram_max,elapsed FROM samples
                WHERE series=?2 AND resolution=?3 AND ts>=?4 AND ts<?5
              UNION ALL
              SELECT value->>0,value->>1,value->>2,value->>3,value->>4,value->>5,value->>6,value->>7,
                     value->>8,value->>9,value->>10 FROM json_each(?6)
            )
            SELECT (ts/?1)*?1,
                sum(cpu*elapsed)/sum(elapsed) FILTER (WHERE cpu IS NOT NULL),
                sum(ram*elapsed)/sum(elapsed) FILTER (WHERE ram IS NOT NULL),
                sum(disk*elapsed)/sum(elapsed) FILTER (WHERE disk IS NOT NULL),
                sum(rx)/sum(elapsed),sum(tx)/sum(elapsed),sum(rd)/sum(elapsed),sum(wr)/sum(elapsed),
                max(cpu_max),max(ram_max) FROM measured
                GROUP BY (ts/?1) ORDER BY 1 LIMIT 2160")?;
            let points=s.query_map(params![bucket,id,step,start,end,serde_json::to_string(&pending)?],|r|{
                let integer=|i:usize|r.get::<_,Option<f64>>(i).map(|v|v.map(|n|n.round() as u64));
                Ok(Point {
                    ts:r.get(0)?,
                    step: bucket,
                    usage: Usage {
                        cpu: r.get(1)?, ram: integer(2)?, disk:integer(3)?,
                        rx: integer(4)?, tx:integer(5)?, rd:integer(6)?, wr:integer(7)?
                    },
                    cpu_max:r.get(8)?,
                    ram_max:integer(9)?
                })
            })?;
            Ok(points.collect::<rusqlite::Result<Vec<_>>>()?)
        }).await?;
        drop(queued);
        history.extend(live);
        Ok(history)
    }

    pub async fn traffic_report(&self, iface: String, period: &str) -> Result<Value> {
        let utc = time::OffsetDateTime::now_utc();
        let now = utc.unix_timestamp();
        let month = (now / 86400 - i64::from(utc.day()) + 1) * 86400;
        let (since, window, step) = match period {
            "hour" => (now - 3600, 300, 60),
            "day" => (now - 86400, 3600, 60),
            "week" => (now - 7 * 86400, 21600, 60),
            "month" => (month, 86400, 3600),
            _ => anyhow::bail!(crate::language::Msg("server.ops.traffic")),
        };
        let report = self.traffic(iface.clone(), i64::from(utc.day())).await?;
        let rows = report["data"].as_array().unwrap().clone();
        let received: u64 = rows.iter().filter_map(|v| v["rx"].as_u64()).sum();
        let sent: u64 = rows.iter().filter_map(|v| v["tx"].as_u64()).sum();
        let key = format!("nic:{iface}");
        // Hourly samples outlive the current month. Append only minutes which
        // have not yet been compacted, so no bytes or seconds are counted twice.
        let query = "WITH measured AS (
            SELECT ts,rx,tx,elapsed FROM samples
              WHERE series=?3 AND resolution=?4 AND ts>=?2
            UNION ALL
            SELECT ts,rx,tx,elapsed FROM samples
              WHERE ?4=3600 AND series=?3 AND resolution=60 AND ts>=?2
                AND ts>=coalesce((SELECT max(ts)+3600 FROM samples
                  WHERE series=?3 AND resolution=3600),?2)
          )
          SELECT (ts/?1)*?1,sum(rx),sum(tx),
                 CASE WHEN min(elapsed)>0 THEN sum(elapsed) END
          FROM measured GROUP BY ts/?1 ORDER BY 1";
        let mut points = self
            .db
            .run(move |c| {
                let mut s = c.prepare_cached(query)?;
                let samples = s.query_map(params![window, since, key, step], |r| {
                    Ok(json!({
                        "ts": r.get::<_,i64>(0)?,
                        "rx": r.get::<_,i64>(1)?,
                        "tx": r.get::<_,i64>(2)?,
                        "seconds": r.get::<_,Option<f64>>(3)?
                    }))
                })?;
                Ok(samples.collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await?;
        // Legacy daily totals can predate interface samples. In that case
        // preserve the recorded totals and label the whole report as calendar time.
        if period == "month"
            && (points.len() != rows.len()
                || points
                    .iter()
                    .zip(&rows)
                    .any(|(p, d)| ["ts", "rx", "tx"].iter().any(|k| p[*k] != d[*k])))
        {
            points = rows;
        }
        let amount = points
            .iter()
            .map(|p| p["rx"].as_u64().unwrap_or(0) + p["tx"].as_u64().unwrap_or(0))
            .sum::<u64>();
        let measured = points
            .iter()
            .all(|p| p["seconds"].as_f64().is_some_and(|s| s > 0.));
        let mut duration = 0.;
        for p in &mut points {
            let at = p["ts"].as_i64().unwrap_or(now);
            let span = ((at + window).min(now) - at.max(since)).max(1) as f64;
            if measured {
                let seconds = p["seconds"].as_f64().unwrap_or_default();
                duration += seconds;
                p["coverage"] = json!((seconds / span).min(1.));
            } else {
                p["seconds"] = json!(span);
            }
        }
        if !measured {
            let start = points
                .first()
                .and_then(|p| p["ts"].as_i64())
                .unwrap_or(since);
            let last = points.last().and_then(|p| p["ts"].as_i64()).unwrap_or(now);
            duration = ((last + window).min(now) - start.max(since)).max(1) as f64;
        }
        let speed = if duration > 0. {
            amount as f64 / duration
        } else {
            0.
        };
        let coverage = measured.then(|| (duration / (now - since).max(1) as f64).min(1.));
        let by_app=self.db.run(move|c|{
            let mut query=c.prepare("SELECT series,sum(rx),sum(tx) FROM samples WHERE ((resolution=?1 AND ts>=?2) OR
                (?1=3600 AND resolution=60 AND ts>=?3)) AND (series LIKE 'docker:%' OR series LIKE 'systemd:%')
                AND rx IS NOT NULL GROUP BY series")?;
            let result=query.query_map(params![step,since,now/3600*3600],|r|Ok((r.get::<_,String>(0)?,json!({
                "rx":r.get::<_,i64>(1)?,"tx":r.get::<_,i64>(2)?
            }))))?;
            Ok(result.collect::<rusqlite::Result<BTreeMap<_,_>>>()?)
        }).await?;
        Ok(
            json!({"iface":iface,"interfaces":report["interfaces"],"points":points,"window":window,
            "since":since,"speed":speed,"coverage":coverage,
            "month_rx":received,"month_tx":sent,"by_app":by_app}),
        )
    }

    pub async fn traffic(&self, iface: String, days: i64) -> Result<Value> {
        ensure!(
            (1..=400).contains(&days),
            crate::language::Msg("server.ops.period")
        );
        let since = (now() / 86400 - days + 1) * 86400;
        let interfaces: Vec<_> = netdev(&read("/proc/net/dev")).into_keys().collect();
        self.db.run(move|c|{
            let mut q=c.prepare("SELECT day,received,sent FROM daily WHERE iface=? AND day>=? ORDER BY day")?;
            let data=q.query_map(params![iface,since],|r|Ok(json!({"ts":r.get::<_,i64>(0)?,"rx":r.get::<_,i64>(1)?,"tx":r.get::<_,i64>(2)?})))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(json!({"iface":iface,"interfaces":interfaces,"data":data}))
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_wakes_respect_sample_resolution_and_idle_wakes_keep_their_delay() {
        for (age, delay) in [
            (0, 1000),
            (350, 650),
            (649, 351),
            (650, 350),
            (1000, 350),
            (10_000, 350),
        ] {
            assert_eq!(
                collector_wake_delay(Duration::from_millis(age)),
                Duration::from_millis(delay)
            );
        }
        assert_eq!(
            collector_wake_delay(Duration::MAX),
            Duration::from_millis(350)
        );
    }

    #[tokio::test]
    async fn rapid_resubscription_preserves_the_selected_cpu_window() -> Result<()> {
        use tokio::time::timeout;

        let metrics = Metrics::new(Store::open(Path::new(":memory:"))?);
        let (stop, shutdown) = watch::channel(false);
        let (mut feed, _) = metrics.subscribe(false);
        let worker = tokio::spawn(metrics.clone().run(shutdown));
        timeout(Duration::from_secs(10), feed.changed()).await??;
        // The first sample only establishes a baseline. Each new stream wakes the collector.
        drop(feed);
        let (mut feed, _) = metrics.subscribe(false);
        timeout(Duration::from_secs(10), feed.changed()).await??;
        let selected = feed.borrow_and_update().clone();
        drop(feed);
        let (mut feed, _) = metrics.subscribe(false);
        timeout(Duration::from_secs(10), feed.changed()).await??;
        let next = feed.borrow_and_update().clone();
        stop.send(true)?;
        timeout(Duration::from_secs(10), worker).await??;

        assert!(next.ts > selected.ts, "two CPU samples share a timestamp");
        assert!(next.interval.unwrap() >= 1.);
        let picked = metrics
            .interval(&json!({"ts":selected.ts,"step":1,"sample":true}))
            .await?;
        assert_eq!(picked["to"], selected.ts);
        assert_eq!(picked["cpu"], json!(selected.usage.cpu));
        assert_eq!(picked["seconds"], json!(selected.interval));
        assert_eq!(picked["items"], json!([]));
        Ok(())
    }

    #[test]
    fn host_root_is_the_same_in_native_and_container_samples_and_stale_storage_is_unknown()
    -> Result<()> {
        let at = now();
        let mut report: HostSpace = serde_json::from_value(host_space(None)?)?;
        report.ts = at;
        report.root = Partition {
            path: "/".into(),
            capacity: 1_000_000_000,
            used: 930_000_000,
            free: 60_000_000,
            inodes_free: 120,
        };
        report.docker = Some(Partition {
            path: "/docker".into(),
            capacity: 1_000_000_000,
            used: 80_000_000,
            free: 900_000_000,
            inodes_free: 300,
        });
        for isolated in [false, true] {
            let mut snapshot = Snapshot {
                ts: at,
                free: 900_000_000,
                usage: Usage {
                    disk: Some(80_000_000),
                    ..Default::default()
                },
                ..Default::default()
            };
            snapshot.host_storage(Some(report.clone()), isolated);
            assert!(snapshot.free < 100 * 1024 * 1024);
            assert_eq!(snapshot.free, 60_000_000);
            assert_eq!(snapshot.usage.disk, Some(930_000_000));
            assert_eq!(snapshot.inodes_free, 120);
            assert_eq!(
                json!(snapshot)["filesystems"]["docker"]["free"],
                900_000_000
            );
            snapshot.ts += 100;
            snapshot.host_storage(Some(report.clone()), isolated);
            if isolated {
                assert!(snapshot.filesystems.is_none() && snapshot.usage.disk.is_none());
                assert_eq!(snapshot.host.capacity, 0);
            }
        }
        Ok(())
    }
    #[tokio::test]
    async fn pending_minutes_are_visible_before_flush_and_not_duplicated_afterwards() -> Result<()>
    {
        let d = tempfile::tempdir()?;
        let m = Metrics::new(Store::open(&d.path().join("db"))?);
        let minute = now() / 60 * 60;
        for i in (1..=5).rev() {
            let mut batch = Batch {
                ts: minute - i * 60,
                ..Default::default()
            };
            for key in ["host", "docker:app"] {
                batch.values.entry(key.to_string()).or_default().push(
                    &Usage {
                        cpu: Some(i as f64),
                        ram: Some(1024),
                        rx: Some(300),
                        ..Default::default()
                    },
                    60.,
                );
            }
            if i == 5 {
                Batch::save_all(&m.db, vec![batch]).await?;
            } else {
                m.pending.write().await.push(Arc::new(batch));
            }
        }
        let before = m.history("docker:app", 3600).await?;
        let long = m.history("host", 604800).await?;
        assert_eq!(before.len(), 5);
        assert!(before.windows(2).all(|p| p[1].ts - p[0].ts == 60));
        assert!(
            before
                .iter()
                .all(|p| p.usage.rx == Some(300) && p.usage.tx.is_none())
        );
        assert!(m.history("docker:other", 3600).await?.is_empty());
        assert_eq!(m.history("host", 21600).await?.len(), 5);
        assert!(long.iter().all(|p| p.step == 600));
        m.recent.write().await.push_back(Point {
            ts: minute + 1,
            step: 10,
            usage: Usage::default(),
            cpu_max: None,
            ram_max: None,
        });
        assert_eq!(m.history("host", 3600).await?.len(), 6);
        m.flush().await?;
        assert_eq!(json!(m.history("docker:app", 3600).await?), json!(before));
        assert_eq!(json!(m.history("host", 604800).await?), json!(long));
        Ok(())
    }
    #[tokio::test]
    async fn failed_flush_retains_completed_measurements_for_retry() -> Result<()> {
        let d = tempfile::tempdir()?;
        let m = Metrics::new(Store::open(&d.path().join("db"))?);
        let mut b = Batch {
            ts: now() / 60 * 60 - 60,
            ..Default::default()
        };
        b.values.entry("host".into()).or_default().push(
            &Usage {
                cpu: Some(10.),
                ..Default::default()
            },
            5.,
        );
        m.pending.write().await.push(Arc::new(b));
        m.db.run(|c| {
            c.execute_batch("PRAGMA query_only=ON")?;
            Ok(())
        })
        .await?;
        assert!(m.flush().await.is_err());
        assert_eq!(m.history("host", 3600).await?[0].usage.cpu, Some(10.));
        m.db.run(|c| {
            c.execute_batch("PRAGMA query_only=OFF")?;
            Ok(())
        })
        .await?;
        m.flush().await?;
        assert!(m.pending.read().await.is_empty());
        assert_eq!(m.history("host", 3600).await?.len(), 1);
        Ok(())
    }
    #[tokio::test]
    async fn restart_in_same_minute_merges_weighted_values_and_missing_counters() -> Result<()> {
        let d = tempfile::tempdir()?;
        let source = d.path().join("split.db");
        let ts = now() / 60 * 60 - 60;
        for (cpu, sec, rate) in [(12., 40., Some(3)), (24., 20., None)] {
            let db = Store::open(&source)?;
            let mut minute = Batch {
                ts,
                ..Default::default()
            };
            minute.values.entry("host".into()).or_default().push(
                &Usage {
                    cpu: Some(cpu),
                    rx: rate,
                    ..Default::default()
                },
                sec,
            );
            Batch::save_all(&db, vec![minute]).await?;
        }
        let m = Metrics::new(Store::open(&source)?);
        let points = m.history("host", 600).await?;
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].usage.cpu, Some(16.));
        assert_eq!(points[0].cpu_max, Some(24.));
        assert_eq!(points[0].usage.rx, Some(2));
        assert_eq!(points[0].usage.tx, None);
        assert_eq!(points[0].ram_max, None);
        Ok(())
    }
    #[tokio::test]
    async fn traffic_uses_observed_seconds_including_measured_idle_time() -> Result<()> {
        let d = tempfile::tempdir()?;
        let m = Metrics::new(Store::open(&d.path().join("traffic.db"))?);
        let start = now() / 300 * 300 - 300;
        m.db.run(move |c| {
            c.execute(
                "INSERT INTO samples(resolution,ts,series,rx,tx,elapsed)
                       VALUES(60,?1,'nic:test',60000000,0,60)",
                [start],
            )?;
            Ok(())
        })
        .await?;
        let report = m.traffic_report("test".into(), "hour").await?;
        let point = &report["points"][0];
        assert_eq!(point["seconds"], 60.);
        assert_eq!(point["rx"], 60_000_000);
        assert_eq!(point["coverage"], 0.2);
        assert_eq!(report["speed"], 1_000_000.);
        assert_eq!(report["coverage"], 60. / 3600.);
        m.db.run(move |c| {
            c.execute(
                "INSERT INTO samples(resolution,ts,series,rx,tx,elapsed)
                       VALUES(60,?1,'nic:test',0,0,30),(60,?2,'nic:test',0,30000000,60)",
                params![start + 60, start - 600],
            )?;
            Ok(())
        })
        .await?;
        for period in ["hour", "day", "week"] {
            let report = m.traffic_report("test".into(), period).await?;
            assert_eq!(report["speed"], 600_000.);
            assert_eq!(
                report["points"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| p["seconds"].as_f64().unwrap())
                    .sum::<f64>(),
                150.
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn monthly_traffic_counts_each_sample_once_and_labels_legacy_totals() -> Result<()> {
        let d = tempfile::tempdir()?;
        let m = Metrics::new(Store::open(&d.path().join("monthly.db"))?);
        let day = now() / 86400 * 86400;
        m.db.run(move |c| {
            c.execute(
                "INSERT INTO daily VALUES(?1,'archived',400,200),(?1,'recent',400,200),
                       (?1,'legacy',400,200),(?1,'zero',400,200)",
                [day],
            )?;
            c.execute(
                "INSERT INTO samples(resolution,ts,series,rx,tx,elapsed) VALUES
                       (60,?1,'nic:archived',400,200,30),(3600,?1,'nic:archived',400,200,30),
                       (60,?1,'nic:recent',400,200,30),(60,?1,'nic:legacy',50,10,30),
                       (60,?1,'nic:zero',400,200,0)",
                [day],
            )?;
            Ok(())
        })
        .await?;
        for iface in ["archived", "recent", "legacy", "zero"] {
            let report = m.traffic_report(iface.into(), "month").await?;
            let point = &report["points"][0];
            assert_eq!(report["month_rx"], 400);
            assert_eq!(report["month_tx"], 200);
            assert_eq!(point["rx"], 400);
            assert_eq!(point["tx"], 200);
            if matches!(iface, "legacy" | "zero") {
                assert!(report["coverage"].is_null());
                assert!(point["seconds"].as_f64().unwrap() > 0.);
            } else {
                assert_eq!(point["seconds"], 30.);
                assert_eq!(report["speed"], 20.);
                assert!(report["coverage"].is_number());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn delayed_flush_keeps_five_minute_points_and_traffic_on_one_interface() -> Result<()> {
        let d = tempfile::tempdir()?;
        let m = Metrics::new(Store::open(&d.path().join("five.db"))?);
        let mut group = vec![];
        let end = now() / 60 * 60;
        for offset in 1..=5 {
            let mut b = Batch {
                ts: end - 60 * offset,
                ..Default::default()
            };
            b.values.entry("nic:a".into()).or_default().push(
                &Usage {
                    rx: Some(10),
                    tx: Some(4),
                    ..Default::default()
                },
                60.,
            );
            b.traffic.insert("a".into(), (600, 240));
            b.traffic.insert("b".into(), (800, 100));
            group.push(b);
        }
        Batch::save_all(&m.db, group).await?;
        assert_eq!(m.history("nic:a", 3600).await?.len(), 5);
        let report = m.traffic_report("a".into(), "day").await?;
        let rows = report["points"].as_array().unwrap();
        assert_eq!(
            rows.iter().map(|r| r["rx"].as_u64().unwrap()).sum::<u64>(),
            3000
        );
        assert_eq!(
            rows.iter().map(|r| r["tx"].as_u64().unwrap()).sum::<u64>(),
            1200
        );
        Ok(())
    }
    #[test]
    fn one_process_tick_delta_has_one_base_and_does_not_invent_zero() {
        // SAFETY: sysconf has no pointer arguments.
        let rate = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
        let start = Instant::now();
        let raw = |elapsed, ticks| Raw {
            stamp: start + std::time::Duration::from_secs(elapsed),
            snapshot: Snapshot {
                logical_cpus: 4,
                ..Default::default()
            },
            host: Host::default(),
            sys: Cpu::default(),
            usage: Counters::default(),
            net: BTreeMap::new(),
            groups: BTreeMap::new(),
            recorded: Default::default(),
            proc_ticks: ticks,
        };
        let before = raw(0, Some(12 * rate));
        for (used, host) in [(0, 0.), (2, 100. / 120.), (60, 25.)] {
            let after = raw(60, Some((12 + used) * rate)).compare(Some(&before));
            assert_eq!(after.interval, Some(60.));
            assert!((after.overhead.unwrap() / after.logical_cpus as f64 - host).abs() < 0.000001);
        }
        assert_eq!(raw(60, None).compare(Some(&before)).overhead, None);
        assert_eq!(raw(60, Some(0)).compare(Some(&before)).overhead, None);
        assert_eq!(raw(60, Some(1)).compare(None).overhead, None);
    }
    #[test]
    fn cpu_idle_and_device_deltas() {
        let a = cpu("cpu  10 2 4 20 3 6 3 2 9 2").unwrap();
        assert_eq!((a.total, a.idle, a.steal), (50, 23, 2));
        assert_eq!(cpu_ratio(5, 1, 8), Some(50.));
        assert_eq!(cpu_ratio(1, 2, 8), None);
        assert_eq!(cpu_ratio(1, 1, 0), None);
        assert_eq!(
            disks(
                " 8 0 sda 1 2 33 4 5 6 77 8\n8 1 sda1 1 2 33 4 5 6 77 8",
                &["sda".into()]
            ),
            (Some(33 * 512), Some(77 * 512))
        );
        let n = netdev("lo: 1 0 0 0 0 0 0 0 2\n  eth0: 345 1 2 3 4 5 6 7 172 9 10");
        assert_eq!(n.len(), 1);
        assert_eq!(n["eth0"], (345, 172));
    }
    #[test]
    fn cgroup_replacement_and_counter_reset_produce_gaps() {
        let a = Counters {
            cpu: Some(2_000_000),
            rx: Some(100),
            inode: 2,
            ..Default::default()
        };
        let mut b = Counters {
            cpu: Some(1_000_000),
            rx: Some(200),
            inode: 2,
            ..Default::default()
        };
        let u = diff(a, b, 2.);
        assert_eq!(u.cpu, Some(50.));
        assert_eq!(u.rx, None);
        b.inode = 3;
        assert_eq!(diff(a, b, 1.).cpu, None);
    }
    #[tokio::test]
    async fn weighted_buckets_and_retention() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("m.db"))?;
        let metrics = Metrics::new(db.clone());
        let mut batch = Batch {
            ts: (now() / 60 - 2) * 60,
            ..Default::default()
        };
        let point = batch.values.entry("host".into()).or_default();
        point.push(
            &Usage {
                cpu: Some(20.),
                ram: Some(10),
                rx: Some(300),
                ..Default::default()
            },
            2.,
        );
        point.push(
            &Usage {
                cpu: Some(0.),
                ram: Some(0),
                rx: Some(100),
                ..Default::default()
            },
            8.,
        );
        batch.traffic.insert("eth0".into(), (1400, 4));
        Batch::save_all(&db, vec![batch]).await?;
        let points = metrics.history("host", 600).await?;
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].usage.cpu, Some(4.));
        assert_eq!(points[0].usage.ram, Some(2));
        assert_eq!(points[0].usage.rx, Some(140));
        assert_eq!(points[0].usage.tx, None);
        assert_eq!(points[0].cpu_max, Some(20.));
        assert_eq!(
            metrics.traffic("eth0".into(), 2).await?["data"][0]["rx"],
            1400
        );
        compact(&db, now() + 8 * 86400).await?;
        assert!(metrics.history("host", 600).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn hourly_cpu_is_weighted_by_elapsed_time() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        let end = now() / 3600 * 3600;
        let mut rows = Vec::new();
        for (ts, cpu, seconds) in [(end - 120, 100., 1.), (end - 60, 0., 59.)] {
            let mut batch = Batch {
                ts,
                ..Default::default()
            };
            batch.values.entry("host".into()).or_default().push(
                &Usage {
                    cpu: Some(cpu),
                    ..Default::default()
                },
                seconds,
            );
            rows.push(batch);
        }
        Batch::save_all(&db, rows).await?;
        compact(&db, end).await?;
        let cpu = db
            .run(|c| {
                Ok(c.query_row(
                    "SELECT cpu FROM samples WHERE resolution=3600 AND series='host'",
                    [],
                    |r| r.get::<_, f64>(0),
                )?)
            })
            .await?;
        assert!(
            (cpu - 100. / 60.).abs() < 1e-6,
            "expected 1.6667, got {cpu}"
        );
        Ok(())
    }
    #[tokio::test]
    async fn backfill_after_downtime_preserves_last_unclosed_hour() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        let end = now() / 3600 * 3600;
        let mut b = Batch {
            ts: end - 3 * 3600 + 60,
            ..Default::default()
        };
        b.values.entry("host".into()).or_default().push(
            &Usage {
                cpu: Some(50.),
                ..Default::default()
            },
            60.,
        );
        Batch::save_all(&db, vec![b]).await?;
        compact(&db, end).await?;
        let m = Metrics::new(db);
        assert_eq!(m.history("host", 7 * 86400).await?.len(), 1);
        assert_eq!(
            m.history("host", 8 * 86400).await?.len(),
            1,
            "same point lost on 8-day view"
        );
        Ok(())
    }
    #[tokio::test]
    async fn retention_keeps_up_and_resumes_large_backlogs() -> Result<()> {
        for series in [60, 100, 300] {
            let d = tempfile::tempdir()?;
            let db = Store::open(&d.path().join("db"))?;
            let end = now() / 3600 * 3600;
            let cutoff = end - 7 * 86400;
            db.run(move |c| {
                c.execute(
                    "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i+1 < ?1*61)
                     INSERT INTO samples (resolution,ts,series,elapsed)
                     SELECT 60,?2+(i/?1)*60,printf('nic:veth%d',i%?1),60 FROM n",
                    params![series,cutoff-3600],
                )?;
                Ok(())
            })
            .await?;
            let more = compact(&db, end).await?;
            assert_eq!(more, series == 300);
            if more {
                assert!(!compact(&db, end).await?);
            }
            let kept = db
                .run(|c| {
                    Ok(c.query_row(
                        "SELECT count(*),min(ts) FROM samples WHERE resolution=60",
                        [],
                        |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i64>(1)?)),
                    )?)
                })
                .await?;
            assert_eq!(kept, (series, cutoff));
        }
        Ok(())
    }
}
