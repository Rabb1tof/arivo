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
    fn read(data: &Value) -> Result<Self> {
        let settings: Self = serde_json::from_value(data["settings"].clone())
            .map_err(|e| Msg("server.automation.profile_fields").because(e))?;
        settings.validate()?;
        Ok(settings)
    }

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
            serde_json::from_value(data["only"].clone())
                .map_err(|e| Msg("server.automation.fields").because(e))?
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
    // Supplementary metadata from an agent may translate the visible
    // reason. Keep the original value in the reviewed plan fingerprint.
    #[serde(skip)]
    reason_label: Option<Text>,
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
            reason_label: None,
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
            (
                "reason",
                self.reason_label.as_ref().or(self.reason.as_ref()),
            ),
        ] {
            if let Some(text) = value {
                let proxy = (self.key == "proxy"
                    && matches!(key, "before" | "desired")
                    && text.args["value"] == "none")
                    .then(|| Msg("server.profile.no_proxy").presentation());
                let caption = proxy.as_ref().unwrap_or(text);
                row["labels"][key] = json!(caption);
                row[key] = json!(caption.to_string());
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
        if p["blocked_labels"].as_array().map(Vec::len) == p["blocked"].as_array().map(Vec::len) {
            row.reason_label = Text::from_server(&p["blocked_labels"][0])
                .filter(|text| text.key.starts_with("server.package."));
        }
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
        let title = jobs::profile_title(id).english();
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
                let mut row = Row::new(
                    key,
                    Msg("server.profile.ssh"),
                    Msg("server.profile.unset"),
                    Msg("server.profile.ready"),
                    false,
                )
                .manual("ssh-users", help);
                if !reason.is_empty()
                    && let Some(label) = Text::from_server(&status["labels"]["reason"])
                        .filter(|label| label.key.starts_with("server.ssh_check."))
                {
                    row.reason_label = Some(Text {
                        key: "server.profile.ssh_reason",
                        args: json!({"reason":label}),
                    });
                }
                row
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
            row.reason_label = None;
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
            jobs::schedule_profile_backup(s, request).await?;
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

fn exception_fields(keys: &[String]) -> Text {
    let labels = keys
        .iter()
        .map(|key| match key.as_str() {
            "metrics" => Msg("server.profile.metrics").into(),
            "retention" => Msg("server.profile.retention").into(),
            "alerts" => Msg("server.profile.alerts").into(),
            "proxy" => Msg("server.profile.proxy").into(),
            "ssh" => Msg("server.profile.ssh").into(),
            "backup" => Msg("server.profile.schedule").into(),
            _ => match key.strip_prefix("package:") {
                Some(package) => Text {
                    key: "server.profile.exception_package",
                    args: json!({"package":package}),
                },
                None => Text::literal(key),
            },
        })
        .collect::<Vec<_>>();
    Text::list(&labels).unwrap_or_else(|| {
        if keys.is_empty() {
            Msg("server.profile.no_exceptions").into()
        } else {
            Text::literal(keys.join(", "))
        }
    })
}

pub(super) async fn describe(
    s: &Web,
    action: &str,
    data: &Value,
    details: &mut Value,
    labels: &mut crate::review_text::ReviewText,
) -> Result<()> {
    if action == "profile-save" {
        let settings = Settings::read(data)?;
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
                    .map(|r| format!(
                        "{} · {} → {}",
                        r.label.english(),
                        r.before.english(),
                        r.desired.english()
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        } else if action == "profile-exceptions" {
            let keys: Vec<String> = serde_json::from_value(data["exceptions"].clone())
                .map_err(|e| Msg("server.automation.exceptions").because(e))?;
            ensure!(
                keys.iter().all(|k| profile.settings.keys().contains(k)),
                crate::language::Msg("server.automation.exceptions")
            );
            labels.set("Сохранить на узле", exception_fields(&keys));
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
        let settings = Settings::read(&data)?;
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
            let exceptions: Vec<String> = serde_json::from_value(data["exceptions"].clone())
                .map_err(|e| Msg("server.automation.exceptions").because(e))?;
            ensure!(
                data["plan"] == report.plan
                    && unique(&exceptions, 24)
                    && exceptions
                        .iter()
                        .all(|k| report.rows.iter().any(|r| r.key == *k)),
                crate::language::Msg("server.automation.check_exceptions")
            );
            db.save(&exception_key(id, node), &exceptions).await?;
            let message = Text {
                key: "server.profile.saved_exceptions",
                args: json!({"name":report.profile.settings.name,"fields":exception_fields(&exceptions)}),
            };
            db.record_text("schedule", Some((node, "owner", "done")), message)
                .await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn all_exception_labels_keep_the_profile_name_and_the_review_order() {
        let mut keys = (0..12)
            .map(|i| format!("package:part-{i:02}"))
            .collect::<Vec<_>>();
        keys.extend(
            ["backup", "metrics", "ssh", "retention", "alerts", "proxy"].map(str::to_owned),
        );
        let fields = exception_fields(&keys);
        let message = Text {
            key: "server.profile.saved_exceptions",
            args: json!({"fields":fields,"name":"Profil {fields}"}),
        };
        let checked = Text::from_server(&json!(message)).unwrap();
        let mut labels = crate::review_text::ReviewText::default();
        labels.set("Сохранить на узле", fields);
        let original = json!({"Сохранить на узле":keys.join(", ")});
        for (tag, recording) in [
            ("de", "Verlaufsaufzeichnung"),
            ("ru", "Запись истории"),
            ("en", "History recording"),
        ] {
            let language = crate::language::resolve("panel", tag);
            let event = checked.render(language);
            let shown = language.scope(async { labels.show(&original) }).await;
            let detail = field(&shown["Сохранить на узле"], "value");
            assert!(
                event.contains("Profil {fields}")
                    && event.contains(detail)
                    && detail.contains(recording)
            );
            let mut from = 0;
            for k in keys.iter().take(12) {
                let name = k.strip_prefix("package:").unwrap();
                from += detail[from..].find(name).unwrap() + name.len();
            }
            assert!(detail[from..].contains(recording));
        }
        assert_eq!(original["Сохранить на узле"], keys.join(", "));
        assert_eq!(exception_fields(&[]).key, "server.profile.no_exceptions");
    }

    #[tokio::test]
    async fn agent_captions_do_not_enter_the_review_fingerprint() -> Result<()> {
        let original = Text::original("old package explanation {name}");
        let mut row = Row::new(
            "package:tree",
            Text::literal("tree"),
            Msg("server.profile.absent"),
            Msg("server.profile.installed"),
            false,
        )
        .manual("system", original);
        let proof = serde_json::to_vec(&row)?;
        row.reason_label = Some(Msg("server.package.busy").into());
        let shown = crate::language::resolve("panel", "de")
            .scope(async { row.public() })
            .await;
        assert!(field(&shown, "reason").contains("Paketmanager"));
        assert_eq!(shown["labels"]["reason"]["key"], "server.package.busy");
        assert_eq!(serde_json::to_vec(&row)?, proof);
        let proxy = Row::new(
            "proxy",
            Msg("server.profile.proxy"),
            Text::literal("none"),
            Text::literal("caddy"),
            false,
        );
        let shown = crate::language::resolve("panel", "ru")
            .scope(async { proxy.public() })
            .await;
        assert_eq!(shown["before"], "Без прокси");
        assert_eq!(shown["desired"], "caddy");
        assert_eq!(json!(proxy)["before"]["args"]["value"], "none");
        Ok(())
    }
}
