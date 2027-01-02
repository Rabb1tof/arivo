use crate::{
    broker::{self, Task},
    language::{Msg, Text},
    metrics::Target,
    node::Node,
    util::text,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, Notify, RwLock};
use tokio::time::Instant;

const RECONCILE: Duration = Duration::from_secs(120);
const COALESCE: Duration = Duration::from_millis(750);
const MAX_UNITS: usize = 2048;
const MAX_CONTAINERS: usize = 1024;
// Include connect, write and reply in the budget for each read. Allow
// three seconds for IPC on top of list-units/files/show (10 + 12 + 8)
// and Docker's ps, info, container and volume batches (8 + 4 + 4*6 + 4*4).
const SYSTEM_READ: Duration = Duration::from_secs(33);
const DOCKER_READ: Duration = Duration::from_secs(55);
const EVENTS_READ: Duration = Duration::from_secs(7);
const ROUTE_LOOKUP: Duration = Duration::from_secs(7);
const ROUTE_RECONCILE: Duration = Duration::from_secs(900);

#[derive(Default, Serialize, Deserialize, Clone, PartialEq)]
pub struct Policy {
    #[serde(default)]
    pub monitor: bool,
    #[serde(default)]
    pub restart: bool,
    #[serde(default)]
    pub manage: bool,
}
#[derive(Clone, Serialize, PartialEq)]
pub struct Service {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub autostart: String,
    pub stack: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker: Option<Value>,
    pub running: bool,
    pub managed_by: Option<String>,
    #[serde(flatten)]
    pub policy: Policy,
    #[serde(skip)]
    pub group: PathBuf,
}
#[derive(Clone, Default)]
pub struct Inventory {
    pub all: Arc<RwLock<Vec<Service>>>,
    invalidated: Arc<AtomicU64>,
    retained_routes: Arc<tokio::sync::OnceCell<bool>>,
    pub(crate) episode_version: Arc<AtomicU64>,
    pub refreshed: Arc<Notify>,
    // The inventory lock already serializes snapshots and policy writes.
    // Keep autostart and private route hints from the last complete read.
    lock: Arc<Mutex<Option<UnitFiles>>>,
    pub(crate) sources: Arc<RwLock<Sources>>,
}
struct UnitFiles {
    until: Instant,
    autostart: BTreeMap<String, String>,
    routes: Option<BTreeSet<String>>,
    reconcile_routes: bool,
}

pub(crate) struct InventoryWrite<'a>(&'a Inventory);

impl Drop for InventoryWrite<'_> {
    fn drop(&mut self) {
        // A timeout or cancelled caller can leave a completed write behind.
        self.0.invalidate();
    }
}
#[derive(Default, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct Sources {
    docker: Source,
    systemd: Source,
}

#[derive(Default, Clone, Serialize, PartialEq, Eq)]
struct Source {
    at: Option<i64>,
    complete: bool,
    available: bool,
}

impl Source {
    fn observed(&mut self, complete: bool) {
        self.at = Some(crate::now());
        self.complete = complete;
        self.available = true;
    }
}

impl Inventory {
    pub(crate) fn changing(&self) -> InventoryWrite<'_> {
        InventoryWrite(self)
    }
    pub(crate) fn invalidate(&self) {
        self.invalidated.fetch_add(1, Ordering::AcqRel);
        self.refreshed.notify_one();
    }
    pub(crate) fn needs_refresh(&self) -> bool {
        self.invalidated.load(Ordering::Acquire) != 0
    }

    fn route_interest(&self, name: Option<&str>) -> Option<bool> {
        if self.needs_refresh() {
            return None;
        }
        let files = self.lock.try_lock().ok()?;
        let files = files.as_ref().filter(|v| Instant::now() < v.until)?;
        // A Docker binding or an interrupted refresh must wake the general
        // reconciliation, never the watch for an unrelated systemd unit.
        if name.is_none() && files.reconcile_routes {
            return Some(true);
        }
        let routes = files.routes.as_ref()?;
        Some(name.map_or_else(|| !routes.is_empty(), |s| routes.contains(s)))
    }
}

impl Sources {
    fn complete(&self, docker: bool) -> bool {
        self.systemd.complete && (!docker || self.docker.complete)
    }
    fn warning(&self, docker: bool) -> Option<Text> {
        let system = (!self.systemd.complete).then_some(Msg(if self.systemd.available {
            "server.services.partial_system"
        } else {
            "server.services.empty_system"
        }));
        let containers =
            (docker && !self.docker.complete).then_some(Msg(if self.docker.available {
                "server.services.partial_docker"
            } else {
                "server.services.empty_docker"
            }));
        match (system, containers) {
            (Some(first), Some(second)) => Some(Text {
                key: "server.detail.also",
                args: json!({"first":first.presentation(),"second":second.presentation()}),
            }),
            (None, None) => None,
            (Some(reason), None) | (None, Some(reason)) => Some(reason.presentation()),
        }
    }

    #[cfg(test)]
    pub(crate) fn mark_complete(&mut self) {
        self.systemd.observed(true);
        self.docker.observed(true);
    }
}

pub(crate) fn unknown(target: &str, observed: Option<&Service>, sources: &Sources) -> bool {
    if let Some(unit) = observed {
        return matches!(unit.state.as_str(), "unknown" | "not-loaded" | "");
    }
    if target.starts_with("docker:") {
        !sources.docker.complete
    } else {
        !sources.systemd.complete
    }
}

// A current scan always supplies the two source flags. Older agents may
// only report a warning for the other source. Unfamiliar warnings cannot
// establish a complete inventory for an automatic service operation.
pub(crate) fn source_complete(inventory: &Value, docker: bool) -> bool {
    if let Some(sources) = inventory.get("sources") {
        let status = &sources[if docker { "docker" } else { "systemd" }];
        return status["complete"] == true && status["available"] == true;
    }
    match inventory.get("warning").and_then(Value::as_str) {
        Some("") => true,
        Some("Нет данных systemd" | "Список systemd неполный") => docker,
        Some(
            "Нет данных Docker"
            | "Список Docker неполный. Для отсутствующих контейнеров состояние неизвестно",
        ) => !docker,
        _ => false,
    }
}

pub(crate) fn present(action: &str, row: &mut Value) {
    if action == "services"
        && row["warning"].is_string()
        && let Some(message) = Text::from_server(&row["warning_presentation"])
    {
        row["warning"] = json!(message.to_string());
    }
}

async fn loaded_units() -> Result<Vec<Value>> {
    let mut cmd = broker::program("/usr/bin/systemctl");
    cmd.args([
        "list-units",
        "--no-pager",
        "--plain",
        "--all",
        "--type=service",
        "--output=json",
    ]);
    let raw = broker::output(&mut cmd, 10, 1024 * 1024).await?;
    Ok(serde_json::from_slice(&raw)?)
}

pub(crate) async fn host_units() -> Result<Value> {
    let mut rows = loaded_units().await?;
    let files = broker::output(
        broker::program("/usr/bin/systemctl").args([
            "list-unit-files",
            "--no-pager",
            "--type=service",
            "--output=json",
        ]),
        12,
        1024 * 1024,
    )
    .await;
    let Some(files) = files
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
    else {
        return unit_reply(rows, true);
    };
    let partial = files.iter().any(|r| {
        !r["unit_file"].is_string()
            || !r["state"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 64)
    });
    crate::systemd::merge_files(&mut rows, files);
    confirm_apps(rows, partial).await
}

fn app_unit(name: &str) -> bool {
    name.strip_prefix("arivo-")
        .and_then(|s| s.strip_suffix(".service"))
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) async fn host_states(apps: Vec<String>) -> Result<Value> {
    ensure!(
        apps.len() <= MAX_UNITS
            && apps.iter().all(|s| app_unit(s))
            && apps.windows(2).all(|pair| pair[0] < pair[1]),
        Msg("server.ops.service_name")
    );
    let mut rows = loaded_units().await?;
    let mut missing = apps.into_iter().collect::<BTreeSet<_>>();
    for row in &rows {
        if let Some(name) = row["unit"].as_str() {
            missing.remove(name);
        }
    }
    for name in missing {
        rows.push(json!({"unit":name,"load":"loaded","sub":"not-loaded","active":"unknown"}));
    }
    confirm_apps(rows, false).await
}

// After disable --now systemd can unload a managed unit immediately.
// Its file records autostart, not whether the application is running.
async fn confirm_apps(mut rows: Vec<Value>, mut partial: bool) -> Result<Value> {
    let names = unloaded_apps(&rows);
    if !names.is_empty() {
        if let Ok(bytes) = broker::output(
            broker::program("/usr/bin/systemctl")
                .args([
                    "show",
                    "--no-pager",
                    "--property=Id,LoadState,ActiveState,SubState",
                    "--",
                ])
                .args(names),
            8,
            512 * 1024,
        )
        .await
            && let Ok(report) = std::str::from_utf8(&bytes)
        {
            confirm_units(&mut rows, report);
        }
        partial |= !unloaded_apps(&rows).is_empty();
    }
    unit_reply(rows, partial)
}

fn unit_reply(mut rows: Vec<Value>, mut partial: bool) -> Result<Value> {
    partial |= rows.len() > MAX_UNITS;
    rows.truncate(MAX_UNITS);
    let mut remaining = broker::MAX_PACKET - 8192;
    for (index, row) in rows.iter().enumerate() {
        let size = serde_json::to_vec(row)?.len() + 1;
        if size > remaining {
            rows.truncate(index);
            partial = true;
            break;
        }
        remaining -= size;
    }
    if partial {
        Ok(json!({"items":rows, "partial":true}))
    } else {
        Ok(Value::Array(rows))
    }
}

fn unloaded_apps(rows: &[Value]) -> Vec<&str> {
    rows.iter()
        .take(MAX_UNITS)
        .filter(|r| r["sub"] == "not-loaded")
        .filter_map(|row| {
            let name = row["unit"].as_str()?;
            app_unit(name).then_some(name)
        })
        .collect()
}

fn confirm_units(rows: &mut [Value], report: &str) {
    let mut confirmed = BTreeMap::new();
    for block in report.split("\n\n") {
        let properties = block
            .lines()
            .filter_map(|s| s.split_once('='))
            .collect::<BTreeMap<_, _>>();
        let value = |key| properties.get(key).copied().unwrap_or_default();
        let active = value("ActiveState");
        let sub = value("SubState");
        if value("LoadState") == "loaded"
            && matches!(
                (active, sub),
                ("inactive", "dead") | ("failed", "failed") | ("active", "running" | "exited")
            )
        {
            confirmed.insert(value("Id"), (active, sub));
        }
    }
    for row in rows.iter_mut().filter(|r| r["sub"] == "not-loaded") {
        if let Some((active, sub)) = row["unit"].as_str().and_then(|id| confirmed.get(id)) {
            row["active"] = json!(active);
            row["sub"] = json!(sub);
        }
    }
}

fn inventory_rows(mut reply: Value) -> Option<(Vec<Value>, bool)> {
    if let Value::Array(items) = reply {
        return Some((items, false));
    }
    // The legacy protocol uses an array for a complete inventory. An
    // envelope with items can only represent a partial result.
    Some((
        std::mem::take(reply.get_mut("items")?.as_array_mut()?),
        true,
    ))
}

// Internal scheduling hints only. Never forward a route, its host, grant
// identity, executable, listener or port to the inventory client. Reserve
// enough of the 8 KiB packet margin for the remaining envelope fields.
fn checked_route_units(names: BTreeSet<String>) -> Option<BTreeSet<String>> {
    (names.len() <= 128
        && names.iter().map(|name| name.len() + 3).sum::<usize>() <= 7168
        && names
            .iter()
            .all(|name| broker::restart_target(&format!("systemd:{name}")).is_ok()))
    .then_some(names)
}

pub(crate) fn has_retained_routes(routes: &BTreeMap<String, crate::routes::Route>) -> bool {
    routes.iter().any(|(slot, route)| {
        route
            .editor
            .as_deref()
            .is_some_and(|rule| rule.spec.enabled)
            || crate::bindings::custom(route) && slot == &route.host
    })
}

pub(crate) fn route_hints(
    root: &std::path::Path,
    policy: impl FnOnce() -> Value,
) -> (Option<BTreeSet<String>>, bool) {
    let pending = root
        .join(crate::routes::REFRESH)
        .try_exists()
        .unwrap_or(true);
    let Ok(routes) = crate::routes::list(root) else {
        return (None, pending);
    };
    let refresh = pending || has_retained_routes(&routes);
    (route_units(root, &routes, policy), refresh)
}

fn route_units(
    root: &std::path::Path,
    routes: &BTreeMap<String, crate::routes::Route>,
    policy: impl FnOnce() -> Value,
) -> Option<BTreeSet<String>> {
    use crate::local_policy::{Feature, allowed};
    let mut names = BTreeSet::new();
    let mut grants = BTreeSet::new();
    for (slot, route) in routes {
        // enabled is the last runtime result. The active binding slot or
        // requested editor state must survive a temporarily offline backend.
        if crate::bindings::custom(route)
            && slot == &route.host
            && let Some((_, target)) = route.instance.split_once(':')
            && let Some(name) = target.strip_prefix("systemd:")
        {
            names.insert(name.to_owned());
        }
        if let Some(rule) = route.editor.as_deref()
            && rule.spec.enabled
            && let Some(id) = rule.grant()
        {
            grants.insert(id);
        }
    }
    if names.is_empty() && grants.is_empty() {
        return Some(names);
    }
    let policy = policy();
    if !allowed(&policy, Feature::Network) {
        return None;
    }
    if !grants.is_empty() {
        if !allowed(&policy, Feature::RouteTargets) {
            return None;
        }
        let active = crate::route_guard::load(root).ok()?;
        for id in grants {
            if let Some(name) = active.get(id)?.target.strip_prefix("systemd:") {
                names.insert(name.to_owned());
            }
        }
    }
    checked_route_units(names)
}

async fn system_units(
    client: &broker::Client,
    files: Option<UnitFiles>,
) -> Result<(Vec<Service>, bool, Option<UnitFiles>)> {
    let now = Instant::now();
    if let Some(cache) = files.filter(|v| now < v.until) {
        let apps = cache
            .autostart
            .keys()
            .filter(|s| app_unit(s))
            .cloned()
            .collect();
        let states = if client.enabled() {
            client.run(Task::SystemStates { apps }).await
        } else {
            host_states(apps).await
        };
        if let Ok(reply) = states {
            let (mut rows, partial) =
                inventory_rows(reply).ok_or(Msg("server.services.empty_system"))?;
            crate::systemd::merge_states(&mut rows, cache.autostart.clone());
            let (items, truncated) = unit_rows(rows);
            let complete = !partial && !truncated;
            return Ok((items, complete, complete.then_some(cache)));
        }
        // A broker can be replaced during an upgrade. Re-read the full
        // snapshot and its capabilities once, without retrying the new op.
    }
    let (source, supported, routes, reconcile_routes) = if client.enabled() {
        client.system_units().await?
    } else {
        (host_units().await?, true, json!([]), false)
    };
    let (rows, partial) = inventory_rows(source).ok_or(Msg("server.services.empty_system"))?;
    let (items, truncated) = unit_rows(rows);
    let complete = !partial && !truncated;
    let cache = (complete && supported).then(|| UnitFiles {
        until: now + RECONCILE,
        reconcile_routes,
        routes: serde_json::from_value(routes)
            .ok()
            .and_then(checked_route_units),
        autostart: items
            .iter()
            .filter(|s| !s.autostart.is_empty())
            .map(|s| (s.name.clone(), s.autostart.clone()))
            .collect(),
    });
    Ok((items, complete, cache))
}

fn unit_rows(units: Vec<Value>) -> (Vec<Service>, bool) {
    let mut truncated = units.len() > MAX_UNITS;
    let mut seen = BTreeSet::new();
    let mut list = vec![];
    for unit in units.iter().take(MAX_UNITS) {
        let Some(name) = unit["unit"].as_str() else {
            truncated = true;
            continue;
        };
        if name.starts_with("arivo-broker@") {
            continue;
        }
        if name.contains('/')
            || !name.ends_with(".service")
            || name.len() > 255
            || !seen.insert(name)
            || !unit["load"].is_string()
        {
            truncated = true;
            continue;
        }
        if unit["load"] != "loaded" {
            continue;
        }
        truncated |= crate::util::field(unit, "active").is_empty()
            || crate::util::field(unit, "sub").is_empty()
            || unit
                .get("autostart")
                .is_some_and(|v| !v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 64));
        let state = unit["active"].as_str().unwrap_or("unknown");
        let slice = if let Some((template, _)) = name.split_once('@') {
            format!("system-{template}.slice/")
        } else {
            String::new()
        };
        let group = PathBuf::from("/sys/fs/cgroup/system.slice")
            .join(slice)
            .join(name);
        let description = unit["description"].as_str().unwrap_or_default();
        list.push(Service {
            id: format!("systemd:{name}"),
            kind: "systemd".into(),
            name: name.into(),
            description: description.into(),
            state: if state == "unknown" {
                "unknown"
            } else {
                unit["sub"].as_str().unwrap_or(state)
            }
            .into(),
            autostart: unit["autostart"].as_str().unwrap_or_default().into(),
            stack: String::new(),
            docker: None,
            running: state == "active",
            managed_by: None,
            policy: Policy::default(),
            group,
        });
    }
    (list, truncated)
}

/// Do not turn a late observation into an unconditional restart. A start
/// on an already recovered daemon is harmless, while restart interrupts it.
pub(crate) async fn automatic_restart(root: &std::path::Path, target: &str) -> Result<Value> {
    let (kind, id) = broker::restart_target(target)?;
    let _hold = crate::runtime::lock(root)?;
    let legacy = std::fs::read_to_string(root.join("grants").join(crate::util::digest(target)))
        .is_ok_and(|v| v == target);
    if kind == "systemd" {
        ensure!(
            legacy || crate::external::granted(root, target, target),
            crate::language::Msg("server.ops.restart_right")
        );
        let properties = crate::systemd::show(id).await?;
        ensure!(
            crate::systemd::stopped(&properties, id),
            crate::language::Msg("server.ops.autostart")
        );
        broker::output(
            broker::program("/usr/bin/systemctl").args(["start", "--", id]),
            90,
            4096,
        )
        .await?;
    } else {
        let container = crate::external::find(id).await?;
        let identity = text(&container, "Id")?;
        ensure!(
            crate::external::granted(root, target, identity),
            crate::language::Msg("server.ops.restart_container")
        );
        ensure!(
            container["State"]["Status"] == "exited"
                && container["State"]["Running"] == false
                && container["HostConfig"]["AutoRemove"] == false,
            crate::language::Msg("server.ops.start_container")
        );
        broker::output(
            broker::program("/usr/bin/docker").args(["start", identity]),
            90,
            4096,
        )
        .await?;
    }
    Ok(json!({"ok":true}))
}

fn observable(service: &Service) -> bool {
    if service.kind == "docker" {
        matches!(service.state.as_str(), "running" | "exited")
    } else {
        !unknown(&service.id, Some(service), &Sources::default())
    }
}

fn discovered(units: &[Service], sources: &Sources) -> Value {
    let mut groups = std::collections::BTreeSet::new();
    let mut ungrouped = 0;
    let mut standalone = 0;
    let mut containers = 0;
    let mut ports = Vec::new();
    for unit in units {
        let Some(info) = unit.docker.as_ref() else {
            continue;
        };
        containers += 1;
        if unit.stack.is_empty() {
            standalone += 1;
        } else if let Some(engine) = info["engine"].as_str().filter(|v| !v.is_empty()) {
            groups.insert((engine, unit.stack.as_str()));
        } else {
            // A project label alone cannot identify its Docker engine.
            ungrouped += 1;
        }
        for p in info["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["host"].is_number())
        {
            if ports.len() == 6 {
                break;
            }
            ports.push(json!({"host":p["host"],"protocol":p["protocol"],"name":unit.name}));
        }
    }
    json!({"standalone":standalone,"groups":groups.len(),"ungrouped":ungrouped,"containers":containers,"ports":ports,
        "systemd":units.iter().filter(|s|s.kind=="systemd"&&s.state!="unknown").count(),"sources":sources})
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Refresh {
    systemd: bool,
    files: bool,
    docker: bool,
    routes: bool,
    check: bool,
}

impl Refresh {
    const FULL: Self = Self {
        systemd: true,
        files: true,
        docker: true,
        routes: true,
        check: false,
    };

    fn includes(&self, unit: &Service) -> bool {
        if unit.kind == "docker" {
            self.docker
        } else {
            self.systemd
        }
    }

    fn event(name: &str) -> Option<Self> {
        if name.starts_with("arivo-broker@") {
            return None;
        }
        let systemd = name.ends_with(".service");
        let docker = matches!(name, "docker.service" | "containerd.service")
            || (name.starts_with("docker-") && name.ends_with(".scope"));
        (systemd || docker).then_some(Self {
            systemd,
            files: false,
            docker,
            routes: docker || app_unit(name),
            check: false,
        })
    }
}

struct Discovery {
    full: Instant,
    flush: Option<Instant>,
    events: Refresh,
    retry: Option<Instant>,
    backoff: u64,
    routes_changed: bool,
    first_retry: Option<Instant>,
    first_backoff: u64,
}

impl Discovery {
    fn new(now: Instant) -> Self {
        Self {
            full: now,
            flush: None,
            events: Refresh::default(),
            retry: None,
            backoff: 0,
            routes_changed: false,
            first_retry: None,
            first_backoff: 0,
        }
    }

    fn deadline(&self) -> Instant {
        self.full
            .min(self.flush.unwrap_or(self.full))
            .min(self.retry.unwrap_or(self.full))
            .min(self.first_retry.unwrap_or(self.full))
    }

    fn queue(&mut self, now: Instant, work: Refresh) {
        // Bound latency from the first event, even under a constant stream.
        self.flush.get_or_insert(now + COALESCE);
        self.events.systemd |= work.systemd;
        self.events.files |= work.files;
        self.events.docker |= work.docker;
        self.events.routes |= work.routes;
    }

    fn cgroup(
        &mut self,
        now: Instant,
        mask: inotify::EventMask,
        name: Option<&str>,
        inventory: &Inventory,
    ) -> bool {
        if mask.contains(inotify::EventMask::Q_OVERFLOW) {
            self.queue(now, Refresh::FULL);
        } else if let Some(name) = name {
            if let Some(mut work) = Refresh::event(name) {
                // An older executor or unavailable policy cannot supply
                // target names. Keep the existing guarded reconciliation.
                if work.systemd && inventory.route_interest(Some(name)) != Some(false) {
                    work.routes = true;
                }
                self.queue(now, work);
            }
        } else {
            // The watch itself was removed or cannot identify the source.
            self.queue(now, Refresh::FULL);
            return false;
        }
        true
    }

    fn due(&mut self, now: Instant, invalidated: bool) -> Refresh {
        let mut work = Refresh::default();
        if self.full <= now {
            work = Refresh::FULL;
            self.full = now + RECONCILE;
            self.flush = None;
            self.events = Refresh::default();
        } else if self.flush.is_some_and(|at| at <= now) {
            self.flush = None;
            work = std::mem::take(&mut self.events);
            // A notification alone is only a hint. A slow reader can be
            // finishing the same snapshot while we wait for its lock.
            work.check = invalidated && !work.systemd && !work.docker;
        }
        if work.files {
            self.first_retry = None;
        } else if let Some(at) = self.first_retry {
            if at <= now {
                self.first_retry = None;
                work.check = true;
                work.routes = true;
            } else {
                // The first complete scan includes these events. A busy
                // deployment lock must not be probed at the event rate.
                work = Refresh::default();
            }
        }
        if let Some(at) = self.retry {
            // A container crash loop must not bypass a failed route
            // reconciliation's backoff. Its inventory stays live.
            work.routes = at <= now;
        }
        work
    }

    fn busy_at_start(&mut self, now: Instant) {
        self.first_backoff = (self.first_backoff * 2).clamp(2, 30);
        self.first_retry = Some(now + Duration::from_secs(self.first_backoff));
    }

    fn routed(&mut self, now: Instant, ready: bool) {
        let changed = std::mem::take(&mut self.routes_changed);
        if ready {
            self.retry = None;
            self.backoff = 0;
            if changed {
                self.queue(
                    now,
                    Refresh {
                        routes: true,
                        ..Default::default()
                    },
                );
            }
        } else if self.retry.is_none_or(|at| at <= now) {
            // The next reconciliation reads the latest state, including
            // any events that arrived while this attempt was outstanding.
            self.backoff = (self.backoff * 2).clamp(2, 120);
            self.retry = Some(now + Duration::from_secs(self.backoff));
        }
    }
}

impl Node {
    pub async fn refresh_services(&self) -> Result<()> {
        self.refresh_inventory(Refresh::FULL).await
    }

    pub(crate) async fn refresh_if_needed(&self) -> Result<()> {
        if self.services.needs_refresh()
            || self.metrics.inventory_version.load(Ordering::Acquire) == 0
            || self.sync_instances.load(Ordering::Acquire)
        {
            self.inventory_until(
                None,
                Instant::now() + SYSTEM_READ + DOCKER_READ + EVENTS_READ,
            )
            .await?;
        }
        Ok(())
    }

    async fn refresh_inventory(&self, scope: Refresh) -> Result<()> {
        self.inventory_until(
            Some(scope),
            Instant::now() + SYSTEM_READ + DOCKER_READ + EVENTS_READ,
        )
        .await
    }

    async fn inventory_until(&self, request: Option<Refresh>, deadline: Instant) -> Result<()> {
        let mut catalog = tokio::time::timeout_at(deadline, self.services.lock.lock())
            .await
            .map_err(|_| Msg("server.ops.timeout"))?;
        let revision = self.services.invalidated.load(Ordering::Acquire);
        let scope = if revision != 0
            || self.metrics.inventory_version.load(Ordering::Acquire) == 0
            || self.sync_instances.load(Ordering::Acquire)
        {
            Refresh::FULL
        } else if let Some(request) = request {
            request
        } else {
            // A preceding reader or the writer supplied the requested sample.
            return Ok(());
        };
        let mut sources = Sources::default();
        let mut restarts = BTreeSet::new();
        let mut grants = BTreeSet::new();
        let mut units = Vec::new();
        // A cancelled or superseded read must not leave a new cache behind.
        let mut next = catalog.take().filter(|_| !scope.files);
        let deployments = self.inventory_deployments(deadline).await?;
        // Share one deadline with the compatibility fallback. A silent
        // executor cannot consume separate state-only and full-read windows.
        if scope.systemd
            && Instant::now() < deadline
            && let Ok(Ok((items, complete, files))) = tokio::time::timeout_at(
                deadline.min(Instant::now() + SYSTEM_READ),
                system_units(&self.broker, next.take()),
            )
            .await
        {
            sources.systemd.observed(complete);
            units = items;
            next = files;
        }
        let policies: BTreeMap<String, Policy> =
            self.db.load("monitored").await?.unwrap_or_default();
        let domains: BTreeMap<_, _> = deployments
            .iter()
            .filter(|d| d.runtime.running && !d.runtime.publication_pending)
            .filter_map(|d| {
                let primary =
                    d.runtime.primary.as_ref().or_else(|| {
                        (d.runtime.targets.len() == 1).then(|| &d.runtime.targets[0])
                    })?;
                Some((primary.clone(), d.config.domains.clone()))
            })
            .collect();
        let managed: BTreeMap<_, _> = deployments
            .into_iter()
            .flat_map(|d| {
                let id = d.config.id();
                d.runtime
                    .targets
                    .into_iter()
                    .map(move |target| (target, id.clone()))
            })
            .collect();
        if scope.docker && self.broker.enabled() && Instant::now() < deadline {
            let priority = managed
                .keys()
                .chain(policies.keys())
                .filter_map(|id| id.strip_prefix("docker:"))
                .filter(|name| crate::util::docker_name(name).is_ok())
                .take(MAX_CONTAINERS)
                .map(str::to_owned)
                .collect();
            if let Ok(Ok(result)) = tokio::time::timeout_at(
                deadline.min(Instant::now() + DOCKER_READ),
                self.broker.run(Task::Inventory { priority }),
            )
            .await
                && let Some((rows, partial)) = inventory_rows(result)
            {
                sources
                    .docker
                    .observed(!partial && rows.len() <= MAX_CONTAINERS);
                let mut names = BTreeSet::new();
                let mut ids = BTreeSet::new();
                for row in rows.iter().take(MAX_CONTAINERS) {
                    let name = crate::util::field(row, "name");
                    let hash = crate::util::field(row, "container");
                    let state = crate::util::field(row, "state");
                    if crate::util::docker_name(name).is_err()
                        || !crate::docker_inventory::valid_id(hash)
                        || state.is_empty()
                        || !names.insert(name)
                        || !ids.insert(hash)
                    {
                        sources.docker.complete = false;
                        continue;
                    }
                    if row["restart"] == true {
                        restarts.insert(format!("docker:{name}"));
                    }
                    if row["manage"] == true {
                        grants.insert(format!("docker:{name}"));
                    }
                    let mut group =
                        PathBuf::from(format!("/sys/fs/cgroup/system.slice/docker-{hash}.scope"));
                    if !group.exists() {
                        group = PathBuf::from("/sys/fs/cgroup/docker").join(hash);
                    }
                    units.push(Service {
                            id: format!("docker:{name}"),
                            kind: "docker".into(),
                            name: name.into(),
                            description: text(row, "image").unwrap_or_default().into(),
                            state: state.into(),
                            autostart: String::new(),
                            stack: row["stack"].as_str().unwrap_or_default().into(),
                            docker:Some(json!({
                                "id":hash, "service":row["service"], "health":row["health"],
                                "engine":row["engine"],"replica":row["replica"],"oneoff":row["oneoff"],"origin":row["origin"],
                                "mounts":row["mounts"],"restarts":row["restarts"],"restart_policy":row["restart_policy"],"completion":row["completion"],
                                "checked":row["checked"], "started":row["started"], "driver":row["driver"],
                                "ports":row["ports"], "routes":row["routes"],"addresses":row["addresses"],
                                "domains":domains.get(&format!("docker:{name}")).map(|hosts|json!(hosts))
                                    .unwrap_or_else(||json!(row["routes"].as_array().into_iter().flatten().map(|r|&r["host"]).collect::<Vec<_>>()))
                            })),
                            running: row["state"] == "running",
                            managed_by: None,
                            policy: Policy::default(),
                            group,
                        });
                }
            }
        }
        // Preserve the address for manual recovery. A missing unit is not
        // evidence of an outage, even after a second incomplete inventory.
        for (target, policy) in &policies {
            if scope.systemd
                && (policy.manage || policy.restart || policy.monitor)
                && let Some(name) = target.strip_prefix("systemd:")
                && !units.iter().any(|s| &s.id == target)
                && broker::restart_target(target).is_ok()
            {
                units.push(Service {
                    id: target.clone(),
                    kind: "systemd".into(),
                    name: name.into(),
                    description: String::new(),
                    state: "unknown".into(),
                    autostart: String::new(),
                    stack: String::new(),
                    docker: None,
                    running: false,
                    managed_by: None,
                    policy: Policy::default(),
                    group: PathBuf::new(),
                });
            }
        }
        for unit in &mut units {
            unit.policy = policies.get(&unit.id).cloned().unwrap_or_default();
            if unit.kind == "docker" {
                unit.policy.manage &= grants.contains(&unit.id);
                unit.policy.restart &= restarts.contains(&unit.id);
            }
            if let Some(id) = managed.get(&unit.id) {
                unit.managed_by = Some(id.clone());
                unit.policy.monitor = true;
                unit.policy.restart = false;
                unit.policy.manage = false;
            }
        }
        let order = |a: &Service, b: &Service| {
            b.policy
                .monitor
                .cmp(&a.policy.monitor)
                .then(b.running.cmp(&a.running))
                .then(a.name.cmp(&b.name))
                .then(a.id.cmp(&b.id))
        };
        // Acquire every destination before publishing anything. Dropping
        // the future during a lock wait leaves the entire old sample intact.
        let mut current = self.services.all.write().await;
        let mut previous = self.services.sources.write().await;
        let mut targets = self.metrics.targets.write().await;
        let mut discovery = self.metrics.discovery.write().await;
        ensure!(
            revision == self.services.invalidated.load(Ordering::Acquire)
                && !self.sync_instances.load(Ordering::Acquire),
            Msg("server.ops.permissions_refresh")
        );
        let mut replaced = Vec::new();
        if scope.docker {
            let by_name = current
                .iter()
                .filter_map(|s| Some((s.id.as_str(), s.docker.as_ref()?)))
                .collect::<BTreeMap<_, _>>();
            for service in &mut units {
                if matches!(service.state.as_str(), "running" | "paused")
                    && let Some(details) = service.docker.as_mut()
                    && let Some(known) = by_name.get(service.id.as_str())
                {
                    crate::docker_inventory::retain_exit(known, details);
                }
            }
            replaced = crate::docker_events::replacements(&current, &units);
        } else {
            sources.docker = previous.docker.clone();
        }
        if !scope.systemd {
            sources.systemd = previous.systemd.clone();
        }
        if !sources.docker.available {
            sources.docker.at = previous.docker.at;
        }
        if !sources.systemd.available {
            sources.systemd.at = previous.systemd.at;
        }
        // A short-lived unit may have vanished before list-units ran.
        // A new timestamp alone must not trigger Docker detail reloads in
        // every open panel or another copy of the agent's episode history.
        let timestamp_only = !scope.docker
            && !scope.files
            && previous.systemd.complete == sources.systemd.complete
            && previous.systemd.available == sources.systemd.available;
        let new_sample = self.metrics.inventory_version.load(Ordering::Acquire) == 0
            || (!timestamp_only && *previous != sources);
        let observe =
            previous.complete(self.broker.enabled()) && sources.complete(self.broker.enabled());
        let docker_complete = sources.docker.complete;
        let mut observed = Vec::new();
        if observe && self.jobs.available_permits() != 0 && !current.is_empty() {
            let by_id = current
                .iter()
                .filter(|s| scope.includes(s) && observable(s))
                .map(|s| (s.id.as_str(), s))
                .collect::<BTreeMap<_, _>>();
            for unit in units.iter().filter(|s| s.policy.monitor) {
                if observable(unit)
                    && let Some(previous) = by_id.get(unit.id.as_str())
                    && previous.docker.as_ref().map(|d| &d["id"])
                        == unit.docker.as_ref().map(|d| &d["id"])
                    && previous.running != unit.running
                {
                    observed.push((unit.id.clone(), previous.running, unit.running));
                }
            }
        }
        if !new_sample {
            units.sort_by(order);
        }
        if new_sample
            || !current
                .iter()
                .filter(|s| scope.includes(s))
                .eq(units.iter())
        {
            // Move the unobserved half without cloning Docker details or
            // deriving new management grants from a previous identity.
            if !scope.docker || !scope.systemd {
                units.extend(current.drain(..).filter(|s| !scope.includes(s)));
            }
            units.sort_by(order);
            *targets = units
                .iter()
                .filter(|s| s.running)
                .map(|unit| Target {
                    id: unit.id.clone(),
                    path: unit.group.clone(),
                    record: unit.policy.monitor,
                })
                .collect();
            *discovery = Some(discovered(&units, &sources));
            *previous = sources;
            *current = units;
            self.metrics
                .inventory_version
                .fetch_add(1, Ordering::Release);
        } else if *previous != sources {
            if let Some(report) = discovery.as_mut() {
                report["sources"] = json!(sources);
            }
            *previous = sources;
        }
        *catalog = next;
        drop(discovery);
        drop(targets);
        drop(previous);
        drop(current);
        // A sample started before an interrupted switch can still contain
        // the transient state of a stopped release. Keep a newer mark intact.
        if revision != 0 {
            let _ = self.services.invalidated.compare_exchange(
                revision,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        // A missing event source must not invalidate an otherwise useful inventory.
        if scope.docker && self.broker.enabled() {
            let _ = crate::docker_events::observe(
                self,
                docker_complete,
                replaced,
                deadline.min(Instant::now() + EVENTS_READ),
            )
            .await;
        }
        for (id, old, new) in observed.into_iter().take(24) {
            let _ = self
                .db
                .record_change_text(
                    "observation",
                    Some((&id, "observed", "observed")),
                    Text {
                        key: "server.services.changed",
                        args: json!({"id":id}),
                    },
                    crate::timeline::delta(&json!({"running":old}), &json!({"running":new})),
                )
                .await;
        }
        Ok(())
    }
    async fn has_custom_routes(&self, deadline: Instant) -> Result<bool> {
        let retained = self
            .services
            .retained_routes
            .get_or_try_init(|| async {
                let saved =
                    tokio::time::timeout_at(deadline, self.broker.run(Task::HasCustomRoutes))
                        .await
                        .map_err(|_| Msg("server.ops.timeout"))??;
                Ok::<bool, anyhow::Error>(serde_json::from_value(saved)?)
            })
            .await?;
        Ok(*retained)
    }

    async fn refresh_routes(&self) -> Result<bool> {
        if !self.broker.enabled() {
            return Ok(true);
        }
        // Inventory owns startup recovery. Do not send a second
        // DeploymentIndex after a refused or inconclusive first read.
        if self.sync_instances.load(Ordering::Acquire) {
            return Ok(false);
        }
        let mut deployments = self
            .db
            .list::<crate::deploy::Deployment>("instance:")
            .await?;
        let has_apps = !deployments.is_empty();
        deployments.retain(|d| {
            (!d.runtime.running
                || d.runtime.publication_pending
                || d.config.method != crate::deploy::Method::Systemd)
                && ((!d.config.direct_public && d.config.publish > 0)
                    || !d.config.domains.is_empty())
        });
        let external = self.services.route_interest(None);
        if deployments.is_empty()
            && external != Some(true)
            && !self
                .db
                .load::<bool>("custom-routes")
                .await?
                .unwrap_or(false)
        {
            // --keep-apps can retain an offline external route even without
            // applications. Once discovery has run, a legacy, restricted or
            // incomplete reply warrants one bounded check. A known empty
            // target set on a fresh installation needs no additional IPC.
            if !has_apps
                && (external == Some(false)
                    || self.metrics.inventory_version.load(Ordering::Acquire) == 0)
            {
                return Ok(true);
            }
            if !self
                .has_custom_routes(Instant::now() + ROUTE_LOOKUP)
                .await?
            {
                return Ok(true);
            }
        }
        if self.jobs.available_permits() == 0 {
            return Ok(false);
        }
        // This request can write endpoints. Keep the existing long IPC
        // budget, including connection setup. A later reconciliation
        // re-reads the table and manifests under the executor's guards.
        let response = tokio::time::timeout(ROUTE_RECONCILE, self.broker.run(Task::RefreshRoutes))
            .await
            .map_err(|_| crate::problem::NoReply(Msg("server.broker.reply")))??;
        let current: BTreeMap<String, crate::deploy::Runtime> = serde_json::from_value(response)?;
        // Never overwrite credentials or a newer release which was edited
        // while the broker was reading Docker.
        let mut complete = true;
        for item in deployments {
            let id = item.config.id();
            let Some(runtime) = current.get(&id) else {
                complete = false;
                continue;
            };
            if *runtime != item.runtime {
                let Ok(_sync) = self.background_sync.try_lock() else {
                    return Ok(false);
                };
                let Ok(_slot) = self.jobs.try_acquire() else {
                    return Ok(false);
                };
                if self.sync_instances.load(Ordering::Acquire) {
                    return Ok(false);
                }
                let mut live = self.deployment(&id).await?;
                if live.runtime == item.runtime && runtime.release == live.runtime.release {
                    let _write = self.services.changing();
                    live.runtime.clone_from(runtime);
                    self.db.save(&format!("instance:{id}"), &live).await?;
                }
            }
        }
        Ok(complete)
    }
    pub async fn discovery(self) {
        self.discover_from(std::path::Path::new("/sys/fs/cgroup/system.slice"))
            .await;
    }

    async fn discover_from(&self, slice: &std::path::Path) {
        use futures_util::StreamExt;
        use inotify::{Inotify, WatchMask};
        let mask = WatchMask::CREATE
            | WatchMask::DELETE
            | WatchMask::MOVED_TO
            | WatchMask::MOVED_FROM
            | WatchMask::DELETE_SELF
            | WatchMask::MOVE_SELF;
        let watch = || {
            Inotify::init().ok().and_then(|i| {
                i.watches().add(slice, mask).ok()?;
                i.into_event_stream(vec![0u8; 8192]).ok()
            })
        };
        let mut stream = watch();
        let mut schedule = Discovery::new(Instant::now());
        let mut routes = None;
        loop {
            if self.metrics.inventory_version.load(Ordering::Acquire) != 0
                && schedule.first_retry.is_some()
            {
                // A manual read completed startup first. Preserve its pending
                // route check without forcing a second inventory.
                schedule.first_retry = Some(Instant::now());
            }
            let mut work = schedule.due(Instant::now(), self.services.needs_refresh());
            if work.files && stream.is_none() {
                stream = watch();
            }
            let result = if work.systemd || work.docker {
                self.refresh_inventory(work).await
            } else if work.check {
                self.refresh_if_needed().await
            } else {
                Ok(())
            };
            if let Err(e) = result {
                // A definite Busy at startup is safe to retry. A lost
                // recovery reply is left for a later ordinary reconciliation.
                if self.metrics.inventory_version.load(Ordering::Acquire) == 0
                    && crate::problem::Busy::refused(&e)
                {
                    schedule.busy_at_start(Instant::now());
                }
                if work.routes {
                    work.routes = false;
                    if self.metrics.inventory_version.load(Ordering::Acquire) == 0 {
                        schedule.retry = None;
                    } else if routes.is_some() {
                        // The current route pass may still refer to the old container.
                        schedule.routes_changed = true;
                        schedule.retry = None;
                    } else {
                        // A busy writer may complete without sending another
                        // cgroup event. Preserve this independent routing hint.
                        schedule.routed(Instant::now(), false);
                    }
                }
                eprintln!(
                    "{}",
                    Text {
                        key: "server.services.discovery",
                        args: json!({"reason":crate::problem::detail(&e)})
                    }
                )
            }
            // One pending reconciliation, owned by this loop. Inotify and
            // timed inventory refreshes stay live if the executor is silent.
            if work.routes {
                schedule.retry = None;
                if routes.is_some() {
                    schedule.routes_changed = true;
                } else {
                    routes = Some(Box::pin(self.refresh_routes()));
                }
            }
            tokio::select! {
                biased;
                result = async {match &mut routes {Some(active) => active.await, None => std::future::pending().await}} => {
                    routes = None;
                    let ready = result.unwrap_or_else(|e| {
                        if schedule.backoff == 0 {
                            eprintln!(
                                "{}",
                                Text {
                                    key: "server.services.addresses",
                                    args: json!({"reason":crate::problem::detail(&e)})
                                }
                            );
                        }
                        false
                    });
                    schedule.routed(Instant::now(), ready);
                }
                _ = tokio::time::sleep_until(schedule.deadline()) => {}
                _ = self.services.refreshed.notified() => {
                    // The writer normally refreshes explicitly. Check its
                    // revision at flush time instead of doing the work twice.
                    schedule.queue(Instant::now(), Refresh::default());
                }
                item = async {match &mut stream { Some(w) => w.next().await, None => std::future::pending().await }} => {
                    let now = Instant::now();
                    match item {
                        Some(Ok(event)) => {
                            let name = event.name.as_deref().and_then(|name|name.to_str());
                            if !schedule.cgroup(now, event.mask, name, &self.services) {
                                stream = None;
                            }
                        }
                        _ => {
                            // A lost watch cannot prove that nothing changed.
                            stream = None;
                            schedule.queue(now, Refresh::FULL);
                        }
                    }
                }
            }
        }
    }
    /// Keep authorization keyed by service name, but open the reader by full
    /// immutable ID. A subscriber must never join a namesake's buffered stream.
    pub(crate) async fn log_target(&self, target: &str) -> Result<String> {
        let (target, at) = crate::broker::log_window(target)?;
        let (name, expected) = if target.starts_with("docker:") {
            target
                .split_once('@')
                .map_or((target, None), |(name, id)| (name, Some(id)))
        } else {
            (target, None)
        };
        let service = self.service(name).await?;
        if let Some(details) = service.docker {
            let hash = text(&details, "id")?;
            ensure!(
                crate::docker_inventory::valid_id(hash) && expected.is_none_or(|v| v == hash),
                crate::language::Msg("server.ops.refresh_details")
            );
            ensure!(
                details["driver"] != "none",
                crate::language::Msg("server.ops.driver_none")
            );
            let time = at.map(|t| format!("~{t}")).unwrap_or_default();
            return Ok(format!("docker:{hash}{time}"));
        }
        ensure!(
            expected.is_none(),
            crate::language::Msg("server.api.container")
        );
        Ok(name.into())
    }
    pub async fn service(&self, id: &str) -> Result<Service> {
        self.services
            .all
            .read()
            .await
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| crate::language::Msg("server.ops.service_missing").into())
    }
    pub(crate) async fn paused_inventory(&self, error: &anyhow::Error) -> Option<Sources> {
        if !crate::problem::Busy::refused(error)
            || !matches!(error.downcast_ref(), Some(crate::problem::Busy::Project))
            || self.metrics.inventory_version.load(Ordering::Acquire) == 0
        {
            return None;
        }
        let mut sources = self.services.sources.read().await.clone();
        if sources.systemd.at.is_none() && sources.docker.at.is_none() {
            return None;
        }
        for source in [&mut sources.systemd, &mut sources.docker] {
            source.complete = false;
            source.available = false;
        }
        Some(sources)
    }

    pub async fn service_call(&self, action: &str, data: Value) -> Result<Value> {
        if action == "services" {
            let refresh = if data["refresh"] == true {
                self.refresh_services().await
            } else {
                self.refresh_if_needed().await
            };
            if let Err(error) = refresh {
                // A project may be switching its listener. Do not publish
                // a temporary stop or return old rows as current. Version
                // zero makes the next real SSE sample trigger a fresh read.
                if data["boot"] != true
                    && let Some(sources) = self.paused_inventory(&error).await
                {
                    let warning = Msg("server.services.busy").presentation();
                    return Ok(json!({
                        "items":[],"version":0,"sources":sources,"control":false,"busy":true,
                        "warning":warning.to_string(),"warning_presentation":warning,
                        "guarded_restart":true,"docker_guard":true,"log_history":false,"free_logs":0
                    }));
                }
                return Err(error);
            }
            let free = self.logs.free().await;
            let list = self.services.all.read().await;
            let version = self.metrics.inventory_version.load(Ordering::Acquire);
            let sources = self.services.sources.read().await.clone();
            let warning = sources.warning(self.broker.enabled());
            let mut rows = serde_json::to_value(&*list)?;
            for (row, service) in rows.as_array_mut().unwrap().iter_mut().zip(list.iter()) {
                if let Some(details) = row.get_mut("docker").and_then(Value::as_object_mut) {
                    details.remove("addresses");
                }
                row["manageable"] = json!(
                    service.managed_by.is_none() && broker::restart_target(&service.id).is_ok()
                );
            }
            drop(list);
            if data["boot"] == true {
                let mut report = crate::startup::report(self, rows.as_array().unwrap()).await?;
                report["sources"] = json!(sources);
                return Ok(report);
            }
            return Ok(
                json!({"items":rows,"warning":warning.as_ref().map(ToString::to_string).unwrap_or_default(),"warning_presentation":warning,"control":self.broker.enabled(),"version":version,"guarded_restart":true,"sources":sources,"docker_guard":true,"log_history":true,"free_logs":free}),
            );
        }
        let id = text(&data, "id")?.to_owned();
        if action == "service-log-read" {
            let item = self.service(&id).await?;
            if data.get("period").is_some() {
                let container = text(&data, "container")?;
                ensure!(
                    crate::docker_inventory::valid_id(container),
                    crate::language::Msg("server.ops.full_id")
                );
                let target = self.log_target(&format!("{id}@{container}")).await?;
                let period = data["period"]
                    .as_i64()
                    .ok_or(crate::language::Msg("server.ops.check_period"))?;
                let at = data
                    .get("at")
                    .map(|v| {
                        v.as_i64()
                            .ok_or(crate::language::Msg("server.ops.event_time"))
                    })
                    .transpose()?;
                return self.logs.history(&self.broker, target, period, at).await;
            }
            let d = item.docker.unwrap_or_default();
            return Ok(
                json!({"target":id,"available":self.broker.enabled(),"free":self.logs.free().await,
                "name":item.name,"state":item.state,"running":item.running,"docker":{"id":d["id"],"service":d["service"],"engine":d["engine"],"oneoff":d["oneoff"],"driver":d["driver"]}}),
            );
        }
        if action == "docker-logs" {
            ensure!(
                broker::unit(&id)?.0 == "docker",
                crate::language::Msg("server.ops.container")
            );
            self.refresh_if_needed().await?;
            let service = self.service(&id).await?;
            ensure!(
                service.kind == "docker",
                crate::language::Msg("server.ops.container_missing")
            );
            return self
                .broker
                .run(Task::DockerLogs {
                    target: id,
                    instance: service.managed_by,
                })
                .await;
        }
        self.refresh_if_needed().await?;
        let service = self.service(&id).await?;
        ensure!(
            service.managed_by.is_none(),
            crate::language::Msg("server.ops.instance_page")
        );
        let expected = if let Some(docker) = &service.docker {
            let hash = text(docker, "id")?;
            ensure!(
                data.get("container").is_none_or(|v| v == hash)
                    && data.get("phase").is_none_or(|v| v == &service.state),
                crate::language::Msg("server.ops.replaced_refresh")
            );
            if action != "service-config" || data["manage"] == true || data["restart"] == true {
                ensure!(
                    self.services.sources.read().await.docker.complete,
                    crate::language::Msg("server.ops.partial")
                );
            }
            Some(crate::docker_inventory::Expected {
                container: hash.to_owned(),
                phase: service.state.clone(),
            })
        } else {
            None
        };
        let receipt = |delta: Value| {
            let mut rows = delta.as_array().cloned().unwrap_or_default();
            if let Some(d) = &service.docker {
                rows.push(json!({"field":"container","after":d["id"]}));
                if let Some(request) = data["request_id"]
                    .as_str()
                    .and_then(|v| uuid::Uuid::parse_str(v).ok())
                {
                    rows.push(json!({"field":"operation","after":request}));
                }
            }
            if rows.is_empty() {
                Value::Null
            } else {
                Value::Array(rows)
            }
        };
        if action == "service-restart" && data["automatic"] == true {
            let _slot = self.write_slot().await?;
            ensure!(
                (service.policy.manage || (service.kind == "systemd" && service.policy.restart))
                    && !service.running
                    && matches!(
                        service.state.as_str(),
                        "dead" | "failed" | "inactive" | "exited" | "stopped"
                    ),
                crate::language::Msg("server.ops.automatic_cancelled")
            );
            let change = self.services.changing();
            let result = self
                .broker
                .run(Task::AutoRestart { target: id.clone() })
                .await?;
            drop(change);
            self.refresh_services().await?;
            self.db
                .record_change_text(
                    "service",
                    Some((&id, "scheduler", "done")),
                    Text {
                        key: "server.services.automatic",
                        args: json!({"id":id}),
                    },
                    receipt(Value::Null),
                )
                .await?;
            return Ok(result);
        }
        if action == "service-control" || (action == "service-restart" && service.policy.manage) {
            use crate::external::Operation;
            ensure!(
                service.policy.manage,
                crate::language::Msg("server.ops.enable_service")
            );
            let operation: Operation = if action == "service-restart" {
                Operation::Restart
            } else {
                serde_json::from_value(data["action"].clone())?
            };
            let project = data["project"] == true;
            let label = Msg(match operation {
                Operation::Start => "server.services.start",
                Operation::Stop => "server.services.stop",
                Operation::Restart => "server.services.restart",
                Operation::Check => "server.services.check",
                Operation::Update if project => "server.services.compose",
                Operation::Update => "server.services.image",
                _ => anyhow::bail!(crate::language::Msg("server.ops.grant_service")),
            });
            let _slot = self.write_slot().await?;
            let method = if service.kind == "docker" {
                crate::deploy::Method::Docker
            } else {
                crate::deploy::Method::Systemd
            };
            let task = self.tasks.start(
                &id,
                method,
                "owner",
                "service-control",
                data["request_id"].as_str(),
            );
            let change = (operation != Operation::Check).then(|| self.services.changing());
            let result = self
                .broker
                .run(Task::ServiceControl {
                    target: id.clone(),
                    operation,
                    project,
                    check: data["check"].as_str().map(str::to_owned),
                    expected,
                })
                .await;
            drop(change);
            match &result {
                Ok(_) => task.completed(label),
                Err(error) => task.failed(error),
            }
            if operation != Operation::Check {
                if result
                    .as_ref()
                    .is_err_and(|e| e.is::<crate::broker::MissingMutationReply>())
                {
                    let _ = self
                        .db
                        .record_text(
                            "service",
                            Some((&id, "owner", "unknown")),
                            Text {
                                key: "server.services.uncertain",
                                args: json!({"operation":label.presentation(),"id":id}),
                            },
                        )
                        .await;
                    return result;
                }
                self.refresh_services().await?;
                let outcome = if result.is_ok() { "done" } else { "failed" };
                let current = self.service(&id).await.ok();
                self.db
                    .record_change_text(
                        "service",
                        Some((&id, "owner", outcome)),
                        Text{key:"server.services.action",args:json!({"operation":label.presentation(),"id":id})},
                        receipt(crate::timeline::delta(&json!({"running":service.running,"state":service.state}),&json!({"running":current.as_ref().map(|s|s.running),"state":current.as_ref().map(|s|&s.state)}))),
                    )
                    .await?;
            }
            return result;
        }
        if action == "service-restart" {
            ensure!(
                service.policy.restart,
                crate::language::Msg("server.ops.restart_blocked")
            );
            let _change = self.services.changing();
            self.broker
                .run(Task::Restart {
                    target: id.clone(),
                    expected,
                })
                .await?;
            crate::trace::Trace::known_reason(Msg("server.trace.restart_allowed"));
            self.db
                .record_change_text(
                    "service",
                    Some((&id, "owner", "done")),
                    Text{key:"server.services.action",args:json!({"operation":Msg("server.services.restart").presentation(),"id":id})},
                    receipt(Value::Null),
                )
                .await?;
        } else {
            let changes = ["manage", "restart", "monitor"];
            ensure!(
                changes.iter().any(|key| data[*key].is_boolean())
                    && changes
                        .iter()
                        .all(|key| data.get(*key).is_none_or(Value::is_boolean)),
                crate::language::Msg("server.ops.monitor_or_control")
            );
            if data.get("manage").is_some() || data.get("restart").is_some() {
                self.require_feature(crate::local_policy::Feature::Services)
                    .await?;
            } else {
                self.require_feature(crate::local_policy::Feature::Monitoring)
                    .await?;
            }
            let _guard = self.services.lock.lock().await;
            let mut policies: BTreeMap<String, Policy> =
                self.db.load("monitored").await?.unwrap_or_default();
            let mut policy = policies.get(&id).cloned().unwrap_or_default();
            ensure!(
                data["manage"] != true || data["restart"] != true,
                crate::language::Msg("server.ops.one_mode")
            );
            if let Some(prior) = data["expected_access"].as_str() {
                let latest = self.service(&id).await?;
                let mode = if latest.policy.manage {
                    "manage"
                } else if latest.policy.restart {
                    "restart"
                } else {
                    "view"
                };
                ensure!(
                    prior == mode
                        && service.state == latest.state
                        && service.policy == latest.policy
                        && service.docker.as_ref().map(|d| &d["id"])
                            == latest.docker.as_ref().map(|d| &d["id"]),
                    crate::language::Msg("server.ops.permissions_refresh")
                );
            }
            let manage = data["manage"]
                .as_bool()
                .or_else(|| (data["restart"] == true).then_some(false));
            let restart_mode = data["restart"]
                .as_bool()
                .or_else(|| (manage == Some(true)).then_some(false));
            let _change = self.services.changing();
            if let Some(allowed) = manage
                && (allowed != policy.manage || allowed != service.policy.manage)
            {
                let operation = if allowed {
                    crate::external::Operation::Grant
                } else {
                    crate::external::Operation::Revoke
                };
                self.broker
                    .run(Task::ServiceControl {
                        target: id.clone(),
                        operation,
                        expected: expected.clone(),
                        project: false,
                        check: None,
                    })
                    .await?;
                policy.manage = allowed;
            }
            if let Some(restart) = restart_mode
                && (restart != policy.restart || restart != service.policy.restart)
            {
                self.broker
                    .run(Task::AllowRestart {
                        target: id.clone(),
                        allowed: restart,
                        expected,
                    })
                    .await?;
                policy.restart = restart;
            }
            if let Some(monitor) = data["monitor"].as_bool() {
                policy.monitor = monitor;
            }
            let details = Msg(match (policy.monitor, policy.restart, policy.manage) {
                (true, true, true) => "server.trace.service_history_restart_manage",
                (true, true, false) => "server.trace.service_history_restart_no_manage",
                (true, false, true) => "server.trace.service_history_no_restart_manage",
                (true, false, false) => "server.trace.service_history_no_restart_no_manage",
                (false, true, true) => "server.trace.service_no_history_restart_manage",
                (false, true, false) => "server.trace.service_no_history_restart_no_manage",
                (false, false, true) => "server.trace.service_no_history_no_restart_manage",
                (false, false, false) => "server.trace.service_no_history_no_restart_no_manage",
            });
            let changes = crate::timeline::delta(&json!(service.policy), &json!(policy));
            if policy.monitor || policy.restart || policy.manage {
                policies.insert(id.clone(), policy);
            } else {
                policies.remove(&id);
            }
            self.db.save("monitored", &policies).await?;
            crate::trace::Trace::known_reason(details);
            self.db
                .record_change_text(
                    "service",
                    Some((&id, "owner", "done")),
                    Text {
                        key: "server.services.monitor",
                        args: json!({"id":id}),
                    },
                    changes,
                )
                .await?;
        }
        self.refresh_services().await?;
        Ok(json!({"ok":true}))
    }
    pub async fn security(&self) -> Result<Value> {
        let mut items = self.db.events(None, 200).await?;
        items.retain(|e| e["kind"] == "security" || e["kind"] == "error" || e["actor"].is_string());
        let mut sources = false;
        let mut ssh_unavailable = false;
        match self.broker.run(Task::Security).await {
            Ok(Value::Array(mut logs)) => {
                sources = true;
                items.append(&mut logs);
            }
            Ok(mut partial) if partial["ssh_unavailable"] == true => {
                ssh_unavailable = true;
                if let Some(logs) = partial["items"].as_array_mut() {
                    items.append(logs);
                }
            }
            _ => {}
        }
        items.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_i64().unwrap_or_default()));
        let mut reply = json!({"sources":sources,"items":items});
        if ssh_unavailable {
            reply["ssh_unavailable"] = json!(true);
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_node() -> Result<(tempfile::TempDir, Node, tokio::net::UnixListener)> {
        let home = tempfile::tempdir()?;
        let socket = home.path().join("broker.sock");
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let db = crate::store::Store::open(&home.path().join("db"))?;
        let node = Node::new(db, home.path().to_owned(), Some(socket));
        Ok((home, node, listener))
    }

    fn inventory_node() -> Result<(tempfile::TempDir, Node, tokio::net::UnixListener)> {
        let (home, node, listener) = fresh_node()?;
        node.sync_instances.store(false, Ordering::Release);
        Ok((home, node, listener))
    }

    async fn operation(
        listener: &tokio::net::UnixListener,
        expected: &str,
    ) -> Result<tokio::net::UnixStream> {
        let (mut socket, _) = listener.accept().await?;
        let task: Value = serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
        assert_eq!(task["op"], expected);
        Ok(socket)
    }

    async fn respond(
        listener: &tokio::net::UnixListener,
        operation_name: &str,
        data: Value,
    ) -> Result<()> {
        let mut socket = operation(listener, operation_name).await?;
        broker::write_packet(&mut socket, &serde_json::to_vec(&json!({"data":data}))?).await
    }

    #[tokio::test]
    async fn project_display_requires_a_known_write_and_an_initialized_inventory() -> Result<()> {
        use crate::deploy::{Deployment, Method};
        let (_home, node, listener) = inventory_node()?;
        let mut saved = Deployment {
            config: serde_json::from_value(json!({
                "project":"site", "instance":"prod", "method":"docker", "port":8088,
                "source":"arivo-test:local","env":{"SECRET":"private-fixture"}
            }))?,
            runtime: Default::default(),
        };
        saved.runtime.targets = vec!["docker:shop".to_owned()];
        saved.runtime.running = true;
        let request = json!({"display_pending":true});
        let refused = async |query| -> Result<()> {
            let error = node.project_call("projects", query).await.unwrap_err();
            assert_eq!(
                error.downcast_ref::<crate::problem::Busy>(),
                Some(&crate::problem::Busy::Project)
            );
            Ok(())
        };
        {
            let _slot = node.jobs.acquire().await?;
            node.sync_instances.store(true, Ordering::Release);
            refused(json!({})).await?;
            refused(request.clone()).await?;
            node.db.save("instance:site:prod", &saved).await?;
            let _write = node.tasks.begin(&saved.config, "owner", None);
            refused(request.clone()).await?;
            node.sync_instances.store(false, Ordering::Release);
        }
        exchange(
            &listener,
            &node,
            Refresh::FULL,
            vec![
                (json!({"op":"system_units"}), json!({"data":[]})),
                (
                    json!({"op":"inventory","priority":["shop"]}),
                    json!({"data":[
                        {"name":"shop","container":"b".repeat(64),"state":"running"}
                    ]}),
                ),
            ],
        )
        .await?;
        let original = node.project_call("projects", json!({})).await?;
        assert_eq!(original[0]["runtime"]["running"], true);
        {
            let _slot = node.jobs.acquire().await?;
            let _sync = node.background_sync.lock().await;
            let inventory = node.services.lock.lock().await;
            node.sync_instances.store(true, Ordering::Release);
            let mut pending = std::pin::pin!(node.project_call("projects", json!({})));
            assert!(
                tokio::time::timeout(Duration::from_millis(40), &mut pending)
                    .await
                    .is_err()
            );
            let mut restored = saved.clone();
            restored.config.instance = "other".into();
            node.db.save("instance:site:other", &restored).await?;
            node.sync_instances.store(false, Ordering::Release);
            drop(inventory);
            let rows = tokio::time::timeout(Duration::from_secs(2), pending).await??;
            assert_eq!(rows.as_array().unwrap().len(), 2);
            assert!(
                rows.as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["id"] == "site:other")
            );
            node.db.delete("instance:site:other").await?;
        }
        {
            let _slot = node.jobs.acquire().await?;
            node.sync_instances.store(true, Ordering::Release);
            // Partial index recovery and read-only previews must not make
            // a saved list authoritative or usable for automated decisions.
            {
                let _sync = node.background_sync.lock().await;
                let _preview =
                    node.tasks
                        .start("site:prod", Method::Docker, "owner", "preview", None);
                refused(request.clone()).await?;
            }
            let _write = node.tasks.begin(&saved.config, "owner", None);
            refused(json!({})).await?;
            let display = node.project_call("projects", request.clone()).await?;
            let row = &display[0];
            assert_eq!(row["config_version"], original[0]["config_version"]);
            assert_eq!(row["runtime"]["busy"], true);
            assert_eq!(row["runtime"]["unknown"], true);
            assert_eq!(row["runtime"]["running"], false);
            assert!(!display.to_string().contains("private-fixture"));
            assert!(node.sync_instances.load(Ordering::Acquire));
            assert!(node.service("docker:shop").await?.running);
            node.sync_instances.store(false, Ordering::Release);
        }
        {
            let _slot = node.jobs.acquire().await?;
            let write = node.tasks.start(
                "site:prod",
                Method::Docker,
                "owner",
                "dependency-apply",
                None,
            );
            node.sync_instances.store(true, Ordering::Release);
            let display = node.project_call("projects", request.clone()).await?;
            assert_eq!(display[0]["runtime"]["busy"], true);
            let sources = node.services.sources.write().await;
            let mut pending = std::pin::pin!(node.project_call("projects", request));
            assert!(
                tokio::time::timeout(Duration::from_millis(40), &mut pending)
                    .await
                    .is_err()
            );
            node.sync_instances.store(false, Ordering::Release);
            write.finish(true, "ok");
            drop(sources);
            let rows = tokio::time::timeout(Duration::from_secs(2), pending).await??;
            assert_eq!(rows, original);
        }
        assert_eq!(node.project_call("projects", json!({})).await?, original);
        Ok(())
    }

    #[tokio::test]
    async fn busy_list_is_temporary_and_never_licenses_a_change() -> Result<()> {
        let (_home, node, listener) = fresh_node()?;
        {
            let _slot = node.jobs.acquire().await?;
            assert!(node.service_call("services", json!({})).await.is_err());
        }
        exchange(
            &listener,
            &node,
            Refresh::FULL,
            vec![
                (json!({"op":"deployment_index"}), json!({"data":{}})),
                (json!({"op":"system_units"}), json!({"data":[]})),
                (
                    json!({"op":"inventory"}),
                    json!({"data":[
                        {"name":"shop","container":"b".repeat(64),"state":"running"}
                    ]}),
                ),
            ],
        )
        .await?;
        let committed = node.service_call("services", json!({})).await?;
        assert!(committed["version"].as_u64().unwrap() > 0);
        {
            let _slot = node.jobs.acquire().await?;
            node.sync_instances.store(true, Ordering::Release);
            for refresh in [false, true] {
                let pending = node
                    .service_call("services", json!({"refresh":refresh}))
                    .await?;
                assert_eq!(pending["version"], 0);
                assert_eq!(pending["items"], json!([]));
                assert_eq!(pending["control"], false);
                assert_eq!(
                    pending["warning_presentation"]["key"],
                    "server.services.busy"
                );
                assert!(!source_complete(&pending, false) && !source_complete(&pending, true));
                assert_eq!(
                    pending["sources"]["docker"]["at"],
                    committed["sources"]["docker"]["at"]
                );
            }
            for refusal in [
                node.service_call("services", json!({"boot":true})).await,
                node.service_call(
                    "service-control",
                    json!({"id":"docker:shop","action":"stop"}),
                )
                .await,
            ] {
                assert_eq!(
                    refusal.unwrap_err().downcast_ref::<crate::problem::Busy>(),
                    Some(&crate::problem::Busy::Project)
                );
            }
            assert!(node.service("docker:shop").await?.running);
            assert!(node.services.sources.read().await.complete(true));
            node.sync_instances.store(false, Ordering::Release);
        }
        assert_eq!(node.service_call("services", json!({})).await?, committed);
        Ok(())
    }

    #[test]
    fn route_hints_include_offline_bindings_and_enabled_grants_only() -> Result<()> {
        use crate::node_routes::{Kind, tests::example};
        let home = tempfile::tempdir()?;
        let root = home.path();
        let network = || json!({"enabled":["network"]});
        let routes = || json!({"enabled":["network","route-targets"]});
        assert_eq!(
            route_hints(root, || panic!("no policy read needed")),
            (Some(BTreeSet::new()), false)
        );
        let mut offline = example(Kind::Http, "reports.test", "/", 8080, 0);
        offline.enabled = false;
        offline.editor = None;
        offline.instance = "@http:systemd:reports.service".into();
        let mut parked = offline.clone();
        parked.host = "disabled.test".into();
        parked.instance = "@http:systemd:parked.service".into();
        let mut table = BTreeMap::from([
            (offline.host.clone(), offline),
            (format!("~{}", parked.host), parked),
        ]);
        let file = root.join("routes.json");
        std::fs::write(&file, serde_json::to_vec(&table)?)?;
        let direct = BTreeSet::from(["reports.service".to_owned()]);
        assert_eq!(route_hints(root, network), (Some(direct.clone()), true));
        assert!(route_hints(root, || json!({"enabled":[]})).0.is_none());
        let mut rule = example(Kind::Http, "grant.test", "/", 8080, 0);
        let id = uuid::Uuid::new_v4().to_string();
        rule.editor.as_mut().unwrap().spec.target = format!("grant:{id}");
        rule.enabled = false;
        let key = rule.instance.clone();
        table.insert(key.clone(), rule);
        std::fs::write(&file, serde_json::to_vec(&table)?)?;
        assert!(route_hints(root, routes).0.is_none());
        let granted = json!({(id.clone()):{
            "id":id,"target":"systemd:billing.service","protocol":"tcp","port":8080,
            "listen":29123,"group":"/system.slice/billing.service","container":null,
            "executable":"d".repeat(64),"xray":false
        }});
        crate::util::write_atomic(
            &root.join("route-grants.json"),
            serde_json::to_vec(&granted)?,
            0o600,
        )?;
        assert!(route_hints(root, network).0.is_none());
        assert_eq!(
            route_hints(root, routes).0,
            Some(BTreeSet::from([
                "billing.service".to_owned(),
                "reports.service".to_owned()
            ]))
        );
        table
            .get_mut(&key)
            .unwrap()
            .editor
            .as_mut()
            .unwrap()
            .spec
            .enabled = false;
        std::fs::write(&file, serde_json::to_vec(&table)?)?;
        assert_eq!(route_hints(root, network), (Some(direct), true));
        assert!(checked_route_units(BTreeSet::from(["../reports.service".to_owned()])).is_none());
        assert!(
            checked_route_units((0..129).map(|id| format!("unit-{id}.service")).collect())
                .is_none()
        );
        Ok(())
    }

    #[tokio::test]
    async fn unknown_route_hints_preserve_reconciliation_but_known_empty_hints_are_quiet()
    -> Result<()> {
        let (_home, node, listener) = inventory_node()?;
        node.db.save("custom-routes", &true).await?;
        for (reply, expected) in [
            (json!({"data":[]}), true),
            (
                json!({"data":[],"system_states":true,"systemd_routes":null}),
                true,
            ),
            (
                json!({"data":[],"system_states":true,"systemd_routes":["../service"]}),
                true,
            ),
            (
                json!({"data":[],"system_states":true,"systemd_routes":[]}),
                false,
            ),
        ] {
            exchange(
                &listener,
                &node,
                Refresh::FULL,
                vec![
                    (json!({"op":"system_units"}), reply),
                    (json!({"op":"inventory"}), json!({"data":[]})),
                ],
            )
            .await?;
            let now = Instant::now();
            let mut schedule = Discovery::new(now);
            assert!(schedule.due(now, false).files);
            schedule.cgroup(
                now,
                inotify::EventMask::CREATE,
                Some("sample.service"),
                &node.services,
            );
            let work = schedule.due(now + COALESCE, false);
            assert!(work.systemd && !work.docker && !work.files);
            assert_eq!(work.routes, expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_lost_first_route_save_overrides_a_cached_negative_without_replaying_the_write()
    -> Result<()> {
        let (_home, node, listener) = inventory_node()?;
        let request = json!({
            "request_id":uuid::Uuid::new_v4(),"host":"reports.test",
            "kind":"http","target":"systemd:reports.service","port":8080,"enabled":true
        });
        let peer = async {
            respond(&listener, "has_custom_routes", json!(false)).await?;
            let (mut socket, _) = listener.accept().await?;
            let task: Task = serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
            assert!(matches!(task, Task::Network { action, .. } if action == "route-save"));
            // The marker must already be durable before the executor can
            // commit the first binding and lose its response.
            assert_eq!(node.db.load::<bool>("custom-routes").await?, Some(true));
            drop(socket);
            respond(&listener, "refresh_routes", json!({})).await
        };
        let check = async {
            assert!(
                !node
                    .has_custom_routes(Instant::now() + ROUTE_LOOKUP)
                    .await?
            );
            let error = node.call("route-save", request.clone()).await.unwrap_err();
            assert!(error.is::<crate::broker::MissingMutationReply>());
            assert!(node.services.needs_refresh());
            assert_eq!(node.services.retained_routes.get(), Some(&false));
            let same = node.call("route-save", request).await.unwrap_err();
            assert!(same.is::<crate::broker::MissingMutationReply>());
            assert!(node.refresh_routes().await?);
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(peer, check)
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn retained_routes_with_no_apps_are_checked_once_only_when_hints_are_unknown()
    -> Result<()> {
        for (snapshot, retained) in [
            (json!({"data":[]}), Some(true)),
            (
                json!({"data":[],"system_states":true,"systemd_routes":null}),
                Some(true),
            ),
            (
                json!({"data":{"items":[],"partial":true},"system_states":true,"systemd_routes":[]}),
                Some(true),
            ),
            (json!({"data":[]}), Some(false)),
            (
                json!({"data":[],"system_states":true,"systemd_routes":[]}),
                None,
            ),
        ] {
            let (_home, node, listener) = inventory_node()?;
            // No applications, no custom-routes key, no initial discovery.
            assert!(tokio::time::timeout(Duration::from_secs(1), node.refresh_routes()).await??);
            exchange(
                &listener,
                &node,
                Refresh::FULL,
                vec![
                    (json!({"op":"system_units"}), snapshot),
                    (json!({"op":"inventory"}), json!({"data":[]})),
                ],
            )
            .await?;
            let peer = async {
                if let Some(found) = retained {
                    respond(&listener, "has_custom_routes", json!(found)).await?;
                    if found {
                        respond(&listener, "refresh_routes", json!({})).await?;
                        respond(&listener, "refresh_routes", json!({})).await?;
                    }
                }
                Ok::<_, anyhow::Error>(())
            };
            let check = async {
                assert!(node.refresh_routes().await?);
                assert!(node.refresh_routes().await?);
                Ok::<_, anyhow::Error>(())
            };
            tokio::time::timeout(Duration::from_secs(4), async {
                tokio::try_join!(peer, check)
            })
            .await??;
            assert_eq!(node.services.retained_routes.get().copied(), retained);
        }
        Ok(())
    }

    #[tokio::test]
    async fn docker_bindings_and_pending_refresh_survive_an_empty_panel_database() -> Result<()> {
        use crate::node_routes::{Kind, tests::example};
        for case in ["http", "tcp", "parked", "marker"] {
            let (home, node, listener) = inventory_node()?;
            let root = home.path();
            if case == "marker" {
                std::fs::write(root.join(crate::routes::REFRESH), b"1")?;
            } else {
                let mut route = example(Kind::Http, "front.test", "/", 8080, 0);
                route.editor = None;
                route.enabled = false;
                route.tcp = case == "tcp";
                let kind = if route.tcp { "tcp" } else { "http" };
                route.instance = format!("@{kind}:docker:front");
                let slot = if case == "parked" {
                    "~front.test"
                } else {
                    "front.test"
                };
                std::fs::write(root.join("routes.json"), json!({(slot):route}).to_string())?;
            }
            let (names, refresh) = route_hints(root, || json!({"enabled":[]}));
            assert_eq!(names, Some(BTreeSet::new()));
            assert_eq!(refresh, case != "parked");
            let snapshot = json!({"data":[],"system_states":true,
                "systemd_routes":names,"reconcile_routes":refresh});
            let docker = Refresh::event("docker-front.scope").unwrap();
            for scope in [Refresh::FULL, docker] {
                let mut calls = Vec::new();
                if scope.systemd {
                    calls.push((json!({"op":"system_units"}), snapshot.clone()));
                }
                calls.push((json!({"op":"inventory"}), json!({"data":[]})));
                exchange(&listener, &node, scope, calls).await?;
                assert!(scope.routes);
                assert_eq!(node.services.route_interest(None), Some(refresh));
                assert_eq!(
                    node.services.route_interest(Some("unrelated.service")),
                    Some(false)
                );
                let peer = async {
                    if refresh {
                        respond(&listener, "refresh_routes", json!({})).await?;
                    }
                    Ok::<_, anyhow::Error>(())
                };
                let (_, ready) = tokio::time::timeout(Duration::from_secs(3), async {
                    tokio::try_join!(peer, node.refresh_routes())
                })
                .await??;
                assert!(ready);
                assert!(node.services.retained_routes.get().is_none());
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn starting_an_offline_external_http_service_refreshes_only_its_route_events()
    -> Result<()> {
        let (home, node, listener) = inventory_node()?;
        let slice = home.path().join("slice");
        std::fs::create_dir(&slice)?;
        let rows = |running: bool| {
            json!([
                {"unit":"reports.service","load":"loaded","active":if running {"active"} else {"inactive"},
                 "sub":if running {"running"}else{"dead"}},
                {"unit":"unrelated.service","load":"loaded","active":"active","sub":"running"}
            ])
        };
        let peer = async {
            let mut socket = operation(&listener, "system_units").await?;
            let initial = json!({"data":rows(false),"system_states":true,"systemd_routes":["reports.service"]});
            broker::write_packet(&mut socket, &serde_json::to_vec(&initial)?).await?;
            respond(&listener, "inventory", json!([])).await?;
            // External rules are also relevant after a reinstall without
            // a panel database, when no app owns the disabled HTTP endpoint.
            respond(&listener, "refresh_routes", json!({})).await?;
            let status = node.service_call("services", json!({})).await?;
            assert!(!status.to_string().contains("systemd_routes"));
            assert!(!node.service("systemd:reports.service").await?.running);
            std::fs::create_dir(slice.join("unrelated.service"))?;
            respond(&listener, "system_states", rows(false)).await?;
            assert!(
                tokio::time::timeout(Duration::from_millis(200), listener.accept())
                    .await
                    .is_err()
            );
            std::fs::create_dir(slice.join("reports.service"))?;
            respond(&listener, "system_states", rows(true)).await?;
            respond(&listener, "refresh_routes", json!({})).await?;
            assert!(node.service("systemd:reports.service").await?.running);
            assert_eq!(
                node.services.route_interest(Some("unrelated.service")),
                Some(false)
            );
            node.services.invalidate();
            assert_eq!(node.services.route_interest(Some("reports.service")), None);
            Ok::<_, anyhow::Error>(())
        };
        tokio::select! {
            _ = node.discover_from(&slice) => panic!("discovery ended early"),
            result = tokio::time::timeout(Duration::from_secs(8), peer) => result??,
        }
        Ok(())
    }

    #[tokio::test]
    async fn interrupted_startup_keeps_the_index_pending_and_resumes_only_unverified_manifests()
    -> Result<()> {
        use crate::deploy::{Deployment, Runtime};
        use tokio::io::AsyncReadExt;
        let item = |name: &str| -> Result<Deployment> {
            Ok(Deployment {
                config: serde_json::from_value(json!({
                    "project":"site", "instance":name,"method":"docker","port":8088,
                    "source":"arivo-test:local"
                }))?,
                runtime: Runtime {
                    targets: vec![format!("docker:{name}")],
                    ..Default::default()
                },
            })
        };
        let first = item("a")?;
        let second = item("b")?;
        let index = json!({"site:a":first.fingerprint()?, "site:b":second.fingerprint()?});
        for held in ["deployment_index", "read_deployment"] {
            let (_home, node, listener) = fresh_node()?;
            let peer = async {
                if held == "read_deployment" {
                    respond(&listener, "deployment_index", index.clone()).await?;
                    respond(&listener, "read_deployment", json!(first)).await?;
                }
                let mut socket = operation(&listener, held).await?;
                assert_eq!(socket.read(&mut [0u8; 1]).await?, 0);
                Ok::<_, anyhow::Error>(())
            };
            let until = Instant::now() + Duration::from_millis(450);
            let (response, error) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(peer, node.inventory_until(None, until))
            })
            .await?;
            response?;
            assert_eq!(crate::problem::code(&error.unwrap_err()), "missing_reply");
            assert!(node.services.lock.try_lock().is_ok());
            assert!(node.background_sync.try_lock().is_ok());
            assert_eq!(node.jobs.available_permits(), 1);
            assert!(node.sync_instances.load(Ordering::Acquire));
            assert_eq!(node.metrics.inventory_version.load(Ordering::Acquire), 0);
            assert!(node.services.all.read().await.is_empty());
            assert_eq!(
                node.db
                    .load::<Deployment>("instance:site:a")
                    .await?
                    .is_some(),
                held == "read_deployment"
            );
            assert!(
                node.db
                    .load::<Deployment>("instance:site:b")
                    .await?
                    .is_none()
            );
            assert!(!tokio::time::timeout(Duration::from_secs(1), node.refresh_routes()).await??);
            assert!(
                tokio::time::timeout(Duration::from_millis(20), listener.accept())
                    .await
                    .is_err()
            );
            // A normal services request must retry an uninitialised cache,
            // reconciling receipts rather than replaying a deployment.
            let recovery = async {
                respond(&listener, "deployment_index", index.clone()).await?;
                if held == "deployment_index" {
                    respond(&listener, "read_deployment", json!(first)).await?;
                }
                respond(&listener, "read_deployment", json!(second)).await?;
                respond(&listener, "system_units", json!([])).await?;
                respond(
                    &listener,
                    "inventory",
                    json!([
                        {"name":"a","container":"a".repeat(64),"state":"running"},
                        {"name":"b","container":"b".repeat(64),"state":"running"}
                    ]),
                )
                .await
            };
            let (_, result) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::try_join!(recovery, node.service_call("services", json!({})))
            })
            .await??;
            assert!(!node.sync_instances.load(Ordering::Acquire));
            assert_eq!(result["items"][0]["managed_by"], "site:a");
            assert_eq!(result["items"][1]["managed_by"], "site:b");
        }
        Ok(())
    }

    #[tokio::test]
    async fn busy_first_discovery_recovers_with_or_without_a_reader() -> Result<()> {
        for reader in [false, true] {
            let (home, node, listener) = fresh_node()?;
            let slice = home.path().join("slice");
            std::fs::create_dir(&slice)?;
            node.db.save("custom-routes", &true).await?;
            let peer = async {
                let mut socket = operation(&listener, "deployment_index").await?;
                let busy = crate::problem::executor_reply(&crate::problem::Busy::Project.into());
                broker::write_packet(&mut socket, &serde_json::to_vec(&busy)?).await?;
                // No immediate second request from route discovery.
                assert!(
                    tokio::time::timeout(Duration::from_secs(1), listener.accept())
                        .await
                        .is_err()
                );
                assert_eq!(node.metrics.inventory_version.load(Ordering::Acquire), 0);
                let recovered = async {
                    respond(&listener, "deployment_index", json!({})).await?;
                    respond(&listener, "system_units", json!([])).await?;
                    respond(
                        &listener,
                        "inventory",
                        json!([
                            {"name":"worker","container":"c".repeat(64),"state":"running"}
                        ]),
                    )
                    .await?;
                    respond(&listener, "refresh_routes", json!({})).await
                };
                let request = async {
                    if reader {
                        node.service_call("services", json!({})).await?;
                    }
                    Ok::<_, anyhow::Error>(())
                };
                tokio::try_join!(recovered, request)?;
                assert!(node.service("docker:worker").await?.running);
                assert!(node.services.sources.read().await.complete(true));
                Ok::<_, anyhow::Error>(())
            };
            tokio::select! {
                _ = node.discover_from(&slice) => panic!("discovery ended early"),
                result = tokio::time::timeout(Duration::from_secs(10), peer) => result??,
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn busy_rescan_does_not_drop_the_only_route_notification() -> Result<()> {
        let (home, node, listener) = inventory_node()?;
        let slice = home.path().join("slice");
        std::fs::create_dir(&slice)?;
        node.db.save("custom-routes", &true).await?;
        let peer = async {
            respond(&listener, "system_units", json!([])).await?;
            respond(&listener, "inventory", json!([])).await?;
            respond(&listener, "refresh_routes", json!({})).await?;
            assert_ne!(node.metrics.inventory_version.load(Ordering::Acquire), 0);
            let writing = node.jobs.try_acquire()?;
            node.sync_instances.store(true, Ordering::Release);
            std::fs::create_dir(slice.join("docker-example.scope"))?;
            assert!(
                tokio::time::timeout(COALESCE + Duration::from_millis(650), listener.accept())
                    .await
                    .is_err()
            );
            // The unrelated write finishes with no additional event.
            node.sync_instances.store(false, Ordering::Release);
            drop(writing);
            respond(&listener, "refresh_routes", json!({})).await
        };
        tokio::select! {
            _=node.discover_from(&slice)=>panic!("discovery ended early"),
            result=tokio::time::timeout(Duration::from_secs(8),peer)=>result??,
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_delayed_reader_consumes_the_dirty_notification_without_a_second_scan() -> Result<()>
    {
        let (home, node, listener) = inventory_node()?;
        let slice = home.path().join("slice");
        std::fs::create_dir(&slice)?;
        let peer = async {
            respond(&listener, "system_units", json!([])).await?;
            respond(&listener, "inventory", json!([])).await?;
            respond(&listener, "has_custom_routes", json!(false)).await?;
            while node.metrics.inventory_version.load(Ordering::Acquire) == 0 {
                tokio::task::yield_now().await;
            }
            node.services.invalidate();
            let slow = async {
                let mut socket = operation(&listener, "system_units").await?;
                tokio::time::sleep(COALESCE + Duration::from_millis(200)).await;
                broker::write_packet(&mut socket, br#"{"data":[]}"#).await?;
                respond(
                    &listener,
                    "inventory",
                    json!([
                        {"name":"fresh","container":"b".repeat(64),"state":"running"}
                    ]),
                )
                .await
            };
            let (_, result) = tokio::try_join!(slow, node.service_call("services", json!({})))?;
            assert_eq!(result["items"][0]["id"], "docker:fresh");
            assert!(!node.services.needs_refresh());
            assert!(
                tokio::time::timeout(COALESCE + Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
            // A real subsequent event must still read the current state.
            std::fs::create_dir(slice.join("docker-change.scope"))?;
            respond(&listener, "inventory", json!([])).await?;
            while node.service("docker:fresh").await.is_ok() {
                tokio::task::yield_now().await;
            }
            Ok::<_, anyhow::Error>(())
        };
        tokio::select! {
            _ = node.discover_from(&slice) => panic!("discovery ended early"),
            result = tokio::time::timeout(Duration::from_secs(12), peer) => result??,
        }
        Ok(())
    }

    #[tokio::test]
    async fn lookup_deadline_drops_the_socket_without_caching_a_negative_answer() -> Result<()> {
        use tokio::io::AsyncReadExt;
        let (_home, node, listener) = inventory_node()?;
        let peer = async {
            let mut stalled = operation(&listener, "has_custom_routes").await?;
            assert_eq!(stalled.read(&mut [0u8; 1]).await?, 0);
            let mut current = operation(&listener, "has_custom_routes").await?;
            broker::write_packet(&mut current, br#"{"data":true}"#).await
        };
        let check = async {
            let deadline = Instant::now() + Duration::from_millis(250);
            assert!(node.has_custom_routes(deadline).await.is_err());
            assert!(node.services.retained_routes.get().is_none());
            assert!(
                node.has_custom_routes(Instant::now() + ROUTE_LOOKUP)
                    .await?
            );
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(peer, check)
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn route_reads_and_reconciliation_never_block_discovery_or_overlap() -> Result<()> {
        let (home, node, listener) = inventory_node()?;
        let slice = home.path().join("slice");
        std::fs::create_dir(&slice)?;
        let item = crate::deploy::Deployment {
            config: serde_json::from_value(json!({
                "project":"site", "instance":"prod", "method":"docker", "port":8088,
                "source":"arivo-test:local"
            }))?,
            runtime: Default::default(),
        };
        node.db.save("instance:site:prod", &item).await?;
        let peer = async {
            let mut full = operation(&listener, "system_units").await?;
            broker::write_packet(&mut full, br#"{"data":[],"system_states":true}"#).await?;
            let mut docker = operation(&listener, "inventory").await?;
            broker::write_packet(&mut docker, br#"{"data":[]}"#).await?;
            let mut lookup = operation(&listener, "has_custom_routes").await?;
            assert!(node.services.lock.try_lock().is_ok());
            // Exercise the real inotify stream against an isolated directory.
            std::fs::create_dir(slice.join("sample.service"))?;
            let mut states = operation(&listener, "system_states").await?;
            let reply = json!({"data":[{"unit":"sample.service","load":"loaded","active":"active","sub":"running"}]});
            broker::write_packet(&mut states, &serde_json::to_vec(&reply)?).await?;
            broker::write_packet(&mut lookup, br#"{"data":true}"#).await?;
            let mut routes = operation(&listener, "refresh_routes").await?;
            assert!(node.service("systemd:sample.service").await?.running);
            assert!(node.services.lock.try_lock().is_ok());
            for id in ["a", "b"] {
                std::fs::create_dir(slice.join(format!("docker-{id}.scope")))?;
                let mut next = operation(&listener, "inventory").await?;
                let reply =
                    json!({"data":[{"name":"web","container":id.repeat(64),"state":"running"}]});
                broker::write_packet(&mut next, &serde_json::to_vec(&reply)?).await?;
            }
            // Both changes must be published before the old route request
            // completes, and must coalesce into exactly one later check.
            while node
                .service("docker:web")
                .await
                .ok()
                .and_then(|row| row.docker)
                .is_none_or(|d| d["id"] != "b".repeat(64))
            {
                tokio::task::yield_now().await;
            }
            assert!(
                tokio::time::timeout(Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
            broker::write_packet(&mut routes, br#"{"data":{}}"#).await?;
            let mut fresh = operation(&listener, "refresh_routes").await?;
            broker::write_packet(&mut fresh, br#"{"data":{}}"#).await?;
            assert!(
                tokio::time::timeout(COALESCE + Duration::from_millis(100), listener.accept())
                    .await
                    .is_err()
            );
            Ok::<_, anyhow::Error>(())
        };
        tokio::select! {
            _ = node.discover_from(&slice) => panic!("discovery ended early"),
            result = tokio::time::timeout(Duration::from_secs(15), peer) => result??,
        }
        Ok(())
    }

    async fn exchange(
        listener: &tokio::net::UnixListener,
        node: &Node,
        scope: Refresh,
        calls: Vec<(Value, Value)>,
    ) -> Result<()> {
        let peer = async {
            for (expected, reply) in calls {
                let (mut socket, _) = listener.accept().await?;
                let actual: Value =
                    serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
                assert_eq!(actual, expected);
                if !reply.is_null() {
                    broker::write_packet(&mut socket, &serde_json::to_vec(&reply)?).await?;
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(peer, node.refresh_inventory(scope))
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn service_events_keep_live_state_without_docker_work_or_reusing_container_grants()
    -> Result<()> {
        let (_home, node, listener) = inventory_node()?;
        let app = "arivo-0123456789abcdef.service";
        let systemd = Refresh::event("sample.service").unwrap();
        let docker = Refresh::event("docker-id.scope").unwrap();
        assert!(docker.docker && docker.routes && !docker.systemd);
        let daemon = Refresh::event("docker.service").unwrap();
        let listing = json!({"op":"inventory","priority":["api"]});
        let active = json!({"op":"system_states","apps":[app]});
        let first = "a".repeat(64);
        let next = "b".repeat(64);
        let policy = json!({"docker:api":{"manage":true,"monitor":true},"systemd:sample.service":{"monitor":true}});
        node.db.save("monitored", &policy).await?;
        exchange(&listener, &node, Refresh::FULL, vec![
            (json!({"op":"system_units"}),json!({"system_states":true,"data":[
                {"unit":app,"load":"loaded","active":"inactive","sub":"dead","autostart":"disabled"},
                {"unit":"sample.service","load":"loaded","active":"active","sub":"running","autostart":"enabled"}
            ]})),
            (listing.clone(),json!({"data":[{"name":"api","container":first,"state":"running","manage":true}]}))
        ]).await?;
        let original = node.service("docker:api").await?;
        assert!(original.running && original.policy.manage);
        node.services.sources.write().await.docker.at = Some(1234);
        // The socket fixture would reject a full systemd, Docker or route
        // request here. Each response still updates a monitored unit.
        for running in [true, false, true, false] {
            let before = node.service("systemd:sample.service").await?.running;
            let version = node.metrics.inventory_version.load(Ordering::Acquire);
            node.services.sources.write().await.systemd.at = Some(1);
            let (state, sub) = if running {
                ("active", "running")
            } else {
                ("inactive", "dead")
            };
            exchange(
                &listener,
                &node,
                systemd,
                vec![(
                    active.clone(),
                    json!({"data":[
                        {"unit":app,"load":"loaded","active":"inactive","sub":"dead"},
                        {"unit":"sample.service","load":"loaded","active":state,"sub":sub}
                    ]}),
                )],
            )
            .await?;
            let service = node.service("systemd:sample.service").await?;
            assert_ne!(node.services.sources.read().await.systemd.at, Some(1));
            assert_eq!(
                node.metrics.inventory_version.load(Ordering::Acquire),
                version + u64::from(before != running)
            );
            assert_eq!(service.running, running);
            assert_eq!(service.autostart, "enabled");
            assert!(service.policy.monitor);
            assert_eq!(
                node.service(&format!("systemd:{app}")).await?.autostart,
                "disabled"
            );
            assert!(node.service("docker:api").await? == original);
            assert_eq!(node.services.sources.read().await.docker.at, Some(1234));
            let targets = node.metrics.targets.read().await;
            assert!(targets.iter().any(|t| t.id == "docker:api" && t.record));
            assert_eq!(
                targets.iter().any(|t| t.id == service.id && t.record),
                running
            );
        }
        exchange(
            &listener,
            &node,
            docker,
            vec![(
                listing.clone(),
                json!({"data":[{"name":"api","container":next,"state":"exited","manage":false}]}),
            )],
        )
        .await?;
        let replacement = node.service("docker:api").await?;
        assert!(!replacement.running && !replacement.policy.manage);
        assert_eq!(replacement.docker.unwrap()["id"], next);
        assert!(
            node.log_target(&format!("docker:api@{first}"))
                .await
                .is_err()
        );
        assert!(
            node.service_call(
                "service-control",
                json!({"id":"docker:api","container":first,"action":"start"})
            )
            .await
            .is_err()
        );
        assert_eq!(
            node.service("systemd:sample.service").await?.autostart,
            "enabled"
        );
        exchange(&listener, &node, daemon, vec![
            (active, json!({"data":[{"unit":app,"load":"loaded","active":"active","sub":"running"}]})),
            (listing, json!({"data":[]}))
        ]).await?;
        assert!(node.service("docker:api").await.is_err());
        assert!(node.service(&format!("systemd:{app}")).await?.running);
        assert!(
            !node
                .metrics
                .targets
                .read()
                .await
                .iter()
                .any(|t| t.id == "docker:api")
        );
        Ok(())
    }

    #[tokio::test]
    async fn legacy_executor_never_receives_unadvertised_requests_and_downgrade_falls_back_once()
    -> Result<()> {
        let (_home, node, listener) = inventory_node()?;
        let state = Refresh::event("ordinary.service").unwrap();
        let units = json!({"op":"system_units"});
        let states = json!({"op":"system_states","apps":[]});
        let legacy = json!({"data":[]});
        let modern = json!({"data":[],"system_states":true});
        let docker = (json!({"op":"inventory"}), legacy.clone());
        exchange(
            &listener,
            &node,
            Refresh::FULL,
            vec![(units.clone(), legacy.clone()), docker.clone()],
        )
        .await?;
        for reply in [legacy.clone(), modern.clone()] {
            exchange(&listener, &node, state, vec![(units.clone(), reply)]).await?;
        }
        exchange(
            &listener,
            &node,
            state,
            vec![(states.clone(), Value::Null), (units.clone(), legacy)],
        )
        .await?;
        exchange(
            &listener,
            &node,
            state,
            vec![(units.clone(), modern.clone())],
        )
        .await?;
        // Static data has its own expiry, independent of successful state-only reads.
        node.services.lock.lock().await.as_mut().unwrap().until = Instant::now();
        exchange(
            &listener,
            &node,
            state,
            vec![(units.clone(), modern.clone())],
        )
        .await?;
        exchange(
            &listener,
            &node,
            state,
            vec![(states, json!({"data":{"partial":true,"items":[]}}))],
        )
        .await?;
        assert!(!node.services.sources.read().await.systemd.complete);
        assert!(node.services.lock.lock().await.is_none());
        exchange(
            &listener,
            &node,
            state,
            vec![(units.clone(), modern.clone())],
        )
        .await?;
        assert!(node.services.sources.read().await.complete(true));
        drop(node.services.changing());
        assert!(node.services.needs_refresh());
        exchange(&listener, &node, state, vec![(units, modern), docker]).await?;
        assert!(!node.services.needs_refresh());
        Ok(())
    }

    #[tokio::test]
    async fn incomplete_inventory_does_not_authorize_an_operation_or_become_fresh_on_another_event()
    -> Result<()> {
        let (_home, node, listener) = inventory_node()?;
        let units = json!({"op":"system_units"});
        let inventory = json!({"op":"inventory"});
        let row = json!({"name":"api","container":"d".repeat(64),"state":"running"});
        for data in [
            json!({"items":[row],"partial":true}),
            json!([row, row]),
            json!([row,{"name":"other","container":"d".repeat(64),"state":"running"}]),
            json!([row,{"name":"other","container":"short","state":"exited"}]),
        ] {
            exchange(
                &listener,
                &node,
                Refresh::FULL,
                vec![
                    (units.clone(), json!({"data":[]})),
                    (inventory.clone(), json!({"data":data})),
                ],
            )
            .await?;
            assert!(!node.services.sources.read().await.docker.complete);
            let err = node
                .service_call(
                    "service-control",
                    json!({"id":"docker:api","action":"stop"}),
                )
                .await
                .unwrap_err();
            assert_eq!(
                crate::problem::presentation(&err).unwrap().key,
                "server.ops.partial"
            );
            exchange(
                &listener,
                &node,
                Refresh::event("other.service").unwrap(),
                vec![(units.clone(), json!({"data":[]}))],
            )
            .await?;
            assert!(!node.services.sources.read().await.docker.complete);
        }
        exchange(
            &listener,
            &node,
            Refresh::FULL,
            vec![(units, Value::Null), (inventory, Value::Null)],
        )
        .await?;
        let sources = node.services.sources.read().await;
        assert!(!sources.systemd.available && !sources.docker.available && !sources.complete(true));
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_and_superseded_reads_cannot_publish_half_a_snapshot() -> Result<()> {
        let (_home, node, listener) = inventory_node()?;
        let before = json!({"data":[{"name":"api","container":"f".repeat(64),"state":"running"}]});
        exchange(
            &listener,
            &node,
            Refresh::FULL,
            vec![
                (
                    json!({"op":"system_units"}),
                    json!({"data":[], "system_states":true}),
                ),
                (json!({"op":"inventory"}), before),
            ],
        )
        .await?;
        let version = node.metrics.inventory_version.load(Ordering::Acquire);
        let original = node.metrics.discovery.read().await.clone();
        let docker = Refresh::event("docker-id.scope").unwrap();
        {
            let _publishing = node.metrics.discovery.write().await;
            let reply = async {
                let (mut socket, _) = listener.accept().await?;
                let request = broker::read_packet(&mut socket).await?;
                assert!(matches!(
                    serde_json::from_slice::<Task>(&request)?,
                    Task::Inventory { .. }
                ));
                broker::write_packet(&mut socket, br#"{"data":[]}"#).await?;
                while node.services.all.try_read().is_ok() {
                    tokio::task::yield_now().await;
                }
                Ok::<_, anyhow::Error>(())
            };
            tokio::select! {
                result = node.refresh_inventory(docker) => panic!("read completed while publication was blocked: {result:?}"),
                ready = tokio::time::timeout(Duration::from_secs(5),reply) => ready??,
            }
        }
        assert!(node.service("docker:api").await?.running);
        assert_eq!(node.metrics.targets.read().await.len(), 1);
        assert!(node.services.lock.lock().await.is_none());
        for interrupted in [true, false] {
            let stale = async {
                let (mut socket, _) = listener.accept().await?;
                let _ = broker::read_packet(&mut socket).await?;
                if interrupted {
                    node.sync_instances.store(true, Ordering::Release);
                } else {
                    node.services.invalidate();
                }
                broker::write_packet(&mut socket, br#"{"data":[]}"#).await
            };
            let (reply, result) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(stale, node.refresh_inventory(docker))
            })
            .await?;
            reply?;
            assert!(result.is_err());
            assert_eq!(node.services.needs_refresh(), !interrupted);
            assert_eq!(node.sync_instances.load(Ordering::Acquire), interrupted);
            assert!(node.service("docker:api").await?.running);
            assert_eq!(
                node.metrics.inventory_version.load(Ordering::Acquire),
                version
            );
            assert_eq!(*node.metrics.discovery.read().await, original);
            node.sync_instances.store(false, Ordering::Release);
        }
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_implicit_reads_share_one_refresh_but_manual_refresh_is_forced() -> Result<()>
    {
        let (_home, node, listener) = inventory_node()?;
        let deployment = crate::deploy::Deployment {
            config: serde_json::from_value(json!({
                "project":"site", "instance":"prod", "method":"docker", "port":8088,
                "source":"arivo-test:local"
            }))?,
            runtime: Default::default(),
        };
        node.db.save("instance:site:prod", &deployment).await?;
        node.services.invalidate();
        let readers = async {
            tokio::try_join!(
                node.service_call("services", json!({})),
                node.project_call("projects", json!({})),
                crate::systemd::call(&node, "unit-info", json!({"id":"systemd:sample.service"})),
                node.refresh_if_needed(),
            )
        };
        let hold = node.services.lock.lock().await;
        tokio::pin!(readers);
        tokio::select! {
            biased;
            result = &mut readers => panic!("readers did not wait for snapshot: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        drop(hold);
        let peer = async {
            let units = json!({"data":[{"unit":"sample.service","load":"loaded","active":"active","sub":"running"}]});
            for (op, reply) in [
                ("system_units", units.clone()),
                ("inventory", json!({"data":[]})),
                ("systemd", json!({"data":{"available":true}})),
                ("system_units", units),
                ("inventory", json!({"data":[]})),
            ] {
                let (mut socket, _) = listener.accept().await?;
                let task: Value = serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
                assert_eq!(task["op"], op);
                broker::write_packet(&mut socket, &serde_json::to_vec(&reply)?).await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let calls = async {
            let (services, projects, details, _) = readers.await?;
            assert_eq!(services["items"][0]["id"], "systemd:sample.service");
            assert_eq!(projects[0]["project"], "site");
            assert_eq!(details["available"], true);
            assert!(!node.services.needs_refresh());
            node.service_call("services", json!({"refresh":true}))
                .await?;
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(calls, peer)
        })
        .await??;
        Ok(())
    }

    #[tokio::test]
    async fn silent_inventory_socket_closes_at_the_shared_deadline_and_releases_the_lock()
    -> Result<()> {
        use tokio::io::AsyncReadExt;
        for held in [
            "system_units",
            "system_states",
            "inventory",
            "docker_events",
        ] {
            let (_home, node, listener) = inventory_node()?;
            exchange(
                &listener,
                &node,
                Refresh::FULL,
                vec![
                    (
                        json!({"op":"system_units"}),
                        json!({"data":[],"system_states":true}),
                    ),
                    (json!({"op":"inventory"}), json!({"data":[]})),
                ],
            )
            .await?;
            let work = match held {
                "system_units" => Refresh::FULL,
                "system_states" => Refresh::event("sample.service").unwrap(),
                _ => Refresh::event("docker-x.scope").unwrap(),
            };
            let silent = async {
                if held == "docker_events" {
                    let (mut socket, _) = listener.accept().await?;
                    let task: Value =
                        serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
                    assert_eq!(task["op"], "inventory");
                    let reply = json!({"data":[{"name":"web","container":"a".repeat(64),"state":"running","engine":"local"}]});
                    broker::write_packet(&mut socket, &serde_json::to_vec(&reply)?).await?;
                }
                let (mut socket, _) = listener.accept().await?;
                let task: Value = serde_json::from_slice(&broker::read_packet(&mut socket).await?)?;
                assert_eq!(task["op"], held);
                // No reply. Dropping the timed-out client must close its IPC
                // stream and must not start a second, unbounded read.
                assert_eq!(socket.read(&mut [0u8; 1]).await?, 0);
                Ok::<_, anyhow::Error>(())
            };
            let deadline = Instant::now() + Duration::from_millis(350);
            tokio::time::timeout(Duration::from_secs(4), async {
                tokio::try_join!(silent, node.inventory_until(Some(work), deadline))
            })
            .await??;
            assert!(node.services.lock.try_lock().is_ok());
            assert!(
                tokio::time::timeout(Duration::from_millis(10), listener.accept())
                    .await
                    .is_err()
            );
            let sources = node.services.sources.read().await;
            if held == "docker_events" {
                assert!(sources.docker.complete && node.service("docker:web").await?.running);
            } else if held == "inventory" {
                assert!(!sources.docker.available && !sources.docker.complete);
            } else {
                assert!(!sources.systemd.available && !sources.systemd.complete);
            }
        }
        Ok(())
    }

    #[test]
    fn route_backoff_survives_managed_service_and_docker_restart_storms() {
        let mut start = Instant::now();
        let mut schedule = Discovery::new(start);
        assert!(schedule.due(start, false).routes);
        for delay in [2, 4, 8, 16, 32, 64, 120] {
            schedule.routed(start, false);
            let due = start + Duration::from_secs(delay);
            for second in 0..delay {
                let now = start + Duration::from_secs(second);
                schedule.queue(now, Refresh::event("docker-x.scope").unwrap());
                schedule.queue(
                    now,
                    Refresh::event("arivo-0123456789abcdef.service").unwrap(),
                );
                let work = schedule.due(now + COALESCE, false);
                assert!(work.systemd && work.docker && !work.routes);
                assert_eq!(schedule.retry, Some(due));
            }
            assert!(schedule.due(due, false).routes);
            start = due;
        }
        schedule.routed(start, true);
        schedule.queue(start, Refresh::event("docker.service").unwrap());
        assert!(schedule.due(start + COALESCE, false).routes);
    }

    #[test]
    fn bursts_coalesce_but_cannot_postpone_full_inventory_or_route_retry() {
        use inotify::EventMask;
        let start = Instant::now();
        let mut schedule = Discovery::new(start);
        assert_eq!(schedule.due(start, false), Refresh::FULL);
        schedule.routed(start, false);
        let tick = |millis| start + Duration::from_millis(millis);
        let state = Refresh::event("transient-1.service").unwrap();
        assert!(state.systemd && !state.docker && !state.files && !state.routes);
        assert!(Refresh::event("arivo-broker@27.service").is_none());
        assert!(Refresh::event("user.slice").is_none());
        for at in 0..750 {
            schedule.queue(tick(at), state);
            assert_eq!(schedule.deadline(), tick(750));
            assert_eq!(schedule.due(tick(at), false), Refresh::default());
        }
        assert_eq!(schedule.due(tick(750), false), state);
        assert_eq!(schedule.deadline(), tick(2000));
        let routes = schedule.due(tick(2000), false);
        assert!(routes.routes && !routes.files && !routes.systemd && !routes.docker);
        schedule.routed(tick(2000), false);
        assert_eq!(schedule.deadline(), tick(6000));
        schedule.routed(tick(6000), true);
        for second in 7..120 {
            let now = start + Duration::from_secs(second);
            schedule.queue(now, state);
            assert_eq!(schedule.due(now + COALESCE, false), state);
        }
        assert_eq!(schedule.deadline(), start + RECONCILE);
        assert_eq!(schedule.due(start + RECONCILE, false), Refresh::FULL);
        let next = start + RECONCILE;
        let inventory = Inventory::default();
        assert!(schedule.cgroup(next, EventMask::CREATE, Some("docker-id.scope"), &inventory));
        assert!(schedule.cgroup(next, EventMask::DELETE, Some("sample.service"), &inventory));
        assert_eq!(
            schedule.due(next + COALESCE, false),
            Refresh::event("docker.service").unwrap()
        );
        assert!(schedule.cgroup(next, EventMask::Q_OVERFLOW, None, &inventory));
        assert_eq!(schedule.due(next + COALESCE, false), Refresh::FULL);
        assert!(!schedule.cgroup(next, EventMask::IGNORED, None, &inventory));
        assert_eq!(schedule.due(next + COALESCE, false), Refresh::FULL);
        for invalidated in [false, true] {
            schedule.queue(next, Refresh::default());
            assert_eq!(
                schedule.due(next + COALESCE, invalidated),
                Refresh {
                    check: invalidated,
                    ..Default::default()
                }
            );
        }
    }

    #[tokio::test]
    async fn state_broker_limits_apps_and_never_promotes_a_truncated_list() -> Result<()> {
        let managed = "arivo-0123456789abcdef.service".to_owned();
        for rejected in [
            vec!["other.service".into()],
            vec!["arivo-0123456789abcdeg.service".into()],
            vec!["--help".into()],
            vec![managed.clone(); 2],
            vec![managed.clone(); MAX_UNITS + 1],
        ] {
            assert!(host_states(rejected).await.is_err());
        }
        assert!(Refresh::event(&managed).unwrap().routes);
        let rows = vec![
            json!({"unit":"sample.service","load":"loaded","active":"active","sub":"running"}),
        ];
        let clean = confirm_apps(rows.clone(), false).await?;
        assert!(clean.is_array());
        assert!(confirm_apps(rows.clone(), true).await?["partial"] == true);
        let excess = unit_reply(vec![rows[0].clone(); MAX_UNITS + 1], false)?;
        assert_eq!(excess["partial"], true);
        assert_eq!(excess["items"].as_array().unwrap().len(), MAX_UNITS);
        let oversized = unit_reply(vec![json!({"extra":".".repeat(broker::MAX_PACKET)})], false)?;
        assert_eq!(oversized, json!({"partial":true,"items":[]}));
        assert!(unit_rows(vec![rows[0].clone(), rows[0].clone()]).1);
        assert!(unit_rows(vec![json!({"unit":"sample.service","load":"loaded"})]).1);
        assert!(unit_rows(vec![Value::Null]).1);
        assert!(
            inventory_rows(json!({"items":[], "partial":false}))
                .unwrap()
                .1
        );
        assert!(inventory_rows(json!({"items":false})).is_none());
        Ok(())
    }

    #[tokio::test]
    async fn ssh_journal_failure_keeps_firewall_rows_and_is_not_an_empty_journal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("broker.sock");
        let db = crate::store::Store::open(&dir.path().join("db"))?;
        let node = Node::new(db, dir.path().to_owned(), Some(path.clone()));
        let listener = tokio::net::UnixListener::bind(path)?;
        let rows = json!([{"kind":"firewall","ts":1}]);
        for reply in [
            json!({"ssh_unavailable":true,"items":rows}),
            rows.clone(),
            json!([]),
        ] {
            let executor = async {
                let (mut client, _) = listener.accept().await?;
                let task: Task = serde_json::from_slice(&broker::read_packet(&mut client).await?)?;
                assert!(matches!(task, Task::Security));
                broker::write_packet(&mut client, &serde_json::to_vec(&json!({"data":reply}))?)
                    .await?;
                Ok::<_, anyhow::Error>(())
            };
            let (_, result) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::try_join!(executor, node.security())
            })
            .await??;
            assert_eq!(result["sources"], reply.is_array());
            assert_eq!(result["ssh_unavailable"], reply["ssh_unavailable"]);
            assert_eq!(
                result["items"],
                if reply.is_array() {
                    &reply
                } else {
                    &reply["items"]
                }
                .clone()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn private_apps_recover_discovery_once_without_hiding_new_route_saves() -> Result<()> {
        use crate::deploy::{Deployment, Runtime};
        use tokio::net::UnixListener;

        for retained in [true, false] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("broker.sock");
            let db = crate::store::Store::open(&dir.path().join("db"))?;
            let node = Node::new(db, dir.path().to_owned(), Some(path.clone()));
            node.sync_instances.store(false, Ordering::Release);
            // An empty server needs no extra broker request.
            assert!(node.refresh_routes().await?);
            let app = Deployment {
                config: serde_json::from_value(json!({
                    "project":"site", "instance":"prod", "method":"docker", "port":8088,
                    "source":"arivo-test:local"
                }))?,
                runtime: Runtime {
                    running: true,
                    ..Default::default()
                },
            };
            node.db.save("instance:site:prod", &app).await?;
            let listener = UnixListener::bind(&path)?;
            let check = async {
                let (mut client, _) = listener.accept().await?;
                let task: Task = serde_json::from_slice(&broker::read_packet(&mut client).await?)?;
                assert!(matches!(task, Task::HasCustomRoutes));
                broker::write_packet(&mut client, &serde_json::to_vec(&json!({"data":retained}))?)
                    .await?;
                for _ in 0..if retained { 2 } else { 1 } {
                    let (mut client, _) = listener.accept().await?;
                    let task: Task =
                        serde_json::from_slice(&broker::read_packet(&mut client).await?)?;
                    assert!(matches!(task, Task::RefreshRoutes));
                    broker::write_packet(&mut client, br#"{"data":{}}"#).await?;
                }
                Ok::<_, anyhow::Error>(())
            };
            let discover = async {
                assert!(node.refresh_routes().await?);
                assert!(node.refresh_routes().await?);
                if !retained {
                    node.db.save("custom-routes", &true).await?;
                    assert!(node.refresh_routes().await?);
                }
                Ok::<_, anyhow::Error>(())
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::try_join!(check, discover)
            })
            .await??;
        }
        Ok(())
    }

    #[test]
    fn discovery_summary_uses_engine_identity_and_only_projected_fields() {
        let unit = |name: &str, engine: Option<&str>, stack: &str| Service {
            kind: "docker".into(),
            id: format!("docker:{name}"),
            name: name.into(),
            stack: stack.into(),
            description: "not-public".into(),
            state: "running".into(),
            autostart: String::new(),
            running: true,
            managed_by: None,
            policy: Policy::default(),
            group: PathBuf::new(),
            docker: Some(json!({"engine":engine,"addresses":["internal"],
                "ports":[{"host":8080,"protocol":"tcp"},{"host":null}]})),
        };
        let report = discovered(
            &[
                unit("a", Some("host"), "shop"),
                unit("b", Some("host"), "shop"),
                unit("c", Some("other"), "shop"),
                unit("d", None, "shop"),
                unit("e", None, ""),
            ],
            &Sources::default(),
        );
        assert_eq!(report["groups"], 2);
        assert_eq!(report["standalone"], 1);
        assert_eq!(report["ungrouped"], 1);
        assert_eq!(report["containers"], 5);
        assert_eq!(report["ports"].as_array().unwrap().len(), 5);
        assert!(!report.to_string().contains("internal"));
        assert!(!report.to_string().contains("not-public"));
    }
    #[tokio::test]
    async fn source_state_is_independent_of_warning_text_and_deployment_targets() {
        let mut sources = Sources::default();
        for tag in ["en", "ru", "de"] {
            crate::language::resolve("panel",tag).scope(async {
                let mut both=json!({"warning":"untranslated","warning_presentation":sources.warning(true)});
                present("services",&mut both);
                let text=both["warning"].as_str().unwrap();
                assert!(text.contains("Docker") && text.contains("systemd") && !text.contains("L-"));
                assert!(text.contains(&Msg("server.services.empty_system").to_string()));
            }).await;
        }
        sources.systemd.observed(true);
        sources.docker.observed(false);
        assert!(sources.complete(false) && !sources.complete(true));
        assert!(unknown("docker:missing", None, &sources));
        assert!(!unknown("systemd:missing", None, &sources));
        for warning in ["", "systemd", "Docker", "unrelated"] {
            let inventory = json!({"sources":sources,"warning":warning});
            assert!(source_complete(&inventory, false));
            assert!(!source_complete(&inventory, true));
        }
        let mut inventory =
            json!({"sources":{"systemd":{"available":false,"complete":true}},"warning":""});
        assert!(!source_complete(&inventory, false));
        assert!(!source_complete(&inventory, true));
        inventory = json!({"warning":"Список Docker неполный. Для отсутствующих контейнеров состояние неизвестно"});
        assert!(source_complete(&inventory, false));
        assert!(!source_complete(&inventory, true));
        assert!(!source_complete(&json!({"warning":"unknown"}), true));
        assert!(source_complete(&json!({"warning":""}), true));
        sources.docker.observed(true);
        assert!(sources.complete(true) && sources.warning(true).is_none());
    }
    #[test]
    fn unloaded_app_requires_live_confirmation_before_offering_start() {
        let name = format!("{}.service", crate::runtime::workload_id("ui:nightly"));
        let target = format!("systemd:{name}");
        let mut rows = vec![];
        crate::systemd::merge_files(
            &mut rows,
            vec![
                json!({"unit_file":name,"state":"disabled"}),
                json!({"unit_file":"other.service","state":"disabled"}),
            ],
        );
        assert_eq!(unloaded_apps(&rows), vec![name.as_str()]);
        let observed = |rows: Vec<Value>| {
            let (all, _) = unit_rows(rows);
            let unit = all.iter().find(|r| r.id == target).unwrap();
            (
                unknown(&target, Some(unit), &Sources::default()),
                unit.running,
            )
        };
        assert_eq!(observed(rows.clone()), (true, false));
        for (load, active, sub, expected) in [
            ("loaded", "inactive", "dead", (false, false)),
            ("loaded", "active", "running", (false, true)),
            ("not-found", "inactive", "dead", (true, false)),
            ("loaded", "activating", "start", (true, false)),
        ] {
            let mut sample = rows.clone();
            confirm_units(
                &mut sample,
                &format!(
                    "Id=other.service\nLoadState=loaded\nActiveState=active\nSubState=running\n\nId={name}\nLoadState={load}\nActiveState={active}\nSubState={sub}\n"
                ),
            );
            assert_eq!(observed(sample), expected);
        }
        confirm_units(
            &mut rows,
            "Id=unrelated.service\nActiveState=inactive\nSubState=dead\n",
        );
        assert_eq!(observed(rows), (true, false));
    }
    #[tokio::test]
    async fn automatic_start_declines_an_unapproved_service_before_any_system_call() -> Result<()> {
        let root = tempfile::tempdir()?;
        let error = automatic_restart(root.path(), "systemd:fixture.service")
            .await
            .unwrap_err();
        assert_eq!(
            crate::problem::presentation(&error).unwrap().key,
            "server.ops.restart_right"
        );
        for (tag, part) in [
            ("en", "do not have permission"),
            ("ru", "Нет разрешения"),
            ("de", "keine Berechtigung"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    assert!(error.to_string().contains(part));
                })
                .await;
        }
        Ok(())
    }
}
