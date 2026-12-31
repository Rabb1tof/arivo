//! A profile is a portable allow-list of settings. Bindings and exceptions
//! only belong to the target node. No SSH keys, recipients, credentials,
//! deployment IDs or arbitrary commands are accepted in the definition.
use super::super::jobs;
use super::*;
use crate::language::{Msg, Text};
use crate::schedule::Schedule;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    cron: String,
    zone: String,
    verify: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    name: String,
    packages: Vec<String>,
    minutes: Option<u32>,
    retention: Option<u16>,
    thresholds: Option<[u8; 3]>,
    proxy: Option<String>,
    managed_ssh: bool,
    backup: Option<Backup>,
}
#[derive(Serialize, Deserialize)]
struct Profile {
    id: Uuid,
    revision: Uuid,
    settings: Settings,
    // Existing and owner-defined profiles are shared definitions. Personal
    // drafts belong to the issuing principal, independently of display names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    author: Option<Uuid>,
}
impl Profile {
    fn visible(&self, source: &Origin) -> bool {
        source.owner || self.author.is_none() || self.author == source.member
    }
    fn public(&self) -> Value {
        json!({"id":self.id,"revision":self.revision,"settings":self.settings})
    }
}

impl Settings {
    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<_> = self
            .packages
            .iter()
            .map(|name| format!("package:{name}"))
            .collect();
        for (key, enabled) in [
            ("metrics", self.minutes.is_some()),
            ("retention", self.retention.is_some()),
            ("alerts", self.thresholds.is_some()),
            ("proxy", self.proxy.is_some()),
            ("ssh", self.managed_ssh),
            ("backup", self.backup.is_some()),
        ] {
            if enabled {
                keys.push(key.into())
            }
        }
        keys
    }
    fn validate(&self) -> Result<()> {
        named(&self.name)?;
        ensure!(
            !self.keys().is_empty(),
            crate::language::Msg("server.automation.select_fields")
        );
        ensure!(
            unique(&self.packages, 12)
                && self
                    .packages
                    .iter()
                    .all(|n| crate::packages::COMPONENTS.contains(&n.as_str())),
            crate::language::Msg("server.automation.components_limit")
        );
        ensure!(
            self.minutes.is_none_or(|m| matches!(m, 1 | 5)),
            crate::language::Msg("server.automation.interval")
        );
        ensure!(
            self.retention.is_none_or(|d| (1..=3650).contains(&d)),
            crate::language::Msg("server.automation.retention")
        );
        ensure!(
            self.thresholds
                .as_ref()
                .is_none_or(|t| t.iter().all(|v| (1..=100).contains(v))),
            crate::language::Msg("server.automation.thresholds")
        );
        ensure!(
            self.proxy
                .as_deref()
                .is_none_or(|e| matches!(e, "none" | "traefik" | "caddy")),
            crate::language::Msg("server.automation.proxy")
        );
        if let Some(b) = &self.backup {
            Schedule::parse(&b.cron, &b.zone)?.next(now())?;
        }
        Ok(())
    }
    fn rights(&self, policy: &Policy, action: &str, data: &Value) -> Result<()> {
        let node = text(data, "node")?;
        let apply = action == "profile-apply";
        let selection: Vec<String> = if apply {
            serde_json::from_value(data["only"].clone())?
        } else {
            vec![]
        };
        let selected = |key: &str| selection.iter().any(|k| k == key);
        let require = |scope, name, params: &Value| check(Some(policy), scope, name, node, params);
        for component in &self.packages {
            let arg = json!({"component":component});
            require("node", "package-install-plan", &arg)?;
            if selected(&format!("package:{component}")) {
                require("node", "package-install", &arg)?;
            }
        }
        for (enabled, key, scope, read, write) in [
            (
                self.minutes.is_some(),
                "metrics",
                "node",
                "storage",
                "save-storage",
            ),
            (
                self.retention.is_some(),
                "retention",
                "node",
                "cleanup-policy",
                "save-cleanup",
            ),
            (
                self.thresholds.is_some(),
                "alerts",
                "panel",
                "channels",
                "rules-set",
            ),
            (self.proxy.is_some(), "proxy", "node", "proxy", ""),
            (self.managed_ssh, "ssh", "node", "ssh-users", ""),
        ] {
            if enabled {
                require(scope, read, &json!({}))?;
                if !write.is_empty() && selected(key) {
                    require(scope, write, &json!({}))?;
                }
            }
        }
        if let Some(backup) = &self.backup {
            let id = field(data, "instance");
            ensure!(
                id.is_empty() || project_visible(policy, node, id),
                crate::language::Msg("server.automation.target")
            );
            for (scope, name) in [
                ("node", "backup-status"),
                ("node", "projects"),
                ("panel", "jobs"),
            ] {
                require(scope, name, &json!({}))?;
            }
            if selected("backup") {
                require("panel", "job-save", &json!({}))?;
                let arg = json!({"id":text(data,"instance")?});
                require("node", "backup-create", &arg)?;
                if backup.verify {
                    require("node", "backup-verify", &arg)?;
                }
            }
        }
        Ok(())
    }
}

async fn load(s: &Web, id: Uuid) -> Result<Profile> {
    s.node
        .db
        .load(&format!("profile:{id}"))
        .await?
        .ok_or_else(|| crate::language::Msg("server.automation.profile_removed").into())
}
pub(super) async fn authorize(
    s: &Web,
    p: &Policy,
    origin: &Origin,
    action: &str,
    data: &Value,
) -> Result<()> {
    if action == "profile-list" || (action == "profile-save" && field(data, "id").is_empty()) {
        return Ok(());
    }
    let profile = load(s, uuid(data)?).await?;
    ensure!(
        profile.visible(origin),
        crate::language::Msg("server.automation.profile")
    );
    if matches!(
        action,
        "profile-review" | "profile-exceptions" | "profile-apply"
    ) {
        let config = profile.settings;
        config.rights(p, action, data)?;
        if config.thresholds.is_some() || config.backup.is_some() {
            // These nested operations are hub-wide in the base registry.
            let nodes = s.fleet.nodes(&s.node).await?;
            ensure!(
                nodes
                    .as_array()
                    .is_some_and(|v| v.iter().all(|x| p.permits(field(x, "id"), ""))),
                crate::language::Msg("server.automation.all_servers")
            );
        }
    }
    Ok(())
}

// Only stable values enter the plan. Render a separate copy for readers.
#[derive(Serialize)]
struct Row {
    key: String,
    label: Text,
    before: Text,
    desired: Text,
    state: &'static str,
    reason: Option<Text>,
    link: &'static str,
    impact: bool,
    #[serde(skip)]
    request: Value,
}
impl Row {
    fn new(
        key: &str,
        label: impl Into<Text>,
        before: impl Into<Text>,
        desired: impl Into<Text>,
        matched: bool,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            before: before.into(),
            desired: desired.into(),
            state: if matched { "matched" } else { "change" },
            reason: None,
            link: "",
            impact: false,
            request: Value::Null,
        }
    }
    fn manual(mut self, link: &'static str, message: impl Into<Text>) -> Self {
        self.state = "manual";
        self.link = link;
        self.reason = Some(message.into());
        self
    }
    fn public(&self) -> Value {
        let mut row = json!(self);
        for (key, value) in [
            ("label", Some(&self.label)),
            ("before", Some(&self.before)),
            ("desired", Some(&self.desired)),
            ("reason", self.reason.as_ref()),
        ] {
            if let Some(text) = value {
                row["labels"][key] = row[key].take();
                row[key] = json!(text.to_string());
            } else {
                row[key] = json!("");
            }
        }
        row
    }
}
async fn package(s: &Web, node: &str, name: &str, created: i64) -> Result<Row> {
    let p = command(
        s,
        node,
        "package-install-plan",
        json!({"component":name,"start":created,"end":created+1800}),
    )
    .await?;
    let list = p["changes"]
        .as_array()
        .ok_or(crate::language::Msg("server.automation.unsupported_os"))?;
    let mut row = Row::new(
        &format!("package:{name}"),
        Text::literal(name),
        Msg("server.profile.absent"),
        Msg("server.profile.installed"),
        false,
    );
    if let Some(reason) = p["blocked"]
        .as_array()
        .and_then(|v| v.first())
        .and_then(Value::as_str)
    {
        return Ok(row.manual("system", Text::original(reason)));
    }
    if list.is_empty() {
        row.state = "matched";
        row.before.clone_from(&row.desired);
    } else {
        row.desired = Text::literal(
            list.iter()
                .map(|x| format!("{} {}", field(x, "id"), field(x, "version")))
                .collect::<Vec<_>>()
                .join(", "),
        );
        row.impact = p["possible_reboot"] == true;
        row.reason = Some(Text {
            key: "server.profile.install",
            args: json!({"count":list.len()}),
        });
        row.request = json!({"component":name,"transaction":p["transaction"],"plan":p["plan"],"start":p["start"],"end":p["end"],"confirm":true});
    }
    Ok(row)
}

fn schedule_matches(row: &Value, id: &str, server: &str) -> bool {
    row["action"] == "backup" && row["instance"] == id && row["targets"] == json!([server])
}

async fn backup(s: &Web, node: &str, id: &str, goal: &Backup) -> Result<Row> {
    let mut row = Row::new(
        "backup",
        Msg("server.profile.schedule"),
        Msg("server.profile.unset"),
        Text {
            key: if goal.verify {
                "server.profile.checked"
            } else {
                "server.profile.unchecked"
            },
            args: json!({"cron":goal.cron,"zone":goal.zone}),
        },
        false,
    );
    if !instance(id) {
        return Ok(row.manual("project", Msg("server.profile.choose")));
    }
    let projects = command(s, node, "projects", json!({})).await?;
    let selected = projects
        .as_array()
        .and_then(|rows| {
            rows.iter()
                .find(|p| p["id"] == id && p["method"] == "compose")
        })
        .ok_or(crate::language::Msg("server.automation.compose_instance"))?;
    let status = command(s, node, "backup-status", json!({})).await?;
    if status["installed"] != true || !status["settings"].is_object() {
        return Ok(row.manual("backups", Msg("server.profile.storage")));
    }
    let target = crate::backups::Approval::from_status(&status, &selected["runtime"])?;
    let current = s
        .node
        .db
        .list::<Value>("job:")
        .await?
        .into_iter()
        .find(|job| schedule_matches(job, id, node));
    if let Some(job) = current {
        if job["cron"] == goal.cron
            && job["zone"] == goal.zone
            && job["paused"] == false
            && job["verify"] == goal.verify
            && job["backup"]["destination"] == target.destination
            && job["backup"]["lineage"] == target.lineage
            && job["backup"]["running"] == target.running
        {
            row.state = "matched";
            row.before.clone_from(&row.desired);
        } else {
            row.before =
                Text::literal(format!("{} · {}", field(&job, "cron"), field(&job, "zone")));
            return Ok(row.manual("jobs", Msg("server.profile.job")));
        }
    } else {
        row.impact = true;
        row.reason = Some(Text {
            key: if target.running {
                "server.profile.running"
            } else {
                "server.profile.stopped"
            },
            args: json!({"destination":&target.destination[..12]}),
        });
        let title = Text {
            key: "server.profile.backup",
            args: json!({"id":id}),
        }
        .english();
        row.request = json!({"job":{"title":title,"targets":[node],"action":"backup","instance":id,"verify":goal.verify,"backup":target,
            "cron":goal.cron,"zone":goal.zone,"paused":false,"notify":true}});
    }
    Ok(row)
}

async fn compare(
    s: &Web,
    node: &str,
    id: &str,
    settings: &Settings,
    key: &str,
    created: i64,
) -> Result<Row> {
    if let Some(name) = key.strip_prefix("package:") {
        return package(s, node, name, created).await;
    }
    let row = match key {
        "metrics" => {
            let current = command(s, node, "storage", json!({})).await?;
            let minutes = settings
                .minutes
                .ok_or(crate::language::Msg("server.automation.frequency"))?;
            let before = current["minutes"]
                .as_u64()
                .ok_or(Msg("server.profile.no_data"))?;
            let display = |n: u64| Text {
                key: "server.profile.minutes",
                args: json!({"count":n}),
            };
            let mut r = Row::new(
                key,
                Msg("server.profile.metrics"),
                display(before),
                display(minutes.into()),
                before == u64::from(minutes),
            );
            r.request = json!({"minutes":minutes});
            r
        }
        "retention" => {
            let saved = command(s, node, "cleanup-policy", json!({})).await?;
            let mut current = saved["policy"].clone();
            let days = settings
                .retention
                .ok_or(crate::language::Msg("server.automation.days"))?;
            let periods = current["days"]
                .as_array()
                .ok_or(crate::language::Msg("server.automation.storage"))?;
            ensure!(
                periods.len() == 4 && periods.iter().all(Value::is_u64),
                Msg("server.automation.storage")
            );
            let desired = Text {
                key: "server.profile.days",
                args: json!({"count":days}),
            };
            let matched = periods.iter().all(|d| *d == days);
            let before = if matched {
                desired.clone()
            } else {
                Text {
                    key: "server.profile.periods",
                    args: json!({"logs":periods[0],"images":periods[1],"files":periods[2],"releases":periods[3]}),
                }
            };
            let mut r = Row::new(
                key,
                Msg("server.profile.retention"),
                before,
                desired,
                matched,
            );
            if current["mode"] == "auto" && r.state == "change" {
                return Ok(r.manual("cleanup", Msg("server.profile.auto")));
            }
            let Some(revision) = saved["revision"].as_str() else {
                return Ok(r.manual("cleanup", Msg("server.profile.upgrade")));
            };
            current["days"] = json!([days, days, days, days]);
            r.request =
                json!({"policy":current, "expected":saved["policy"], "expected_revision":revision});
            r
        }
        "alerts" => {
            let mut current = s
                .notify
                .call(&s.node, "channels", json!({"node":node}))
                .await?["rules"]
                .clone();
            let desired = settings
                .thresholds
                .ok_or(crate::language::Msg("server.automation.no_thresholds"))?;
            let thresholds = |items: &Value| Text {
                key: "server.profile.thresholds",
                args: json!({"cpu":items[0],"memory":items[1],"disk":items[2]}),
            };
            let before = &current["thresholds"];
            ensure!(
                before
                    .as_array()
                    .is_some_and(|v| v.len() == 3 && v.iter().all(Value::is_u64)),
                Msg("server.automation.no_thresholds")
            );
            let mut r = Row::new(
                key,
                Msg("server.profile.alerts"),
                thresholds(before),
                thresholds(&json!(desired)),
                *before == json!(desired),
            );
            current["thresholds"] = json!(desired);
            r.request = json!({"node":node,"rules":current});
            r
        }
        "ssh" => {
            let status = command(s, node, "ssh-users", json!({})).await?;
            if status["managed"] == true {
                Row::new(
                    key,
                    Msg("server.profile.ssh"),
                    Msg("server.profile.ready"),
                    Msg("server.profile.ready"),
                    true,
                )
            } else {
                let reason = field(&status, "reason");
                let help = if reason.is_empty() {
                    Msg("server.profile.ssh_help").presentation()
                } else {
                    let reason = Text::from_server(&status["reason_presentation"])
                        .unwrap_or_else(|| Text::original(reason));
                    Text {
                        key: "server.profile.ssh_reason",
                        args: json!({"reason":reason}),
                    }
                };
                Row::new(
                    key,
                    Msg("server.profile.ssh"),
                    Msg("server.profile.unset"),
                    Msg("server.profile.ready"),
                    false,
                )
                .manual("ssh-users", help)
            }
        }
        "proxy" => {
            let status = command(s, node, "proxy", json!({})).await?;
            let engine = text(&status, "engine")?;
            let goal = settings
                .proxy
                .as_deref()
                .ok_or(Msg("server.automation.no_proxy"))?;
            let r = Row::new(
                key,
                Msg("server.profile.proxy"),
                Text::literal(engine),
                Text::literal(goal),
                engine == goal,
            );
            if r.state == "change" || status["pending"].is_object() {
                r.manual("proxy", Msg("server.profile.network"))
            } else {
                r
            }
        }
        "backup" => {
            backup(
                s,
                node,
                id,
                settings
                    .backup
                    .as_ref()
                    .ok_or(crate::language::Msg("server.automation.no_schedule"))?,
            )
            .await?
        }
        _ => bail!(crate::language::Msg("server.automation.field")),
    };
    Ok(row)
}
fn exception_key(profile: Uuid, node: &str) -> String {
    format!("exceptions:{profile}:{node}")
}

struct Review {
    profile: Profile,
    server: String,
    created: i64,
    exceptions: Vec<String>,
    rows: Vec<Row>,
    plan: String,
    bindings: Vec<String>,
}
impl Review {
    fn public(&self) -> Value {
        json!({"profile":self.profile.public(),"name":self.server,"created":self.created,"exceptions":self.exceptions,
            "rows":self.rows.iter().map(Row::public).collect::<Vec<_>>(),"plan":self.plan,"instances":self.bindings})
    }
    fn selected(&self, data: &Value) -> Result<Vec<&Row>> {
        ensure!(
            data["plan"] == self.plan,
            crate::language::Msg("server.automation.compare")
        );
        let choices: Vec<String> = serde_json::from_value(data["only"].clone())
            .map_err(|e| crate::language::Msg("server.automation.fields").because(e))?;
        ensure!(
            !choices.is_empty() && unique(&choices, 24),
            crate::language::Msg("server.automation.unique")
        );
        let rows: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.state == "change" && choices.contains(&r.key))
            .collect();
        ensure!(
            choices.len() == rows.len(),
            crate::language::Msg("server.automation.available_changes")
        );
        ensure!(
            data["confirm"] == true && (!rows.iter().any(|r| r.impact) || data["impact"] == true),
            crate::language::Msg("server.automation.downtime")
        );
        Ok(rows)
    }
}
async fn review(s: &Web, data: &Value, profile: Profile) -> Result<Review> {
    let node = text(data, "node")?;
    let host = target(s, node).await?;
    ensure!(
        host["control"] == true && host["online"] == true,
        crate::language::Msg("server.automation.control")
    );
    let id = field(data, "instance");
    ensure!(
        id.is_empty() || profile.settings.backup.is_some() && instance(id),
        crate::language::Msg("server.automation.target_instance")
    );
    let created = data["created"].as_i64().unwrap_or_else(now);
    ensure!(
        (now() - 900..=now()).contains(&created),
        crate::language::Msg("server.automation.comparison")
    );
    let exceptions: Vec<String> = s
        .node
        .db
        .load(&exception_key(profile.id, node))
        .await?
        .unwrap_or_default();
    let mut rows = Vec::new();
    for key in profile.settings.keys() {
        // Legacy agents may still supply a plain reason. Keep its source
        // language fixed across the review and the confirmation.
        let mut row = match crate::language::resolve("panel", "en")
            .scope(compare(s, node, id, &profile.settings, &key, created))
            .await
        {
            Ok(row) => row,
            Err(e) => {
                let (name, link) = match key.as_str() {
                    "ssh" => (Msg("server.profile.ssh").into(), "ssh-users"),
                    "proxy" => (Msg("server.profile.proxy").into(), "proxy"),
                    "backup" => (Msg("server.profile.schedule").into(), "backups"),
                    "alerts" => (Msg("server.profile.alerts").into(), "alerts"),
                    "retention" => (Msg("server.profile.retention").into(), "cleanup"),
                    "metrics" => (Msg("server.profile.metrics").into(), "metric-settings"),
                    _ => (Text::literal(key.trim_start_matches("package:")), "system"),
                };
                Row::new(
                    &key,
                    name,
                    Msg("server.profile.no_data"),
                    Msg("server.profile.check"),
                    false,
                )
                .manual(link, crate::problem::short_detail(&e, 240))
            }
        };
        if exceptions.contains(&key) {
            row.state = "excluded";
            row.reason = Some(Msg("server.profile.exception").into());
        }
        rows.push(row);
    }
    let bindings = if profile.settings.backup.is_some() {
        command(s, node, "projects", json!({}))
            .await
            .unwrap_or_default()
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["method"] == "compose")
            .map(|p| field(p, "id").to_owned())
            .collect()
    } else {
        vec![]
    };
    let plan = digest(serde_json::to_vec(&(
        node,
        id,
        created,
        &profile,
        &exceptions,
        &rows,
        rows.iter().map(|r| &r.request).collect::<Vec<_>>(),
    ))?);
    Ok(Review {
        profile,
        server: host_name(&host),
        created,
        rows,
        exceptions,
        plan,
        bindings,
    })
}

async fn apply_one(s: &Web, source: &Origin, data: &Value, plan: &Review, row: &Row) -> Result<()> {
    let node = text(data, "node")?;
    let id = field(data, "instance");
    let host = target(s, node).await?;
    ensure!(
        host["control"] == true && host["online"] == true,
        crate::language::Msg("server.key.unavailable")
    );
    let settings = &plan.profile.settings;
    let actual = compare(s, node, id, settings, &row.key, plan.created).await?;
    if actual.state == "matched" && row.key != "retention" {
        return Ok(());
    }
    ensure!(
        actual.state == "change" && actual.request == row.request,
        crate::language::Msg("server.automation.values")
    );
    if let Some(policy) = source.policy(s).await? {
        check(Some(&policy), "panel", "profile-apply", node, data)?;
        settings.rights(&policy, "profile-apply", data)?;
    }
    let mut request = row.request.clone();
    match row.key.as_str() {
        "metrics" => {
            command(s, node, "save-storage", request).await?;
        }
        "retention" => {
            command(s, node, "save-cleanup", request).await?;
        }
        "alerts" => {
            s.notify.call(&s.node, "rules-set", request).await?;
        }
        "backup" => {
            jobs::manage(s, "job-save", request).await?;
        }
        key if key.starts_with("package:") => {
            request["impact"] = json!(data["impact"] == true);
            let result = command(s, node, "package-install", request).await?;
            ensure!(
                result["unchanged"] == true || result["applied"] == true,
                crate::language::Msg("server.automation.installed_packages")
            );
        }
        _ => bail!(crate::language::Msg("server.automation.compare_only")),
    }
    let saved = compare(s, node, id, settings, &row.key, plan.created).await?;
    ensure!(
        saved.state == "matched",
        crate::language::Msg("server.automation.result_check")
    );
    Ok(())
}

pub(super) async fn describe(
    s: &Web,
    action: &str,
    data: &Value,
    details: &mut Value,
    labels: &mut crate::review_text::ReviewText,
) -> Result<()> {
    if action == "profile-save" {
        let settings: Settings = serde_json::from_value(data["settings"].clone())?;
        settings.validate()?;
        details["Профиль"] = json!(settings.name);
    } else if matches!(
        action,
        "profile-apply" | "profile-exceptions" | "profile-delete"
    ) {
        let profile = load(s, uuid(data)?).await?;
        details["Профиль"] = json!(profile.settings.name);
        if action == "profile-apply" {
            let report = review(s, data, profile).await?;
            let rows = report.selected(data)?;
            labels.lines(
                "Изменения",
                rows.iter()
                    .map(|r| Text {
                        key: "server.profile.change",
                        args: json!({"field":r.label,"before":r.before,"desired":r.desired}),
                    })
                    .collect(),
            );
            details["Изменения"] = json!(
                rows.iter()
                    .map(|r| format!("{} · {} → {}", r.label, r.before, r.desired))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        } else if action == "profile-exceptions" {
            let keys: Vec<String> = serde_json::from_value(data["exceptions"].clone())?;
            ensure!(
                keys.iter().all(|k| profile.settings.keys().contains(k)),
                crate::language::Msg("server.automation.exceptions")
            );
            details["Сохранить на узле"] = json!(keys.join(", "));
        }
    }
    Ok(())
}

pub(super) async fn call(s: &Web, source: Origin, action: &str, data: Value) -> Result<Value> {
    let db = &s.node.db;
    if action == "profile-list" {
        return Ok(
            json!({"profiles":db.list::<Profile>("profile:").await?.iter().filter(|p|p.visible(&source)).map(Profile::public).collect::<Vec<_>>(),"components":crate::packages::COMPONENTS}),
        );
    }
    let _hold = s.maintenance.profiles.lock().await;
    if action == "profile-save" {
        let settings: Settings = serde_json::from_value(data["settings"].clone())
            .context(crate::language::Msg("server.automation.profile_fields"))?;
        settings.validate()?;
        let mut all = db.list::<Profile>("profile:").await?;
        let mut author = if source.owner { None } else { source.member };
        let id = if field(&data, "id").is_empty() {
            ensure!(
                all.len() < 64,
                crate::language::Msg("server.automation.profile_count")
            );
            Uuid::new_v4()
        } else {
            let id = uuid(&data)?;
            let previous = all
                .iter()
                .find(|p| p.id == id && p.visible(&source))
                .ok_or(crate::language::Msg("server.automation.profile_missing"))?;
            author = previous.author;
            ensure!(
                data["revision"] == json!(previous.revision),
                crate::language::Msg("server.automation.profile_changed")
            );
            all.retain(|p| p.id != id);
            id
        };
        ensure!(
            !all.iter().any(|p| p
                .settings
                .name
                .trim()
                .eq_ignore_ascii_case(settings.name.trim())),
            crate::language::Msg("server.automation.profile_name")
        );
        let profile = Profile {
            id,
            author,
            settings,
            revision: Uuid::new_v4(),
        };
        db.save(&format!("profile:{id}"), &profile).await?;
        db.record_text(
            "schedule",
            None,
            Text {
                key: "server.profile.saved",
                args: json!({"name":profile.settings.name}),
            },
        )
        .await?;
        return Ok(profile.public());
    }
    let id = uuid(&data)?;
    let profile = load(s, id).await?;
    ensure!(
        profile.visible(&source),
        crate::language::Msg("server.automation.profile")
    );
    if action == "profile-delete" {
        ensure!(
            data["confirm"] == true && data["revision"] == json!(profile.revision),
            crate::language::Msg("server.automation.profile_delete")
        );
        db.run(move |c| {
            c.execute(
                "DELETE FROM kv WHERE k=? OR k LIKE ?",
                [format!("profile:{id}"), format!("exceptions:{id}:%")],
            )?;
            Ok(())
        })
        .await?;
        db.record_text(
            "schedule",
            None,
            Text {
                key: "server.profile.deleted",
                args: json!({"name":profile.settings.name}),
            },
        )
        .await?;
        return Ok(json!({"ok":true}));
    }
    let node = text(&data, "node")?;
    let mut report = review(s, &data, profile).await?;
    if let Some(policy) = source.policy(s).await? {
        report
            .bindings
            .retain(|id| project_visible(&policy, node, id));
    }
    match action {
        "profile-review" => Ok(report.public()),
        "profile-exceptions" => {
            let exceptions: Vec<String> = serde_json::from_value(data["exceptions"].clone())?;
            ensure!(
                data["plan"] == report.plan
                    && unique(&exceptions, 24)
                    && exceptions
                        .iter()
                        .all(|k| report.rows.iter().any(|r| r.key == *k)),
                crate::language::Msg("server.automation.check_exceptions")
            );
            db.save(&exception_key(id, node), &exceptions).await?;
            db.record_text("schedule",Some((node,"owner","done")),Text{key:"server.profile.exceptions",
                args:json!({"name":report.profile.settings.name,"fields":exceptions.join(", ")})}).await?;
            Ok(json!({"ok":true,"exceptions":exceptions}))
        }
        "profile-apply" => {
            let selected = report.selected(&data)?;
            let mut applied = vec![];
            for row in selected {
                let result = apply_one(s, &source, &data, &report, row).await;
                let name = &report.profile.settings.name;
                match result {
                    Ok(()) => {
                        applied.push(row.key.clone());
                        db.record_text(
                            "schedule",
                            Some((node, "owner", "done")),
                            Text {
                                key: "server.profile.verified",
                                args: json!({"name":name,"field":row.label}),
                            },
                        )
                        .await?;
                    }
                    Err(e) => {
                        let reason = crate::problem::short_detail(&e, 240);
                        db.record_text(
                            "schedule",
                            Some((node, "owner", "failed")),
                            Text {
                                key: "server.profile.failed",
                                args: json!({"name":name,"field":row.label,"reason":reason}),
                            },
                        )
                        .await?;
                        bail!(Text {
                            key: "server.profile.interrupted",
                            args: json!({"name":name,"field":row.label,"reason":reason,"count":applied.len()})
                        })
                    }
                }
            }
            Ok(json!({"ok":true,"applied":applied.len(),"verified":applied}))
        }
        _ => bail!(crate::language::Msg("server.automation.profile_action")),
    }
}
