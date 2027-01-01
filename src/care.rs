//! A single ordered maintenance window. Preview only reads live state.
//! Persist the exact request before a side effect and its receipt before the
//! post-check. A retry never invents a fresh ID for an ambiguous write.
use super::super::batches;
use super::*;
use crate::language::{Labels, Msg, Text};
use crate::notify::Notifications;

const SLOT: &str = "care-plan";

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default, deny_unknown_fields)]
struct Server {
    node: String,
    services: Vec<String>,
    backups: Vec<String>,
    packages: Vec<String>,
    apps: Vec<String>,
    channels: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Request {
    servers: Vec<Server>,
    min_free_mib: u64,
    created: i64,
    start: i64,
    end: i64,
}
impl Request {
    fn parse(data: &Value) -> Result<Self> {
        let at = now();
        let servers: Vec<Server> = serde_json::from_value(data["servers"].clone())
            .map_err(|e| crate::language::Msg("server.automation.selection").because(e))?;
        let ordered = servers.iter().map(|n| &n.node).collect::<Vec<_>>();
        ensure!(
            !ordered.is_empty() && unique(&ordered, 8),
            crate::language::Msg("server.automation.servers")
        );
        for server in &servers {
            crate::util::ident(&server.node)?;
            ensure!(
                unique(&server.services, 32)
                    && unique(&server.packages, 128)
                    && unique(&server.apps, 12)
                    && unique(&server.backups, 12)
                    && unique(&server.channels, 4),
                crate::language::Msg("server.automation.objects")
            );
            for svc in &server.services {
                crate::broker::unit(svc)?;
            }
            ensure!(
                server
                    .apps
                    .iter()
                    .chain(&server.backups)
                    .all(|id| instance(id)),
                crate::language::Msg("server.automation.instance")
            );
            ensure!(
                server.channels.iter().all(|dest| matches!(
                    dest.as_str(),
                    "telegram" | "discord" | "mail" | "webhook"
                )),
                crate::language::Msg("server.automation.channel")
            );
            ensure!(
                server.packages.iter().all(|pkg| pkg.len() <= 187
                    && pkg.contains(':')
                    && pkg
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._+-~:".contains(&c))),
                crate::language::Msg("server.automation.architecture")
            );
        }
        let created = data["created"].as_i64().unwrap_or(at);
        let start = data["start"].as_i64().unwrap_or(created);
        let end = data["end"]
            .as_i64()
            .unwrap_or_else(|| start.saturating_add(7200));
        ensure!(
            (at - 900..=at).contains(&created),
            crate::language::Msg("server.automation.preview")
        );
        ensure!(
            start >= at - 900
                && start <= at + 7 * 86400
                && end > at
                && end > start
                && end - start <= 4 * 3600,
            crate::language::Msg("server.automation.window")
        );
        let min_free_mib = data["min_free_mib"].as_u64().unwrap_or(512);
        ensure!(
            (1..=1_000_000_000).contains(&min_free_mib),
            crate::language::Msg("server.automation.reserve")
        );
        Ok(Self {
            servers,
            min_free_mib,
            created,
            start,
            end,
        })
    }
    fn rights(&self, policy: &Policy, write: bool) -> Result<()> {
        for host in &self.servers {
            let require = |scope, name, v: &Value| check(Some(policy), scope, name, &host.node, v);
            let empty = &json!({});
            require("node", "overview", empty)?;
            if !host.services.is_empty() {
                require("node", "services", empty)?;
            }
            if !host.channels.is_empty() {
                require("panel", "channels", empty)?;
            }
            if !host.packages.is_empty() {
                require("node", "package-list", empty)?;
                require("node", "system-boot", empty)?;
                require("node", "package-upgrade-plan", empty)?;
                if write {
                    require("node", "package-upgrade", empty)?;
                }
            }
            if !host.backups.is_empty() || !host.apps.is_empty() {
                require("node", "projects", empty)?;
                ensure!(
                    host.apps
                        .iter()
                        .chain(&host.backups)
                        .all(|id| project_visible(policy, &host.node, id)),
                    crate::language::Msg("server.automation.target")
                );
            }
            if !host.backups.is_empty() {
                require("node", "backup-status", empty)?;
            }
            for app in &host.backups {
                let target = &json!({"id":app});
                if write {
                    require("node", "backup-create", target)?;
                    require("node", "backup-verify", target)?;
                }
            }
            if !host.apps.is_empty() {
                ensure!(
                    policy.templates.is_empty(),
                    crate::language::Msg("server.grant.app_group")
                );
                require("panel", "app-update-plan", empty)?;
                if write {
                    require("panel", "app-update-start", empty)?;
                }
                for app in &host.apps {
                    require("node", "verify-instance", &json!({"id":app}))?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Outcome {
    reference: String,
    reboot: bool,
    message: String,
    #[serde(default)]
    labels: Labels,
}
#[derive(Clone, Serialize, Deserialize)]
struct Step {
    index: usize,
    kind: String,
    object: String,
    label: String,
    warning: String,
    planned: Value,
    proof: String,
    state: String,
    at: i64,
    message: String,
    #[serde(default)]
    labels: Labels,
    // These arguments are generated by the hub, never taken from the UI.
    // They contain only fixed identifiers, version pins and confirmations.
    dispatch: Option<(String, Value)>,
    receipt: Option<Outcome>,
}
impl Step {
    fn new(index: usize, kind: &str, object: &str, label: impl Into<Text>) -> Self {
        let mut labels = Labels::default();
        Self {
            index,
            kind: kind.into(),
            object: object.into(),
            label: labels.set("label", label),
            labels,
            warning: String::new(),
            planned: Value::Null,
            proof: String::new(),
            state: "waiting".into(),
            at: 0,
            message: String::new(),
            dispatch: None,
            receipt: None,
        }
    }
    fn public(&self) -> Value {
        let recovery = if self.state != "failed"
            || self.kind == "check"
            || self.kind == "app" && self.planned["update"] != true
        {
            ""
        } else if self.receipt.is_some() {
            "applied"
        } else if self.dispatch.is_some() {
            "unknown"
        } else {
            "not_started"
        };
        self.labels.show(json!({"index":self.index,"kind":self.kind,"object":self.object,"label":self.label,"impact":self.warning,"recovery":recovery,
            "planned":self.planned,"state":self.state,"at":self.at,"message":self.message,
            "reboot":self.receipt.as_ref().is_some_and(|v|v.reboot),"applied":self.receipt.is_some()}), &["label","impact","message"])
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Machine {
    name: String,
    free: Option<u64>,
    routes: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    id: String,
    spec: Request,
    title: Vec<Machine>,
    steps: Vec<Step>,
    state: String,
    boot: Uuid,
    source: Origin,
    cycle: u32,
    message: String,
    blocked: Vec<String>,
    #[serde(default)]
    labels: Labels,
    // Blocked previews are never committed. Approval compares the validated
    // request and pinned changes, independently of how warnings are shown.
    #[serde(skip)]
    blocked_labels: Vec<Text>,
}
impl Plan {
    fn next(&self) -> Option<usize> {
        self.steps.iter().position(|row| row.state != "done")
    }
    fn busy(&self) -> bool {
        !matches!(self.state.as_str(), "done" | "cancelled")
    }
    fn risk(&self) -> bool {
        self.steps.iter().any(|r| {
            matches!(r.kind.as_str(), "backup" | "packages")
                || r.kind == "app" && r.planned["update"] == true
                || !r.warning.is_empty()
        })
    }
    fn public(&self) -> Value {
        let nodes = self
            .spec
            .servers
            .iter()
            .zip(&self.title)
            .map(|(target, node)| {
                json!({
                    "node":target.node,"name":node.name,"free":node.free,
                    "services":target.services,"channels":target.channels
                })
            })
            .collect::<Vec<_>>();
        self.labels.show(json!({"id":self.id,"spec":self.spec,"author":self.source.name,"servers":nodes,"state":self.state,
            "created":self.spec.created,"start":self.spec.start,"end":self.spec.end,"message":self.message,"risk":self.risk(),
            "steps":self.steps.iter().map(Step::public).collect::<Vec<_>>(),"blocked":self.blocked,"blocked_labels":self.blocked_labels,"next":self.next(),"cycle":self.cycle}), &["message"])
    }
    // care-stop requests a pause for active plans but cancels the rest of
    // an already paused plan. Never carry the same confirmation across that
    // boundary, even if a failed worker (rather than a person) paused it.
    fn pause(&mut self) {
        self.state = "paused".into();
        self.cycle += 1;
    }
    fn check_control(&mut self, data: &Value, boot: Uuid) -> Result<()> {
        // care-status projects an interrupted step as paused before the
        // scheduler persists it. Compare against exactly that same view.
        self.interrupted(boot);
        ensure!(
            data["id"] == self.id && data["cycle"] == self.cycle,
            crate::language::Msg("server.automation.plan_changed")
        );
        Ok(())
    }
    fn interrupted(&mut self, boot: Uuid) -> bool {
        if matches!(self.state.as_str(), "running" | "stopping") && self.boot != boot {
            self.pause();
            self.message = self.labels.set("message", Msg("server.care.interrupted"));
            if let Some(i) = self.next() {
                self.steps[i].state = "failed".into();
                let step = &mut self.steps[i];
                step.message = step.labels.set("message", Msg("server.care.interrupted"));
            }
            return true;
        }
        false
    }
    async fn recheck(&self, s: &Web) -> Result<()> {
        if let Some(p) = self.source.policy(s).await? {
            check(Some(&p), "panel", "care-start", "local", &json!({}))?;
            self.spec.rights(&p, true)?;
        }
        Ok(())
    }
}

pub(super) async fn authorize(
    s: &Web,
    p: &Policy,
    origin: &Origin,
    action: &str,
    data: &Value,
) -> Result<()> {
    match action {
        "care-options" => {
            check(Some(p), "node", "overview", text(data, "node")?, &json!({}))?;
        }
        "care-plan" | "care-start" => Request::parse(data)?.rights(p, action == "care-start")?,
        "care-status" | "care-resume" | "care-stop" => {
            if let Some(previous) = s.node.db.load::<Plan>(SLOT).await? {
                if !origin.manages(&previous.source) {
                    ensure!(
                        action == "care-status",
                        crate::language::Msg("server.automation.manage")
                    );
                    return Ok(());
                }
                previous.spec.rights(p, action != "care-status")?;
            }
        }
        _ => bail!(crate::language::Msg("server.automation.unavailable")),
    }
    Ok(())
}

fn recipient_line(server: &Server) -> Option<Text> {
    let names = server
        .channels
        .iter()
        .map(|id| match id.as_str() {
            "telegram" => Text::literal("Telegram"),
            "discord" => Text::literal("Discord"),
            "mail" => Msg("server.report.mail").into(),
            "webhook" => Msg("server.report.webhook").into(),
            _ => Text::literal(id),
        })
        .collect::<Vec<_>>();
    let channels = Text::list(&names)?;
    Some(Text {
        key: "server.detail.node",
        args: json!({"node":server.node,"message":channels}),
    })
}

pub(super) async fn describe(
    s: &Web,
    action: &str,
    data: &Value,
    details: &mut Value,
    labels: &mut crate::review_text::ReviewText,
) -> Result<()> {
    let plan = if action == "care-start" {
        let prepared = review(
            s,
            Origin {
                member: None,
                source: None,
                generation: 0,
                key: false,
                owner: true,
                name: String::new(),
            },
            data,
        )
        .await?;
        validate(&prepared, data)?;
        Some(prepared)
    } else if matches!(action, "care-stop" | "care-resume") {
        let mut current = current(s).await?;
        current.check_control(data, s.maintenance.boot)?;
        // Preserve the wire wording used by earlier approvals. Choose the
        // human caption and original detail from the same state and step.
        let (choice, original) = if action == "care-resume" {
            if current
                .next()
                .is_some_and(|i| current.steps[i].dispatch.is_some())
            {
                (
                    "server.care.reconcile",
                    "Сверить итог по прежнему номеру без повтора команды. Продолжить только после подтверждения результата",
                )
            } else {
                ("server.care.proceed", "Продолжить обслуживание")
            }
        } else if current.state == "paused" {
            ("server.care.cancel", "Отменить оставшиеся шаги")
        } else {
            ("server.care.hold", "Приостановить обслуживание")
        };
        labels.set("Действие", Msg(choice));
        details["Действие"] = json!(original);
        Some(current)
    } else {
        None
    };
    if let Some(p) = plan {
        details["Начало окна"] = json!(p.spec.start);
        details["Конец окна"] = json!(p.spec.end);
        details["Свободно на корневом разделе сервера (/), МиБ"] = json!(p.spec.min_free_mib);
        for step in p.steps.iter().filter(|step| {
            step.state != "done"
                && step.kind == "app"
                && step.planned["template"] == true
                && step.planned["update"] == true
        }) {
            let prefix = format!("{} · {}", p.spec.servers[step.index].node, step.object);
            let images = format!(
                "{} → {}",
                field(&step.planned, "from"),
                field(&step.planned, "to")
            );
            let name = crate::placement::image_summary(labels, prefix.as_str().into(), &images);
            details[format!("{prefix} · {name}")] = json!(images);
        }
        let lines=p.steps.iter().filter(|r|r.state!="done").map(|r|{
            let label=r.labels.read("label",&r.label);
            let name=&p.title[r.index].name;
            if r.warning.is_empty(){
                Text{key:"server.detail.node",args:json!({"node":name,"message":label})}
            }else{
                Text{key:"server.detail.step",args:json!({"node":name,"step":label,"message":r.labels.read("impact",&r.warning)})}
            }
        }).collect();
        labels.lines("Этапы", lines);
        details["Этапы"] = json!(
            p.steps
                .iter()
                .filter(|r| r.state != "done")
                .map(|r| format!(
                    "{} · {}{}",
                    p.title[r.index].name,
                    r.label,
                    if r.warning.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", r.warning)
                    }
                ))
                .collect::<Vec<_>>()
                .join("\n")
        );
        labels.lines(
            "Получатели",
            p.spec.servers.iter().filter_map(recipient_line).collect(),
        );
        details["Получатели"] = json!(
            p.spec
                .servers
                .iter()
                .filter(|srv| !srv.channels.is_empty())
                .map(|srv| format!("{} · {}", srv.node, srv.channels.join(", ")))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    Ok(())
}

async fn free(s: &Web, node: &str) -> Result<u64> {
    let info = command(s, node, "overview", json!({})).await?;
    ensure!(
        info["host"]["capacity"].as_u64().is_some_and(|n| n > 0)
            && info["ts"]
                .as_i64()
                .is_some_and(|t| (now() - 180..=now() + 180).contains(&t)),
        crate::language::Msg("server.automation.root_sample")
    );
    info["free"]
        .as_u64()
        .ok_or_else(|| crate::language::Msg("server.automation.free").into())
}

async fn options(s: &Web, source: &Origin, node: &str) -> Result<Value> {
    let p = source.policy(s).await?;
    let read = |scope, name| check(p.as_ref(), scope, name, node, &json!({})).is_ok();
    let host = target(s, node).await?;
    ensure!(
        host["control"] == true && host["online"] == true,
        crate::language::Msg("server.automation.managed")
    );
    let mut warnings = Vec::new();
    let mut services = Vec::new();
    if read("node", "services") {
        if let Ok(v) = command(s, node, "services", json!({})).await {
            services = v["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["running"] == true && r["managed_by"].is_null())
                .map(|r| json!({"id":r["id"],"monitor":r["monitor"]}))
                .collect();
        } else {
            warnings.push(Msg("server.care.services"));
        }
    }
    let mut instances = Vec::new();
    if read("node", "projects") {
        if let Ok(apps) = command(s, node, "projects", json!({})).await {
            instances=apps.as_array().into_iter().flatten()
                .filter(|app|p.as_ref().is_none_or(|policy|project_visible(policy,node,field(app,"id"))))
                .map(|app|json!({"id":app["id"],"backup":app["method"]=="compose",
                "update":app["runtime"]["running"]==true&&app["template"]!="plainstats"&&(app["method"]!="systemd"||!field(app,"repo").is_empty())})).collect();
        } else {
            warnings.push(Msg("server.care.apps"));
        }
    }
    let mut packages = Vec::new();
    let mut reboot = false;
    if read("node", "package-list") {
        if let Ok(v) = command(s, node, "package-list", json!({})).await
            && v["available"] == true
            && v["pending"].is_null()
        {
            if crate::packages::needs_repair(&v) {
                warnings.push(Msg("server.care.dpkg"));
            } else {
                packages=v["updates"].as_array().into_iter().flatten().filter(|p|p["trusted"]==true&&p["held"]!=true)
                    .map(|p|json!({"id":p["id"],"current":p["current"],"version":p["version"],"security":p["security"]})).collect();
            }
            reboot = v["system"]["reboot_required"] == true;
        } else {
            warnings.push(Msg("server.care.updates"));
        }
    }
    let channels = if read("panel", "channels") {
        Notifications::care_routes(&s.node.db, node, &[]).await?.0
    } else {
        Vec::new()
    };
    Ok(
        json!({"node":node,"free":free(s,node).await?,"services":services,"instances":instances,"packages":packages,"reboot":reboot,"channels":channels,"warnings":warnings,"warning_keys":warnings.iter().map(|m|m.0).collect::<Vec<_>>()}),
    )
}

fn app<'a>(list: &'a Value, id: &str) -> Result<&'a Value> {
    list.as_array()
        .and_then(|v| v.iter().find(|r| r["id"] == id))
        .ok_or_else(|| Msg("server.deploy.missing").into())
}

async fn status_services(s: &Web, host: &Server) -> Result<()> {
    if host.services.is_empty() {
        return Ok(());
    }
    let list = command(s, &host.node, "services", json!({"refresh":true})).await?;
    for id in &host.services {
        ensure!(
            list["items"]
                .as_array()
                .is_some_and(|v| v.iter().any(|r| r["id"] == *id && r["running"] == true)),
            crate::language::Text {
                key: "server.checks.service_offline",
                args: serde_json::json!({"id": id.to_string()})
            }
        )
    }
    Ok(())
}
async fn package_plan(s: &Web, server: &Server, request: &Request) -> Result<Value> {
    let reply = command(
        s,
        &server.node,
        "package-upgrade-plan",
        json!({
        "start":request.start,"end":request.end,"packages":server.packages}),
    )
    .await?;
    ensure!(
        reply["blocked"].as_array().is_some_and(|v| v.is_empty()),
        crate::language::Msg("server.automation.os")
    );
    ensure!(
        reply["changes"].as_array().is_some_and(|v| !v.is_empty()),
        crate::language::Msg("server.automation.no_packages")
    );
    Ok(reply)
}

async fn inspect(s: &Web, spec: &Request, index: usize, steps: &mut Vec<Step>) -> Result<Machine> {
    let host = &spec.servers[index];
    let node = &host.node;
    let status = target(s, node).await?;
    ensure!(
        status["online"] == true && status["control"] == true,
        crate::language::Msg("server.automation.connection")
    );
    let (_, routes) = Notifications::care_routes(&s.node.db, node, &host.channels).await?;
    let available = free(s, node).await?;
    ensure!(
        available >= spec.min_free_mib * 1024 * 1024,
        crate::language::Msg("server.automation.space")
    );
    status_services(s, host).await?;
    steps.push(Step::new(index, "check", "", Msg("server.care.check")));
    let projects = if host.backups.is_empty() && host.apps.is_empty() {
        Value::Null
    } else {
        command(s, node, "projects", json!({})).await?
    };
    if !host.backups.is_empty() {
        let storage = command(s, node, "backup-status", json!({})).await?;
        ensure!(
            storage["installed"] == true && storage["settings"].is_object(),
            crate::language::Msg("server.backup.connect")
        );
        for id in &host.backups {
            let selected = app(&projects, id)?;
            ensure!(
                selected["method"] == "compose",
                crate::language::Msg("server.automation.compose")
            );
            let mut save = Step::new(
                index,
                "backup",
                id,
                Text {
                    key: "server.care.backup",
                    args: json!({"id":id}),
                },
            );
            let target = crate::backups::Approval::from_status(&storage, &selected["runtime"])?;
            save.proof = text(&selected["runtime"], "release")?.into();
            save.warning = save.labels.set(
                "impact",
                Text {
                    key: if target.running {
                        "server.care.pause"
                    } else {
                        "server.profile.stopped"
                    },
                    args: json!({"destination":&target.destination[..12]}),
                },
            );
            save.planned = json!({"backup":target});
            steps.push(save);
            steps.push(Step::new(
                index,
                "verify",
                id,
                Text {
                    key: "server.care.verify",
                    args: json!({"id":id}),
                },
            ));
        }
    }
    if !host.packages.is_empty() {
        let status = command(s, node, "package-list", json!({})).await?;
        ensure!(
            status["available"] == true && status["pending"].is_null(),
            crate::language::Msg("server.automation.package_manager")
        );
        let changes = package_plan(s, host, spec).await?;
        let mut step = Step::new(
            index,
            "packages",
            "",
            Text {
                key: "server.care.packages",
                args: json!({"count":host.packages.len()}),
            },
        );
        let reboot =
            changes["possible_reboot"] == true || changes["system"]["reboot_required"] == true;
        step.warning = step.labels.set(
            "impact",
            Msg(if reboot {
                "server.care.reboot"
            } else {
                "server.care.restart"
            }),
        );
        step.proof = text(&changes, "plan")?.into();
        let packages=changes["changes"].as_array().into_iter().flatten()
            .map(|v|json!({"id":v["id"],"current":v["current"],"version":v["version"],"dependency":v["dependency"]})).collect::<Vec<_>>();
        step.planned = json!({"packages":packages,"reboot":reboot,"services":changes["services"],"download":changes["download"],"space":changes["space"]});
        steps.push(step);
    }
    for id in &host.apps {
        let selected = app(&projects, id)?;
        ensure!(
            selected["runtime"]["running"] == true,
            crate::language::Text {
                key: "server.checks.start",
                args: serde_json::json!({"id": id.to_string()})
            }
        );
        let template = !field(selected, "template").is_empty();
        let copy = host.backups.contains(id);
        let proposal = batches::inspect(s, node, id, template, false, copy).await?;
        let mut step = Step::new(
            index,
            "app",
            id,
            Text {
                key: "server.care.inspect",
                args: json!({"id":id}),
            },
        );
        let changed = proposal["changed"] == true;
        if changed {
            step.label = step.labels.set(
                "label",
                Text {
                    key: "server.care.update",
                    args: json!({"id":id}),
                },
            );
            step.warning = step.labels.set("impact", Msg("server.care.brief"));
        }
        step.proof = text(&proposal, if copy { "care_basis" } else { "basis" })
            .map_err(|e| crate::language::Msg("server.automation.images").because(e))?
            .into();
        step.planned = json!({"release":proposal["release"],"from":proposal["current"],"to":proposal["next"],"template":template,"update":changed,"copy":copy});
        steps.push(step);
    }
    Ok(Machine {
        name: host_name(&status),
        free: Some(available),
        routes,
    })
}

async fn review(s: &Web, source: Origin, data: &Value) -> Result<Plan> {
    let spec = Request::parse(data)?;
    let mut steps = Vec::new();
    let mut title = Vec::new();
    let mut blocked = Vec::new();
    let mut blocked_labels = Vec::new();
    for index in 0..spec.servers.len() {
        match inspect(s, &spec, index, &mut steps).await {
            Ok(host) => title.push(host),
            Err(e) => {
                let node = &spec.servers[index].node;
                let label = Text {
                    key: "server.detail.node",
                    args: json!({"node":node,"message":crate::problem::short_detail(&e,240)}),
                };
                blocked.push(label.to_string());
                blocked_labels.push(label);
                title.push(Machine {
                    name: node.clone(),
                    free: None,
                    routes: String::new(),
                });
                break;
            }
        }
    }
    let id = digest(serde_json::to_vec(&(
        env!("CARGO_PKG_VERSION"),
        &spec,
        steps
            .iter()
            .map(|step| {
                (
                    step.index,
                    &step.kind,
                    &step.object,
                    &step.planned,
                    &step.proof,
                )
            })
            .collect::<Vec<_>>(),
        !blocked.is_empty(),
        title
            .iter()
            .map(|r| (&r.name, &r.routes))
            .collect::<Vec<_>>(),
    ))?);
    Ok(Plan {
        id,
        spec,
        title,
        steps,
        boot: s.maintenance.boot,
        source,
        cycle: 0,
        state: "draft".into(),
        message: String::new(),
        blocked,
        blocked_labels,
        labels: Labels::default(),
    })
}

fn validate(plan: &Plan, data: &Value) -> Result<()> {
    ensure!(
        plan.blocked.is_empty(),
        crate::language::Msg("server.automation.issues")
    );
    ensure!(
        data["id"] == plan.id,
        crate::language::Msg("server.automation.actions_changed")
    );
    ensure!(
        data["confirm"] == true && (!plan.risk() || data["impact"] == true),
        crate::language::Msg("server.automation.impact")
    );
    Ok(())
}
async fn guard(s: &Web, plan: &Plan, index: usize) -> Result<()> {
    let host = &plan.spec.servers[index];
    let status = target(s, &host.node).await?;
    ensure!(
        status["online"] == true && status["control"] == true,
        crate::language::Msg("server.automation.lost")
    );
    let (_, hash) = Notifications::care_routes(&s.node.db, &host.node, &host.channels).await?;
    ensure!(
        hash == plan.title[index].routes,
        crate::language::Msg("server.automation.recipients")
    );
    ensure!(
        free(s, &host.node).await? >= plan.spec.min_free_mib * 1024 * 1024,
        crate::language::Msg("server.automation.free_changed")
    );
    status_services(s, host).await
}

async fn data_for(s: &Web, plan: &Plan, step: &Step) -> Result<(String, Value)> {
    let host = &plan.spec.servers[step.index];
    let id = &step.object;
    let (operation, mut data) = match step.kind.as_str() {
        "backup" => {
            let target: crate::backups::Approval =
                serde_json::from_value(step.planned["backup"].clone()).map_err(|e| {
                    crate::language::Msg("server.automation.destination").because(e)
                })?;
            ensure!(
                target.scoped() && step.proof == target.release,
                crate::backups::reconfirm()
            );
            (
                "backup-create",
                json!({"id":id,"release":target.release,"destination":target.destination,"running":target.running,"lineage":target.lineage,"confirm":true}),
            )
        }
        "verify" => {
            let created = plan
                .steps
                .iter()
                .find(|r| {
                    r.kind == "backup"
                        && r.index == step.index
                        && r.object == *id
                        && r.state == "done"
                })
                .ok_or(crate::language::Msg("server.automation.created"))?;
            let receipt = created
                .receipt
                .as_ref()
                .ok_or(crate::language::Msg("server.automation.created"))?;
            let destination = text(&created.planned["backup"], "destination")?;
            (
                "backup-verify",
                json!({"id":id,"snapshot":receipt.reference,"confirm":true,"keep":false,"destination":destination}),
            )
        }
        "packages" => {
            let reviewed = package_plan(s, host, &plan.spec).await?;
            // A skewed agent clock must not convert an immediate step into
            // another scheduled job that runs after this plan has paused.
            ensure!(
                reviewed["system"]["checked"]
                    .as_i64()
                    .is_some_and(|t| (plan.spec.start..plan.spec.end).contains(&t)),
                crate::language::Msg("server.automation.clock")
            );
            ensure!(
                reviewed["plan"] == step.proof,
                crate::language::Msg("server.automation.packages_changed")
            );
            (
                "package-upgrade",
                json!({"packages":host.packages,"plan":step.proof,"transaction":reviewed["transaction"],
                "start":plan.spec.start,"end":plan.spec.end,"impact":true,"confirm":true,"immediate_only":true}),
            )
        }
        "app" => {
            let template = step.planned["template"] == true;
            let with_copy = step.planned["copy"] == true;
            let proposal = batches::inspect(s, &host.node, id, template, true, with_copy).await?;
            let proof = if with_copy { "care_basis" } else { "basis" };
            ensure!(
                proposal[proof] == step.proof
                    && proposal["changed"] == true
                    && proposal["release"] == step.planned["release"],
                crate::language::Msg("server.automation.version_changed")
            );
            if with_copy {
                let saved = plan
                    .steps
                    .iter()
                    .find(|r| {
                        r.kind == "verify"
                            && r.index == step.index
                            && r.object == *id
                            && r.state == "done"
                    })
                    .and_then(|r| r.receipt.as_ref())
                    .ok_or(crate::language::Msg("server.automation.unchecked"))?;
                ensure!(
                    field(&proposal, "backup").is_empty() || proposal["backup"] == saved.reference,
                    crate::language::Msg("server.automation.backup_changed")
                );
            }
            if template {
                (
                    "template-apply",
                    json!({"id":id,"approval":{"plan":proposal["plan"],"expires":proposal["expires"],"confirm":true}}),
                )
            } else {
                (
                    "deploy",
                    json!({"update_id":id,"check":text(&proposal,"check")?}),
                )
            }
        }
        _ => bail!(crate::language::Msg("server.automation.step")),
    };
    data["request_id"] = json!(Uuid::new_v4());
    Ok((operation.into(), data))
}

enum Attempt {
    Applied(Outcome),
    NotStarted(Option<Text>),
}
fn explained(key: &'static str, reason: Option<Text>) -> Text {
    let first = Msg(key).presentation();
    match reason {
        Some(second) => Text {
            key: "server.detail.also",
            args: json!({"first":first,"second":second}),
        },
        None => first,
    }
}
async fn apply(s: &Web, host: &Server, step: &Step, reconcile: bool) -> Result<Attempt> {
    let (action, payload) = step
        .dispatch
        .as_ref()
        .ok_or(crate::language::Msg("server.automation.not_prepared"))?;
    // A previous dispatch without a receipt can only be reconciled, never
    // sent again. This also covers a crash between the checkpoint and send.
    let first = if reconcile {
        None
    } else if host.node == "local" {
        Some(s.node.call(action, payload.clone()).await)
    } else {
        Some(s.fleet.call(&host.node, action, payload).await)
    };
    let actual = match first {
        Some(Ok(value)) => value,
        failed => {
            let query = json!({"action":action,"payload":payload});
            let receipt = if host.node == "local" {
                s.node.care_receipt(&query).await
            } else {
                s.fleet.care_receipt(&host.node, &query).await
            };
            let reason = failed
                .and_then(Result::err)
                .map(|err| crate::problem::short_detail(&err, 240));
            match receipt {
                Ok(v) if v["state"] == "done" => v["result"].clone(),
                Ok(v) if v["state"] == "not_started" => return Ok(Attempt::NotStarted(reason)),
                _ => bail!(explained("server.care.unconfirmed", reason)),
            }
        }
    };
    let mut reboot = false;
    let (reference, message) = match action.as_str() {
        "backup-create" => {
            ensure!(
                crate::backups::confirms_archive(&actual, &step.object)
                    && actual["release"] == step.proof,
                crate::language::Msg("server.automation.snapshot")
            );
            (
                text(&actual, "snapshot")?,
                if actual["index_pending"] == true {
                    Msg("server.care.index")
                } else if actual["retention_pending"] == true {
                    Msg("server.care.retention")
                } else {
                    Msg("server.care.created")
                },
            )
        }
        "backup-verify" => {
            let snapshot = text(payload, "snapshot")?;
            ensure!(
                crate::backups::confirms_restore(&actual, &step.object, snapshot, None),
                crate::language::Msg("server.automation.restore")
            );
            (
                snapshot,
                if actual["item"]["retention_pending"] == true {
                    Msg("server.care.verified_retention")
                } else {
                    Msg("server.care.verified")
                },
            )
        }
        "package-upgrade" => {
            ensure!(
                actual["scheduled"] != true
                    && (actual["applied"] == true || actual["unchanged"] == true),
                crate::language::Msg("server.automation.installed")
            );
            reboot = actual["system"]["reboot_required"] == true;
            (
                field(&actual["system"], "boot"),
                Msg("server.care.installed"),
            )
        }
        "template-apply" | "deploy" => {
            let release = if action == "template-apply" {
                text(&actual, "release")?
            } else {
                text(&actual["runtime"], "release")?
            };
            ensure!(
                step.planned["release"] != release,
                crate::language::Msg("server.automation.application_release")
            );
            (release, Msg("server.care.release"))
        }
        _ => bail!(crate::language::Msg("server.grant.unknown")),
    };
    let mut labels = Labels::default();
    Ok(Attempt::Applied(Outcome {
        reference: reference.into(),
        message: labels.set("message", message),
        labels,
        reboot,
    }))
}

async fn current(s: &Web) -> Result<Plan> {
    s.node
        .db
        .load::<Plan>(SLOT)
        .await?
        .ok_or_else(|| crate::language::Msg("server.automation.maintenance").into())
}

async fn checkpoint(s: &Web, plan: &Plan, index: usize, step: &Step, dispatch: bool) -> Result<()> {
    let (id, cycle, boot, end) = (plan.id.clone(), plan.cycle, plan.boot, plan.spec.end);
    let step = step.clone();
    super::super::commit_progress(
        &s.node.db,
        &s.maintenance.care,
        SLOT,
        move |live: &mut Plan| {
            ensure!(
                live.id == id
                    && live.next() == Some(index)
                    && live.cycle == cycle
                    && live.boot == boot
                    && matches!(live.state.as_str(), "running" | "stopping"),
                crate::language::Msg("server.automation.progress")
            );
            ensure!(
                !dispatch || (live.state == "running" && now() < end),
                crate::language::Msg("server.automation.before_send")
            );
            live.steps[index] = step.clone();
            Ok(())
        },
    )
    .await?;
    Ok(())
}

async fn run_step(s: &Web, plan: &Plan, index: usize) -> Result<Text> {
    let mut step = plan.steps[index].clone();
    let host = &plan.spec.servers[step.index];
    plan.recheck(s).await?;
    guard(s, plan, step.index).await?;
    let unchanged = step.kind == "app" && step.planned["update"] != true;
    if step.kind == "check" {
        return Ok(Msg("server.care.checked").into());
    }
    if step.receipt.is_none() && !unchanged {
        let reconcile = step.dispatch.is_some();
        if !reconcile {
            step.dispatch = Some(data_for(s, plan, &step).await?);
        }
        plan.recheck(s).await?;
        checkpoint(s, plan, index, &step, true).await?;
        match apply(s, host, &step, reconcile).await? {
            Attempt::Applied(result) => step.receipt = Some(result),
            Attempt::NotStarted(reason) => {
                step.dispatch = None;
                checkpoint(s, plan, index, &step, false).await?;
                bail!(explained("server.care.not_sent", reason));
            }
        }
        step.dispatch = None;
        checkpoint(s, plan, index, &step, false).await?;
    }
    guard(s, plan, step.index).await?;
    if step.kind == "app" {
        let release = if let Some(done) = &step.receipt {
            &done.reference
        } else {
            text(&step.planned, "release")?
        };
        command(
            s,
            &host.node,
            "verify-instance",
            json!({"id":step.object,"release":release}),
        )
        .await?;
    }
    if let Some(done) = step.receipt {
        if done.reboot {
            let boot = command(s, &host.node, "system-boot", json!({})).await?;
            ensure!(
                !done.reference.is_empty()
                    && text(&boot, "boot")? != done.reference
                    && boot["reboot_required"] == false,
                crate::language::Msg("server.automation.reboot")
            );
        }
        Ok(done.labels.read("message", &done.message))
    } else {
        Ok(Msg("server.care.current").into())
    }
}

async fn notify(s: &Web, plan: &Plan) -> Result<()> {
    let status = |done: usize, total: usize| Text {
        key: match plan.state.as_str() {
            "done" => "server.care.done",
            "cancelled" => "server.care.cancelled",
            _ => "server.care.paused",
        },
        args: json!({"done":done,"total":total}),
    };
    let done = plan.steps.iter().filter(|r| r.state == "done").count();
    let first = status(done, plan.steps.len());
    let summary = if plan.message.is_empty() {
        first
    } else {
        Text {
            key: "server.detail.pair",
            args: json!({"first":first,"second":plan.labels.read("message",&plan.message)}),
        }
    };
    let period = json!([plan.id, plan.cycle, plan.state]);
    s.node
        .db
        .record_text(
            "schedule",
            Some((
                "local",
                "scheduler",
                if plan.state == "done" {
                    "done"
                } else {
                    "failed"
                },
            )),
            summary,
        )
        .await?;
    for (i, srv) in plan.spec.servers.iter().enumerate() {
        if srv.channels.is_empty() {
            continue;
        }
        let stages = plan
            .steps
            .iter()
            .filter(|r| r.index == i)
            .collect::<Vec<_>>();
        let count = stages.iter().filter(|r| r.state == "done").count();
        // Route each host's result only to that host's confirmed recipients.
        let mut lines = vec![Text {
            key: "server.detail.node",
            args: json!({"node":plan.title[i].name,"message":status(count,stages.len())}),
        }];
        let describe = |step: &Step, key: &'static str| Text {
            key,
            args: json!({"step":step.labels.read("label",&step.label),"message":step.labels.read("message",&step.message)}),
        };
        if let Some(failed) = stages.iter().find(|r| r.state == "failed") {
            lines.push(describe(failed, "server.care.stop_at"));
        }
        for step in stages.iter().filter(|r| r.state == "done") {
            lines.push(describe(step, "server.care.completed"));
        }
        if count == 0 && !stages.iter().any(|r| r.state == "failed") {
            lines.push(Msg("server.care.no_commands").into());
        }
        if let Err(e) = s
            .notify
            .care_report(
                &s.node.db,
                &srv.node,
                &srv.channels,
                &plan.title[i].routes,
                period.clone(),
                lines,
            )
            .await
        {
            s.node
                .db
                .record_text("alert",None,Text{key:"server.care.report",args:json!({"name":plan.title[i].name,"message":crate::problem::short_detail(&e,240)})})
                .await?;
        }
    }
    Ok(())
}

async fn advance(s: &Web) -> Result<bool> {
    let db = &s.node.db;
    let (plan, index) = {
        let _hold = s.maintenance.care.lock().await;
        let Some(mut live) = db.load::<Plan>(SLOT).await? else {
            return Ok(false);
        };
        if live.interrupted(s.maintenance.boot) {
            db.save(SLOT, &live).await?;
            drop(_hold);
            notify(s, &live).await?;
            return Ok(false);
        }
        if live.state != "waiting" || live.spec.start > now() {
            return Ok(false);
        }
        let index = live
            .next()
            .ok_or(crate::language::Msg("server.automation.next"))?;
        if live.spec.end <= now() {
            live.pause();
            live.message = live.labels.set("message", Msg("server.care.closed"));
            db.save(SLOT, &live).await?;
            drop(_hold);
            notify(s, &live).await?;
            return Ok(false);
        }
        live.state = "running".into();
        live.boot = s.maintenance.boot;
        live.steps[index].state = "running".into();
        live.steps[index].at = now();
        db.save(SLOT, &live).await?;
        (live, index)
    };
    let result = run_step(s, &plan, index).await;
    let success = result.is_ok();
    let details = result.unwrap_or_else(|e| crate::problem::short_detail(&e, 240));
    let host = plan.steps[index].index;
    let latest =
        super::super::commit_progress(db, &s.maintenance.care, SLOT, move |latest: &mut Plan| {
            ensure!(
                latest.id == plan.id
                    && latest.next() == Some(index)
                    && latest.cycle == plan.cycle
                    && latest.boot == plan.boot
                    && matches!(latest.state.as_str(), "running" | "stopping"),
                crate::language::Msg("server.automation.current")
            );
            let step = &mut latest.steps[index];
            step.at = now();
            step.state = if success { "done" } else { "failed" }.into();
            step.message=step.labels.set("message",details.clone());
            latest.message=latest.labels.set("message",Text{key:"server.detail.step",args:json!({"node":latest.title[host].name,"step":step.labels.read("label",&step.label),"message":details})});
            if !success || (latest.state == "stopping" && latest.next().is_some()) {
                latest.pause();
            } else if latest.next().is_none() {
                latest.state = "done".into();
            } else {
                latest.state = "waiting".into();
            }
            Ok(())
        })
        .await?;
    let _ = db
        .record_text(
            "schedule",
            Some((
                &latest.spec.servers[host].node,
                "scheduler",
                if success { "done" } else { "failed" },
            )),
            latest.labels.read("message", &latest.message),
        )
        .await;
    if latest.state != "waiting" {
        notify(s, &latest).await?;
    }
    Ok(latest.state == "waiting")
}

pub(super) fn kick(s: &Web) {
    let state = s.clone();
    tokio::spawn(Trace::current().scope(async move {
        loop {
            match advance(&state).await {
                Ok(true) => continue,
                Ok(false) => break,
                Err(e) => {
                    let _ = state
                        .node
                        .db
                        .record_text(
                            "error",
                            None,
                            Text {
                                key: "server.care.failure",
                                args: json!({"message":crate::problem::short_detail(&e,240)}),
                            },
                        )
                        .await;
                    break;
                }
            }
        }
    }));
}
pub(super) async fn schedules(s: &Web) -> Result<Vec<Value>> {
    let Some(p) = s.node.db.load::<Plan>(SLOT).await? else {
        return Ok(Vec::new());
    };
    if !p.busy() {
        return Ok(Vec::new());
    }
    let mut labels = Labels::default();
    let title = labels.set("title", Msg("server.care.plan"));
    let cron = labels.set("cron", Msg("server.care.once"));
    Ok(vec![
        labels.show(json!({"id":p.id,"title":title,"targets":p.spec.servers.iter().map(|r|r.node.clone()).collect::<Vec<_>>(),
        "action":"maintenance","builtin":"maintenance","next":[p.spec.start],"paused":p.state=="paused","cron":cron,"zone":"UTC"}),&["title","cron"]),
    ])
}

pub(super) async fn call(s: &Web, source: Origin, action: &str, data: Value) -> Result<Value> {
    let db = &s.node.db;
    match action {
        "care-options" => return options(s, &source, text(&data, "node")?).await,
        "care-plan" => return Ok(review(s, source, &data).await?.public()),
        "care-status" => {
            let Some(mut plan) = db.load::<Plan>(SLOT).await? else {
                return Ok(json!({"plan":null}));
            };
            if !source.manages(&plan.source) {
                return Ok(json!({"plan":null,"busy":plan.busy()}));
            }
            if let Some(policy) = source.policy(s).await? {
                plan.spec.rights(&policy, false)?;
            }
            plan.interrupted(s.maintenance.boot);
            return Ok(json!({"plan":plan.public()}));
        }
        _ => {}
    }
    let prepared = if action == "care-start" {
        ensure!(
            !db.load::<Plan>(SLOT)
                .await?
                .as_ref()
                .is_some_and(Plan::busy),
            crate::language::Msg("server.automation.finish_plan")
        );
        let p = review(s, source.clone(), &data).await?;
        validate(&p, &data)?;
        Some(p)
    } else {
        None
    };
    ensure!(
        data["confirm"] == true,
        crate::language::Msg("server.automation.confirm")
    );
    let _hold = s.maintenance.care.lock().await;
    let mut prior = db.load::<Plan>(SLOT).await?;
    let mut plan = if let Some(p) = prepared {
        ensure!(
            !prior.as_ref().is_some_and(|r| r.busy() || r.id == p.id),
            crate::language::Msg("server.automation.already")
        );
        p
    } else {
        let mut p = prior
            .take()
            .ok_or(crate::language::Msg("server.automation.plan_changed"))?;
        p.check_control(&data, s.maintenance.boot)?;
        ensure!(
            source.manages(&p.source),
            crate::language::Msg("server.automation.plan_owner")
        );
        p
    };
    match action {
        "care-start" => plan.state = "waiting".into(),
        "care-resume" => {
            ensure!(
                plan.state == "paused" && plan.spec.end > now(),
                crate::language::Msg("server.automation.resume")
            );
            ensure!(
                !plan.risk() || data["impact"] == true,
                crate::language::Msg("server.automation.confirm_impact")
            );
            plan.recheck(s).await?;
            plan.state = "waiting".into();
            plan.cycle += 1;
            plan.message.clear();
            plan.labels = Labels::default();
            if let Some(index) = plan.next() {
                plan.steps[index].state = "waiting".into();
            }
        }
        "care-stop" => {
            match plan.state.as_str() {
                "waiting" => plan.pause(),
                "running" => plan.state = "stopping".into(),
                "paused" => {
                    plan.state = "cancelled".into();
                    plan.cycle += 1;
                }
                _ => bail!(crate::language::Msg("server.automation.cannot_stop")),
            }
            plan.message = plan.labels.set(
                "message",
                Msg(if plan.state == "cancelled" {
                    "server.care.cancel_steps"
                } else {
                    "server.care.requested"
                }),
            );
        }
        _ => bail!(crate::language::Msg("server.automation.maintenance_action")),
    }
    db.save(SLOT, &plan).await?;
    drop(_hold);
    db.record_text(
        "schedule",
        Some(("local", "owner", "done")),
        Text {
            key: match action {
                "care-start" => "server.care.start",
                "care-resume" => "server.care.resume",
                _ => "server.care.stop",
            },
            args: json!({"name":source.name}),
        },
    )
    .await?;
    if plan.state == "waiting" {
        kick(s);
    }
    if matches!(plan.state.as_str(), "cancelled" | "paused") {
        notify(s, &plan).await?;
    }
    Ok(plan.public())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reviewed_destinations_and_legacy_steps_preserve_their_identity() {
        let server = Server {
            node: "host-a".into(),
            channels: ["discord", "mail", "telegram", "webhook"]
                .map(str::to_owned)
                .to_vec(),
            ..Default::default()
        };
        let wire = json!({"Получатели":format!("{} · {}",server.node,server.channels.join(", "))});
        let mut labels = crate::review_text::ReviewText::default();
        labels.lines("Получатели", vec![recipient_line(&server).unwrap()]);
        for (tag, mail, webhook) in [
            ("en", "Email", "Webhook"),
            ("de", "E-Mail", "Webhook"),
            ("ru", "Электронная почта", "Вебхук"),
        ] {
            let view = crate::language::resolve("panel", tag)
                .scope(async { labels.show(&wire) })
                .await;
            let row = &view["Получатели"];
            assert_eq!(
                row["value"],
                format!("host-a · Discord, {mail}, Telegram, {webhook}")
            );
            assert_eq!(row["lines"].as_array().unwrap().len(), 1);
        }
        assert_eq!(
            wire["Получатели"],
            "host-a · discord, mail, telegram, webhook"
        );
        assert!(recipient_line(&Server::default()).is_none());
        let problem = app(&json!([]), "local:prod").unwrap_err();
        assert_eq!(
            crate::problem::presentation(&problem).unwrap().key,
            "server.deploy.missing"
        );

        let mut step = Step::new(0, "backup", "local:prod", Text::literal("stored"));
        step.labels = Labels::default();
        step.state = "failed".into();
        step.dispatch = Some(("backup-create".into(), json!({"request_id":"prior"})));
        let historical = json!(step);
        let shown = crate::language::resolve("panel", "de")
            .scope(async { step.public() })
            .await;
        assert_eq!(shown["recovery"], "unknown");
        assert_eq!(shown["labels"]["label"]["key"], "server.detail.original");
        assert!(shown.get("dispatch").is_none());
        assert_eq!(json!(step), historical);
    }
}
