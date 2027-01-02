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
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Notify, RwLock};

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
    pub lock: Arc<Mutex<()>>,
    pub(crate) sources: Arc<RwLock<Sources>>,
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
    pub(crate) fn invalidate(&self) {
        self.invalidated.fetch_add(1, Ordering::AcqRel);
        self.refreshed.notify_one();
    }
    pub(crate) fn needs_refresh(&self) -> bool {
        self.invalidated.load(Ordering::Acquire) != 0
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

pub(crate) async fn host_units() -> Result<Value> {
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
    let mut rows: Vec<Value> = serde_json::from_slice(&raw)?;
    if let Ok(files) = broker::output(
        broker::program("/usr/bin/systemctl").args([
            "list-unit-files",
            "--no-pager",
            "--type=service",
            "--output=json",
        ]),
        12,
        1024 * 1024,
    )
    .await
        && let Ok(files) = serde_json::from_slice::<Vec<Value>>(&files)
    {
        crate::systemd::merge_files(&mut rows, files);
        // After disable --now systemd can unload the unit immediately. Its
        // file records autostart, not whether the application is running.
        // Ask for all such managed units at once and retain unknown on error.
        let names = unloaded_apps(&rows);
        if !names.is_empty()
            && let Ok(bytes) = broker::output(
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
    }
    Ok(Value::Array(rows))
}

fn unloaded_apps(rows: &[Value]) -> Vec<&str> {
    rows.iter()
        .take(2048)
        .filter(|r| r["sub"] == "not-loaded")
        .filter_map(|row| {
            let name = row["unit"].as_str()?;
            let id = name.strip_prefix("arivo-")?.strip_suffix(".service")?;
            (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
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

async fn system_units(client: &broker::Client) -> Result<(Vec<Service>, bool)> {
    let source = if client.enabled() {
        client.run(Task::SystemUnits).await?
    } else {
        host_units().await?
    };
    let units: Vec<Value> = serde_json::from_value(source)?;
    Ok(unit_rows(units))
}

fn unit_rows(units: Vec<Value>) -> (Vec<Service>, bool) {
    let truncated = units.len() > 2048;
    let mut list = vec![];
    for unit in units.into_iter().take(2048) {
        let Some(name) = unit["unit"].as_str() else {
            continue;
        };
        if name.starts_with("arivo-broker@")
            || name.contains('/')
            || !name.ends_with(".service")
            || unit["load"] != "loaded"
        {
            continue;
        }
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
impl Node {
    pub async fn refresh_services(&self) -> Result<()> {
        let _lock = self.services.lock.lock().await;
        let revision = self.services.invalidated.load(Ordering::Acquire);
        let mut sources = Sources::default();
        let mut restarts = std::collections::BTreeSet::new();
        let mut grants = std::collections::BTreeSet::new();
        let mut units = match system_units(&self.broker).await {
            Ok((items, truncated)) => {
                sources.systemd.observed(!truncated);
                items
            }
            Err(_) => vec![],
        };
        let policies: BTreeMap<String, Policy> =
            self.db.load("monitored").await?.unwrap_or_default();
        let deployments = self.deployments().await?;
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
        if self.broker.enabled() {
            let priority = managed
                .keys()
                .chain(policies.keys())
                .filter_map(|id| id.strip_prefix("docker:"))
                .filter(|name| crate::util::docker_name(name).is_ok())
                .take(1024)
                .map(str::to_owned)
                .collect();
            match self.broker.run(Task::Inventory { priority }).await {
                Ok(result) if result.is_array() || result["items"].is_array() => {
                    sources.docker.observed(result.is_array());
                    let rows = if let Some(rows) = result.as_array() {
                        rows
                    } else {
                        result["items"]
                            .as_array()
                            .ok_or(crate::language::Msg("server.ops.docker_list"))?
                    };
                    for row in rows {
                        let name = text(row, "name")?;
                        let hash = text(row, "container")?;
                        if row["restart"] == true {
                            restarts.insert(format!("docker:{name}"));
                        }
                        if row["manage"] == true {
                            grants.insert(format!("docker:{name}"));
                        }
                        let mut group = PathBuf::from(format!(
                            "/sys/fs/cgroup/system.slice/docker-{hash}.scope"
                        ));
                        if !group.exists() {
                            group = PathBuf::from("/sys/fs/cgroup/docker").join(hash);
                        }
                        units.push(Service {
                            id: format!("docker:{name}"),
                            kind: "docker".into(),
                            name: name.into(),
                            description: text(row, "image").unwrap_or_default().into(),
                            state: text(row, "state")?.into(),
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
                _ => {}
            }
        }
        // Preserve the address for manual recovery. A missing unit is not
        // evidence of an outage, even after a second incomplete inventory.
        for (target, policy) in &policies {
            if (policy.manage || policy.restart || policy.monitor)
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
        let mut targets = Vec::new();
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
            if unit.running {
                targets.push(Target {
                    id: unit.id.clone(),
                    path: unit.group.clone(),
                    record: unit.policy.monitor,
                });
            }
        }
        units.sort_by(|a, b| {
            b.policy
                .monitor
                .cmp(&a.policy.monitor)
                .then(b.running.cmp(&a.running))
                .then(a.name.cmp(&b.name))
        });
        *self.metrics.targets.write().await = targets;
        let mut current = self.services.all.write().await;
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
        let mut previous = self.services.sources.write().await;
        if !sources.docker.available {
            sources.docker.at = previous.docker.at;
        }
        if !sources.systemd.available {
            sources.systemd.at = previous.systemd.at;
        }
        let new_sample = *previous != sources;
        let observe =
            previous.complete(self.broker.enabled()) && sources.complete(self.broker.enabled());
        *self.metrics.discovery.write().await = Some(discovered(&units, &sources));
        let docker_complete = sources.docker.complete;
        let replaced = crate::docker_events::replacements(&current, &units);
        *previous = sources;
        drop(previous);
        let mut observed = Vec::new();
        if observe && self.jobs.available_permits() != 0 && !current.is_empty() {
            let by_id = current
                .iter()
                .filter(|s| observable(s))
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
        if new_sample || *current != units {
            *current = units;
            self.metrics
                .inventory_version
                .fetch_add(1, Ordering::Release);
        }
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
        if self.broker.enabled() {
            let _ = crate::docker_events::observe(self, docker_complete, replaced).await;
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
    async fn refresh_routes(&self) -> Result<bool> {
        if !self.broker.enabled() {
            return Ok(true);
        }
        let mut deployments = self.deployments().await?;
        let has_apps = !deployments.is_empty();
        deployments.retain(|d| {
            (!d.runtime.running
                || d.runtime.publication_pending
                || d.config.method != crate::deploy::Method::Systemd)
                && ((!d.config.direct_public && d.config.publish > 0)
                    || !d.config.domains.is_empty())
        });
        if deployments.is_empty()
            && !self
                .db
                .load::<bool>("custom-routes")
                .await?
                .unwrap_or(false)
        {
            // --keep-apps preserves routes.json but removes the panel database.
            // Check private apps once, including temporarily offline rules. A
            // negative answer must never overwrite a concurrent route save.
            if !has_apps {
                return Ok(true);
            }
            let retained = self
                .services
                .retained_routes
                .get_or_try_init(|| async {
                    let saved = self.broker.run(Task::HasCustomRoutes).await?;
                    Ok::<bool, anyhow::Error>(serde_json::from_value(saved)?)
                })
                .await?;
            if !*retained {
                return Ok(true);
            }
        }
        if self.jobs.available_permits() == 0 {
            return Ok(false);
        }
        let current: BTreeMap<String, crate::deploy::Runtime> =
            serde_json::from_value(self.broker.run(Task::RefreshRoutes).await?)?;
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
                let mut live = self.deployment(&id).await?;
                if live.runtime == item.runtime && runtime.release == live.runtime.release {
                    live.runtime.clone_from(runtime);
                    self.db.save(&format!("instance:{id}"), &live).await?;
                }
            }
        }
        Ok(complete)
    }
    pub async fn discovery(self) {
        use futures_util::StreamExt;
        use inotify::{Inotify, WatchMask};
        let mask =
            WatchMask::CREATE | WatchMask::DELETE | WatchMask::MOVED_TO | WatchMask::MOVED_FROM;
        let mut stream = Inotify::init().ok().and_then(|i| {
            i.watches().add("/sys/fs/cgroup/system.slice", mask).ok()?;
            i.into_event_stream(vec![0u8; 8192]).ok()
        });
        let mut inspect_docker = true;
        let mut retry = 0;
        loop {
            if let Err(e) = self.refresh_services().await {
                eprintln!(
                    "{}",
                    Text {
                        key: "server.services.discovery",
                        args: json!({"reason":crate::problem::detail(&e)})
                    }
                )
            }
            // Docker can still be starting. During an update the systemd job
            // also holds the deployment lock until the new panel is healthy.
            if inspect_docker || retry != 0 {
                let ready = self.refresh_routes().await.unwrap_or_else(|e| {
                    if retry == 0 {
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
                retry = if ready { 0 } else { (retry * 2).clamp(2, 120) };
            }
            let delay =
                tokio::time::sleep(Duration::from_secs(if retry == 0 { 120 } else { retry }));
            tokio::pin!(delay);
            inspect_docker = true;
            loop {
                tokio::select! {
                    _=&mut delay=>break,
                    _=self.services.refreshed.notified()=>break,
                    item=async{match &mut stream{Some(w)=>w.next().await,None=>std::future::pending().await}}=>{
                        let Some(Ok(item))=item else{stream=None;continue};
                        if item.name.as_deref().is_some_and(|s|{
                            let name=s.to_string_lossy();
                            (name.ends_with(".service")&&!name.starts_with("arivo-broker@"))||name.starts_with("docker-")
                        }) {
                            inspect_docker = true;
                            break
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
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
    pub async fn service_call(&self, action: &str, data: Value) -> Result<Value> {
        if action == "services" {
            if data["refresh"] == true || self.services.needs_refresh() {
                self.refresh_services().await?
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
            if self.services.needs_refresh()
                || self.metrics.inventory_version.load(Ordering::Acquire) == 0
            {
                self.refresh_services().await?;
            }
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
            let result = self
                .broker
                .run(Task::AutoRestart { target: id.clone() })
                .await?;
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
            match &result {
                Ok(_) => task.completed(label),
                Err(error) => task.failed(error),
            }
            if operation != Operation::Check {
                if result
                    .as_ref()
                    .is_err_and(|e| e.is::<crate::broker::MissingMutationReply>())
                {
                    self.services.invalidate();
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
