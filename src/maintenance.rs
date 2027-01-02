//! Hub-side snapshots and scheduling. Checking never installs software.
use super::Web;
use crate::{
    language::{Msg, Text},
    now,
    software::{Component, Inventory, Scan},
    store::Store,
    util::{digest, field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};
use uuid::Uuid;

#[path = "automation.rs"]
pub(super) mod automation;
#[path = "availability.rs"]
mod availability;
#[path = "batches.rs"]
mod batches;
#[path = "jobs.rs"]
mod jobs;
#[cfg(test)]
pub(super) use jobs::guards::fixture as web_fixture;
#[path = "offers.rs"]
mod offers;
#[cfg(test)]
#[path = "../tests/cases/release_messages.rs"]
mod release_messages;

#[derive(Clone)]
pub(super) struct Maintenance {
    boot: Uuid,
    schedule: Arc<Mutex<()>>,
    backup_queues: Arc<Mutex<BTreeMap<String, Arc<Mutex<()>>>>>,
    probes: Arc<Mutex<BTreeMap<String, Arc<Semaphore>>>>,
    waves: Arc<Mutex<()>>,
    profiles: Arc<Mutex<()>>,
    triggers: Arc<Mutex<()>>,
    care: Arc<Mutex<()>>,
    scans: Arc<Mutex<BTreeMap<String, Arc<Semaphore>>>>,
}
impl Default for Maintenance {
    fn default() -> Self {
        Self {
            boot: Uuid::new_v4(),
            schedule: Default::default(),
            backup_queues: Default::default(),
            probes: Default::default(),
            waves: Default::default(),
            profiles: Default::default(),
            triggers: Default::default(),
            care: Default::default(),
            scans: Default::default(),
        }
    }
}

async fn target(s: &Web, id: &str) -> Result<Value> {
    s.fleet
        .nodes(&s.node)
        .await?
        .as_array()
        .and_then(|nodes| nodes.iter().find(|r| r["id"] == id).cloned())
        .ok_or_else(|| crate::language::Msg("server.automation.connected").into())
}
async fn command(s: &Web, id: &str, action: &str, mut data: Value) -> Result<Value> {
    if !crate::node::Node::read_only(action) {
        data["request_id"] = json!(Uuid::new_v4());
    }
    let reply = if id == "local" {
        s.node.call(action, data).await
    } else {
        s.fleet.call(id, action, &data).await
    }?;
    // Interactive service lists can display a temporary pause. Automated
    // checks must never treat those empty rows as a new inventory.
    ensure!(
        action != "services" || reply["busy"] != true,
        Msg("server.services.busy")
    );
    Ok(reply)
}

// Repeat only the local state transition. A stop request can still change
// the plan during backoff, so re-read it and validate its claim each time.
// No remote call, notification, or external mutation belongs in 'patch'.
async fn commit_progress<T, F>(
    db: &Store,
    gate: &Mutex<()>,
    key: &'static str,
    patch: F,
) -> Result<T>
where
    T: serde::de::DeserializeOwned + Serialize + Send + 'static,
    F: Fn(&mut T) -> Result<()> + Send + 'static + Clone,
{
    let mut pause = Duration::from_millis(100);
    loop {
        let update = patch.clone();
        let result = {
            let _guard = gate.lock().await;
            db.finish_write(move |db| {
                let tx = db.transaction()?;
                let mut current = crate::store::get::<T>(&tx, key)?
                    .ok_or(crate::language::Msg("server.automation.plan"))?;
                update(&mut current)?;
                crate::store::put(&tx, key, &current)?;
                tx.commit()?;
                Ok(current)
            })
            .await
        };
        match result {
            Err(e) if e.is::<rusqlite::Error>() => {
                if pause == Duration::from_millis(100) {
                    eprintln!("Arivo: retrying result storage for {key}");
                }
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(Duration::from_secs(15));
            }
            done => return done,
        }
    }
}

async fn scan_target(s: &Web, id: &str, source: &str) -> Result<Value> {
    ensure!(
        matches!(source, "inventory" | "all" | "apps" | "packages"),
        crate::language::Msg("server.job.source")
    );
    let node = target(s, id).await?;
    ensure!(
        node["online"] == true,
        crate::language::Msg("server.automation.cached")
    );
    ensure!(
        node["control"] == true,
        crate::language::Msg("server.automation.observation")
    );
    Ok(node)
}

async fn inventory(s: &Web, node: &Value, payload: Value) -> Result<(Inventory, Value, Value)> {
    let id = text(node, "id")?;
    let scan: Scan = serde_json::from_value(payload)?;
    let apps = command(s, id, "projects", json!({})).await?;
    let services = command(s, id, "services", json!({"refresh":true})).await?;
    let mut inv = Inventory::build(node, scan, &services, &apps)?;
    let sources: BTreeMap<String, String> = s
        .node
        .db
        .load(&format!("version-source:{id}"))
        .await?
        .unwrap_or_default();
    for row in &mut inv.rows {
        if let Some(key) = sources.get(&row.key()) {
            row.link.clone_from(key);
        }
    }
    Ok((inv, services, apps))
}

fn version(raw: &str) -> Option<semver::Version> {
    semver::Version::parse(raw.strip_prefix('v').unwrap_or(raw)).ok()
}
fn compare(row: &mut Component, candidate: &str) {
    if row.version.is_empty() || candidate.is_empty() {
        row.status = "unknown".into();
        return;
    }
    if row.version == candidate {
        row.status = "unchanged".into();
        return;
    }
    if let (Some(a), Some(b)) = (version(&row.version), version(candidate)) {
        if b > a {
            if b.major > a.major {
                row.major = candidate.into();
                row.status = "major".into();
            } else {
                row.candidate(candidate)
            }
        } else {
            row.status = "unchanged".into()
        }
    } else {
        row.status = "unknown".into();
        row.describe(Msg("server.versions.tags"));
    }
}

fn image_status(item: &Value, app: &str, arch: &str) -> Component {
    let image = field(item, "image");
    let mut row = Component::new("image", field(item, "name"), field(item, "current"), image);
    row.project = app.into();
    row.managed = !app.is_empty();
    row.arch = arch.into();
    let source = field(item, "source");
    if item["available"] == true {
        row.candidate(field(item, "latest"));
        row.describe(Msg(if source == "local" {
            "server.versions.local"
        } else {
            "server.versions.digest"
        }));
        row.restart = true;
    } else {
        let (status, note) = match source {
            "fixed" => ("pinned", "server.versions.fixed"),
            "unknown" => ("unknown", "server.versions.unknown"),
            "local" => ("local", "server.versions.only"),
            _ => ("unchanged", "server.versions.unchanged"),
        };
        row.status = status.into();
        row.describe(Msg(note));
    }
    row
}

// A template offer is reviewed from the primary service. Preserve the actual
// primary digest even if only a companion image changed under the same tag.
fn template_rows(rows: &mut [Component], id: &str, data: &Value) -> Result<()> {
    let meta = &data["template_images"];
    let tag = text(meta, "selected_tag")?;
    let repo = text(meta, "repository")?;
    let group = crate::template_tags::group(id);
    let bad = Msg("server.automation.image_list");
    crate::template_tags::validate_tag(tag)?;
    ensure!(
        data["kind"] == "images"
            && crate::template_tags::catalog_only(id).is_none()
            && meta["services"] == json!(group),
        bad
    );
    let mut digest_incomplete = false;
    for service in group {
        let mut matches = rows.iter().filter(|row| row.name == *service);
        let row = matches.next().ok_or(bad)?;
        digest_incomplete |= row.status == "unknown";
        ensure!(
            matches.next().is_none()
                && crate::versions::image_id(&row.version)
                && (*service != "app"
                    || meta["app_digest"].is_null()
                    || meta["app_digest"] == row.version)
                && (row.available.is_empty() || crate::versions::image_id(&row.available))
                && crate::deploy::image(&row.source)
                && !row.source.contains('@')
                && row
                    .source
                    .rsplit_once(':')
                    .is_some_and(|(source, t)| t == tag
                        && (*service != "app" || source == repo)
                        && (group.len() == 1 || meta["repositories"][service] == source)),
            bad
        );
    }
    let mut linked = None;
    for row in rows.iter_mut().filter(|row| row.name != "app") {
        // The helper service is inventory evidence. Its tag cannot launch
        // an independent update of a linked release or an embedded database.
        if !row.available.is_empty() {
            if crate::template_tags::coupled(id, &row.name) {
                linked = Some((row.name.clone(), row.version.clone(), row.available.clone()));
                row.describe(Msg("server.versions.linked_digest"));
            } else {
                row.describe(Msg("server.versions.template_helper"));
            }
            row.available.clear();
            row.restart = false;
            row.status = "observed".into();
        }
    }
    let app = rows.iter_mut().find(|r| r.name == "app").ok_or(bad)?;
    app.template_image_tags = true;
    // A numeric tag query can succeed while a manifest lookup fails. Do
    // not offer a partial replacement or infer that the old one was withdrawn.
    app.digest_incomplete = digest_incomplete;
    if digest_incomplete {
        app.available.clear();
        app.restart = false;
        app.status = "unknown".into();
        app.describe(Msg("server.versions.unknown"));
    } else if let Some((service, current, digest)) = linked {
        if app.available.is_empty() {
            app.candidate(&digest);
            app.image_offer_service = service;
            app.image_offer_current = current;
            app.restart = true;
        }
        app.describe(Msg("server.versions.linked_digest"));
    }
    let offers = &data["tag_offers"];
    let checked = crate::template_tags::candidates(
        id,
        tag,
        ["tag", "major"]
            .into_iter()
            .filter_map(|key| offers[key].as_str()),
    );
    ensure!(
        offers["tag"] == checked["tag"] && offers["major"] == checked["major"],
        bad
    );
    app.tags_incomplete = offers["incomplete"] != false;
    app.next_tag = field(&checked, "tag").into();
    app.major = field(&checked, "major").into();
    show_tags(app);
    if app.tags_incomplete {
        app.additional(if offers["limited"] == true {
            Msg("server.versions.limit")
        } else {
            Msg("server.versions.incomplete_tags")
        });
    }
    Ok(())
}

fn show_tags(row: &mut Component) {
    if row.next_tag.is_empty() && row.major.is_empty() {
        return;
    }
    if row.available.is_empty() {
        row.status = if row.major.is_empty() {
            "new-tag"
        } else {
            "major"
        }
        .into();
    }
    row.additional(Msg("server.versions.new_tag"));
}

fn apply_versions(inv: &mut Inventory, app: &str, info: Result<Value>) {
    let info = info.and_then(|data| {
        let complete = |row: &Value| {
            ["name", "image", "current", "source"]
                .iter()
                .all(|key| !field(row, key).is_empty())
                && row["available"].is_boolean()
                && (row["available"] == false || !field(row, "latest").is_empty())
        };
        ensure!(
            matches!(field(&data, "kind"), "git" | "settings")
                || data["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().all(complete)),
            crate::language::Msg("server.automation.image_list")
        );
        let mut rows = data["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| image_status(item, app, &inv.arch))
            .collect::<Vec<_>>();
        if data["template_images"]["enabled"] == true {
            let template = inv
                .rows
                .iter()
                .find(|r| r.kind == "template" && r.project == app)
                .ok_or(Msg("server.automation.image_list"))?;
            template_rows(&mut rows, &template.name, &data)?;
        }
        inv.rows.extend(rows);
        Ok(data)
    });
    let Ok(data) = info else {
        let message = crate::problem::short_detail(&info.unwrap_err(), 240);
        if let Some(row) = inv
            .rows
            .iter_mut()
            .find(|c| c.kind == "app" && c.project == app)
        {
            row.status = "error".into();
            row.describe(message);
        }
        return;
    };
    if data["kind"] == "settings"
        && let Some(row) = inv
            .rows
            .iter_mut()
            .find(|c| c.kind == "app" && c.project == app)
    {
        row.status = "review".into();
        row.describe(Msg("server.versions.settings"));
        return;
    }
    if data["kind"] == "git"
        && let Some(row) = inv
            .rows
            .iter_mut()
            .find(|c| c.kind == "app" && c.project == app)
    {
        row.version = field(&data, "current").into();
        if data["available"] == true {
            row.candidate(field(&data, "latest"));
            row.describe(Msg("server.versions.commit"));
            row.restart = true;
        } else {
            row.status = "unchanged".into();
        }
    }
}

enum Release<'a> {
    Panel(&'a str, i64, crate::update::Track),
    Catalog(u64, &'a str, usize),
}

// Keep the journal heading short. External recipients also need the target
// and a way to review the change without a link to a private panel address.
enum ReleaseDetails {
    Arivo {
        server: String,
        panel_version: Option<String>,
        page: Option<String>,
        highlights: BTreeMap<String, Vec<String>>,
    },
    Catalog {
        server: String,
        changes: Vec<String>,
    },
}

impl ReleaseDetails {
    fn render(
        &self,
        language: crate::language::Language,
        title: &Text,
        period: &Value,
        detected: Option<String>,
    ) -> String {
        let label = |key| language.format(key, &json!({}));
        let mut lines = Vec::new();
        match self {
            Self::Arivo {
                server,
                panel_version,
                page,
                highlights,
            } => {
                let version = period.as_str().unwrap_or_default();
                let heading = if crate::update::preview(version) {
                    "delivery.preview_available"
                } else {
                    "delivery.release_available"
                };
                lines.push(language.format(heading, &json!({"version":version})));
                let panel = if server.is_empty() {
                    label("delivery.local_panel")
                } else {
                    language.format("delivery.named_panel", &json!({"server":server}))
                };
                lines.push(if let Some(current) = panel_version {
                    language.format(
                        "delivery.panel_version",
                        &json!({"panel":panel,"current":current,"version":version}),
                    )
                } else {
                    language.format("delivery.agent_update", &json!({"panel":panel}))
                });
                // A recheck must still confirm the public channel. Never
                // reuse a URL from a receipt, translation or server reply.
                if let Some(changes) = highlights.get(language.tag()) {
                    lines.push(String::new());
                    lines.push(label("delivery.release_changes"));
                    lines.extend(changes.iter().map(|change| format!("• {change}")));
                }
                lines.push(String::new());
                lines.push(label("delivery.review_release"));
                if let Some(link) = page {
                    lines.push(link.to_owned());
                }
            }
            Self::Catalog { server, changes } => {
                lines.push(title.render(language));
                let server = if server.is_empty() {
                    label("delivery.local_panel")
                } else {
                    server.clone()
                };
                lines.push(language.format(
                    "delivery.catalog_revision",
                    &json!({"server":server,"revision":period.to_string()}),
                ));
                if !changes.is_empty() {
                    lines.push(language.format(
                        "delivery.catalog_changes",
                        &json!({"templates":changes.join(", ")}),
                    ));
                }
                lines.push(label("delivery.review_catalog"));
            }
        }
        if let Some(line) = detected {
            lines.insert(2, line);
        }
        lines.join("\n")
    }
}

// The journal owns the detection instant. In particular, a retry can see a
// newer package check and a different set of eligible servers. Do one lookup
// per announcement, never a search by title, label or version.
fn detected_at(
    db: &rusqlite::Connection,
    event: Option<i64>,
    page: crate::store::UpdatePage,
    target: Option<&str>,
    message: &Text,
) -> Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    let Some(id) = event.filter(|id| *id > 0) else {
        return Ok(None);
    };
    let row = db
        .query_row(
            "SELECT e.ts,t.meta FROM events e JOIN event_text t ON t.event_id=e.id
         WHERE e.id=?1 AND e.kind='update' AND e.target IS ?2
         AND typeof(e.ts)='integer' AND e.ts>0
         AND typeof(t.meta)='text' AND length(CAST(t.meta AS BLOB))<=65536",
            rusqlite::params![id, target],
            |r| Ok((r.get::<_, i64>(0)?, crate::store::event_metadata(r, 1)?)),
        )
        .optional()?;
    // Missing or damaged optional metadata must not suppress the notice.
    Ok(row.and_then(|(ts, raw)| {
        let meta = serde_json::from_str::<Value>(&raw?).ok()?;
        (meta["destination"] == json!(page)
            && meta["presentation"] == json!(message)
            && time::OffsetDateTime::from_unix_timestamp(ts).is_ok())
        .then_some(ts)
    }))
}

fn detection_line(
    language: crate::language::Language,
    clock: &crate::notify::DisplayClock,
    ts: i64,
) -> String {
    language.format(
        "delivery.detected",
        &json!({"value":clock.at(ts).render(language)}),
    )
}

// Only the checked executor response contains the signed notes for the
// offered version. Never search the installed history or guess a language.
fn highlights(notes: &Value, version: &str) -> BTreeMap<String, Vec<String>> {
    let mut result = BTreeMap::new();
    if notes["version"] != version {
        return result;
    }
    for tag in crate::language::available("notes") {
        let entry = if notes["language"] == tag {
            notes
        } else {
            &notes["translations"][tag]
        };
        if entry["language"] != tag || entry["version"] != version {
            continue;
        }
        let Some(changes) = entry["changes"]
            .as_array()
            .filter(|v| (1..=24).contains(&v.len()))
        else {
            continue;
        };
        let lines = changes
            .iter()
            .take(2)
            .map(|v| {
                v.as_str()
                    .filter(|s| {
                        !s.trim().is_empty() && s.chars().count() <= 360 && !s.chars().any(|c| {
                            c.is_control()
                                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                        })
                    })
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>();
        if let Some(lines) = lines {
            result.insert(tag.to_owned(), lines);
        }
    }
    result
}

fn server_name<'a>(node: &'a Value, fallback: &'a str) -> &'a str {
    [
        field(node, "name"),
        field(&node["snapshot"]["host"], "name"),
    ]
    .into_iter()
    .find(|name| {
        !name.trim().is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
    })
    .unwrap_or(fallback)
}

#[derive(Serialize, Deserialize)]
struct ObservedRelease {
    period: Value,
    checked: i64,
    track: crate::update::Track,
}

fn release_ids(kind: &str, revision: Option<u64>) -> Vec<String> {
    let title = if kind == "panel" {
        "Arivo"
    } else {
        "Каталог шаблонов"
    };
    let mut row = Component::new(kind, title, "", "Arivo");
    row.catalog_revision = revision;
    let mut ids = Vec::new();
    // Current local inventories include the host architecture. Old
    // receipts also exist without it. Remote agent rows remain separate.
    for arch in [
        Some(""),
        (kind == "panel").then_some(std::env::consts::ARCH),
    ]
    .into_iter()
    .flatten()
    {
        row.arch = arch.to_owned();
        let key = row.key();
        ids.extend([format!("direct|{key}"), format!("major|{key}"), key]);
    }
    ids
}

#[derive(Serialize, Deserialize)]
struct PendingRelease {
    period: Value,
    recipients: BTreeMap<String, Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_changes: Option<Vec<String>>,
}

fn release_keys(node: &str, kind: &str) -> Option<(String, String)> {
    match kind {
        "panel" if node == "local" => {
            Some(("notified-panel-version".into(), "panel-update-alert".into()))
        }
        "catalog" => Some((
            format!("notified-catalog:{node}"),
            format!("catalog:{node}"),
        )),
        _ => None,
    }
}

// Daily checks and inventory scans can see the same release. Record one
// detection and retry only recipients that were subscribed to that release.
async fn announce(
    db: &Store,
    notify: &crate::notify::Notifications,
    node: &str,
    release: Release<'_>,
    details: ReleaseDetails,
) -> Result<()> {
    let message = match release {
        Release::Panel(version, ..) => crate::language::Text {
            key: if crate::update::preview(version) {
                "updates.arivo_preview"
            } else {
                "updates.arivo_release"
            },
            args: json!({"version":version}),
        },
        Release::Catalog(_, label, count) => crate::language::Text {
            key: "updates.catalog_release",
            args: json!({"label":label,"count":count}),
        },
    };
    let (kind, label, period, checked, track, subject) = match release {
        Release::Panel(version, checked, track) => {
            ("panel", version, json!(version), checked, track, None)
        }
        Release::Catalog(revision, label, _) => (
            "catalog",
            label,
            json!(revision),
            0,
            crate::update::Track::default(),
            Some((node, "check", "done")),
        ),
    };
    let (marker, key) =
        release_keys(node, kind).ok_or(crate::language::Msg("server.automation.update_source"))?;
    let legacy = release_ids(kind, None);
    let ids = release_ids(kind, period.as_u64());
    let page = if kind == "catalog" {
        crate::store::UpdatePage::Templates
    } else {
        crate::store::UpdatePage::Panel
    };
    let audit = Store::announcement_writer(page, subject, &message);
    let node = node.to_owned();
    let label = label.to_owned();
    let queued = db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            let waiting = format!("pending-release:{key}");
            let prior = crate::store::get::<PendingRelease>(&tx, &waiting)?;
            let notified = crate::store::get::<Value>(&tx, &marker)?.unwrap_or_default();
            let previous = match &prior {
                Some(saved) => saved.period.clone(),
                None => notified.clone(),
            };
            let observed_key = format!("observed-release:{key}");
            let observed = crate::store::get::<ObservedRelease>(&tx, &observed_key)?;
            // A scan can finish after a newer daily check. Never let a
            // stale result replace the new subscribers or resurrect an
            // older version. An explicit channel change starts a new clock.
            if kind == "panel"
                && (crate::store::get::<crate::update::Track>(&tx, "release-track")?
                    .unwrap_or_default()
                    != track
                    || observed.as_ref().is_some_and(|last| {
                        last.track == track
                            && last.checked <= now() + 120
                            && (checked < last.checked
                                || checked == last.checked
                                    && last
                                        .period
                                        .as_str()
                                        .and_then(version)
                                        .zip(version(&label))
                                        .is_some_and(|(old, new)| old.cmp_precedence(&new).is_gt()))
                    }))
            {
                return Ok(Vec::new());
            }
            if matches!((previous.as_u64(), period.as_u64()), (Some(old), Some(new)) if old > new)
                || observed
                    .as_ref()
                    .is_some_and(|last| last.period.as_u64() > period.as_u64())
            {
                return Ok(Vec::new());
            }
            // A label alone cannot identify a previous catalog when a
            // recorded revision already proves it was a different one.
            let adopt_legacy = observed.is_none()
                && (kind != "catalog"
                    || (previous.is_null() || previous == period)
                        && (notified.is_null() || notified == period));
            if observed.as_ref().is_none_or(|last| {
                last.period != period || last.checked != checked || last.track != track
            }) {
                crate::store::put(
                    &tx,
                    &observed_key,
                    &ObservedRelease {
                        period: period.clone(),
                        checked,
                        track,
                    },
                )?;
            }
            let mut prefs =
                crate::store::get::<BTreeMap<String, Reminder>>(&tx, &format!("reminders:{node}"))?
                    .unwrap_or_default();
            // A pre-upgrade catalog reminder has only its label. Pin it to
            // the first matching revision, never to all future namesakes.
            if adopt_legacy
                && kind == "catalog"
                && let Some(reminder) = legacy.iter().find_map(|id| prefs.remove(id))
                && reminder.version == label
            {
                prefs.insert(ids[0].clone(), reminder);
                crate::store::put(&tx, &format!("reminders:{node}"), &prefs)?;
            }
            if (previous == period && prior.is_none())
                || ids.iter().any(|id| {
                    prefs
                        .get(id)
                        .is_some_and(|p| p.version == label && p.until > now())
                })
            {
                tx.commit()?;
                return Ok(Vec::new());
            }
            let mut routes = crate::notify::update_recipients(&tx, &node)?;
            let prior = prior.filter(|saved| saved.period == period);
            if let Some(saved) = &prior {
                routes.retain(|channel, id| saved.recipients.get(channel) == Some(id));
            }
            let mut event_id = prior.as_ref().and_then(|saved| saved.event_id);
            // A receipt in either pre-upgrade path proves this recipient has
            // already been queued. Only the intersection can still be waiting.
            if adopt_legacy
                && let Some(old) =
                    crate::store::get::<Seen>(&tx, &format!("available-versions:{node}"))?
                && let Some(known) = legacy
                    .iter()
                    .find(|id| old.versions.get(*id) == Some(&label))
            {
                routes.retain(|channel, id| {
                    old.pending
                        .get(channel)
                        .is_some_and(|p| p.subscriber == *id && p.offers.contains(known))
                });
            } else if prior.is_none() {
                audit(&tx)?;
                event_id = Some(tx.last_insert_rowid());
            }
            // The baseline for a catalog diff can change while a subscriber
            // waits for a slot. Keep facts from the original detection, and
            // choose the subscriber's current language only at enqueue time.
            let mut message = message;
            let mut details = details;
            if let (Some(pending), ReleaseDetails::Catalog { changes, .. }) = (prior, &mut details)
            {
                if let Some(args) = pending.catalog_args {
                    message.args = args;
                }
                // Legacy receipts kept the count, not the original names.
                *changes = pending.catalog_changes.unwrap_or_default();
            }
            // Re-evaluate the release target and source until enqueue. Only
            // agents may still need a version after the panel has updated.
            let detected = detected_at(
                &tx,
                event_id,
                page,
                (kind == "catalog").then_some(node.as_str()),
                &message,
            )?;
            let render = |language, clock: &crate::notify::DisplayClock| {
                details.render(
                    language,
                    &message,
                    &period,
                    detected.map(|at| detection_line(language, clock, at)),
                )
            };
            let result = crate::notify::enqueue_period(
                &tx,
                routes.keys(),
                &node,
                "updates",
                &key,
                &period,
                crate::notify::Content::Localized(&render, event_id),
            )?;
            if result.full.is_empty() {
                crate::store::put(&tx, &marker, &period)?;
                tx.execute("DELETE FROM kv WHERE k=?1", [&waiting])?;
            } else {
                routes.retain(|channel, _| result.full.contains(channel));
                crate::store::put(
                    &tx,
                    &waiting,
                    &PendingRelease {
                        period,
                        recipients: routes,
                        event_id,
                        catalog_args: (kind == "catalog").then_some(message.args),
                        catalog_changes: match details {
                            ReleaseDetails::Catalog { changes, .. } => Some(changes),
                            ReleaseDetails::Arivo { .. } => None,
                        },
                    },
                )?;
            }
            tx.commit()?;
            Ok(result.queued)
        })
        .await?;
    for channel in queued {
        notify.signal(&channel);
    }
    Ok(())
}

async fn announce_panel(s: &Web, status: &Value, local_only: bool) -> Result<()> {
    let ver = field(&status["release"], "available");
    let Some(checked) = status["release"]["checked"]
        .as_i64()
        .filter(|at| offers::fresh(*at))
    else {
        return Ok(());
    };
    let nodes = status["nodes"].as_array().map_or(&[][..], Vec::as_slice);
    if semver::Version::parse(ver).is_err() || status["release"]["configured"] != true {
        return Ok(());
    }
    let local = nodes
        .iter()
        .find(|n| n["local"] == true)
        .unwrap_or(&Value::Null);
    let panel_version = if local["update_available"] == true {
        Some(
            local["version"]
                .as_str()
                .unwrap_or(env!("CARGO_PKG_VERSION"))
                .to_owned(),
        )
    } else if !local_only
        && nodes.iter().any(|n| {
            // A newer version alone does not make the agent selectable in Updates.
            n["local"] == false
                && n["online"] == true
                && n["control"] == true
                && n["updates"] == true
                && n["update_available"] == true
                && n["track_unsupported"] != true
        })
    {
        // The local subscription does not grant access to remote names or versions.
        None
    } else {
        return Ok(());
    };
    let page = crate::update::release_page(&status["release"]);
    let details = ReleaseDetails::Arivo {
        server: server_name(local, "").to_owned(),
        panel_version,
        highlights: page
            .as_ref()
            .map(|_| highlights(&status["release"]["notes"], ver))
            .unwrap_or_default(),
        page,
    };
    announce(
        &s.node.db,
        &s.notify,
        "local",
        Release::Panel(
            ver,
            checked,
            crate::update::Track::parse(&status["release"])?,
        ),
        details,
    )
    .await
}

async fn announce_catalog(s: &Web, id: &str, entry: &Value, changes: &Value) -> Result<()> {
    let revision = entry["revision"]
        .as_u64()
        .ok_or(crate::language::Msg("server.automation.catalog_number"))?;
    let label = text(entry, "label")?;
    let changes = changes.as_array().map_or(&[][..], Vec::as_slice);
    let server = target(s, id).await?;
    let templates = changes
        .iter()
        .take(8)
        .filter_map(Value::as_str)
        .filter(|name| *name == "3x-ui" || crate::deploy::slug(name))
        .map(str::to_owned)
        .collect();
    announce(
        &s.node.db,
        &s.notify,
        id,
        Release::Catalog(revision, label, changes.len()),
        ReleaseDetails::Catalog {
            server: server_name(&server, if id == "local" { "" } else { id }).to_owned(),
            changes: templates,
        },
    )
    .await
}

fn catalog_component(status: &Value) -> Component {
    let mut row = Component::new(
        "catalog",
        "Каталог шаблонов",
        field(&status["active"], "label"),
        "Arivo",
    );
    row.labels.set("name", Msg("server.versions.catalog"));
    // A built-in display label must describe this exact original value.
    if status["active"]["revision"] == 0
        && let Some(version) = row.version.strip_prefix("Встроенный · ")
        && semver::Version::parse(version).is_ok()
    {
        row.labels.set(
            "version",
            Text {
                key: "server.catalog.embedded",
                args: json!({"version":version}),
            },
        );
    }
    let label = field(&status["available"], "label");
    if !label.is_empty() {
        row.candidate(label);
        row.catalog_revision = status["available"]["revision"].as_u64();
    }
    row.checked = Some(status["checked"].as_i64().unwrap_or_default());
    row.managed = true;
    row
}

// A component check may use a recent cached catalog and/or release. Route
// these through the same receipts as the dedicated jobs. A missing source
// never withdraws a pending delivery or makes an old version current.
async fn announce_cached(s: &Web, id: &str, rollout: &Value, catalog: &Value) -> Result<()> {
    let fresh = |v: &Value| v["checked"].as_i64().is_some_and(offers::fresh);
    if id == "local" {
        announce_panel(s, rollout, true).await?;
    }
    let candidate = &catalog["available"];
    if fresh(catalog)
        && !field(candidate, "label").is_empty()
        && candidate["revision"]
            .as_u64()
            .is_some_and(|n| n > catalog["active"]["revision"].as_u64().unwrap_or_default())
    {
        announce_catalog(s, id, candidate, &catalog["changes"]).await?;
    }
    Ok(())
}

async fn check_catalog(s: &Web, id: &str, send: bool) -> Result<Value> {
    let reply = command(s, id, "catalog-check", json!({})).await?;
    if send && reply["available"] == true {
        announce_catalog(s, id, &reply, &reply["changes"]).await?;
    }
    Ok(reply)
}

const MAX_TAG_QUERIES: usize = 32;

// Keep the cache local to one scan of one server. Only a summary of the
// common tags is reusable. Every instance still checks its own image IDs.
#[derive(Default)]
struct TagChecks {
    used: usize,
    summaries: BTreeMap<String, Option<(String, Value)>>,
}

fn tag_stream(app: &Value, meta: &Value) -> String {
    let source = if meta.is_object() {
        json!([
            meta["repository"],
            meta["repositories"],
            meta["selected_tag"]
        ])
    } else {
        // A previous built-in may be readable only from the executor's
        // frozen release. Recheck the resolved stream before using a hit.
        let revision = field(app, "template_hash");
        json!([
            if revision.is_empty() {
                field(app, "id")
            } else {
                revision
            },
            app["image_tag"]
        ])
    };
    digest(json!([app["template"], source, app["connections"]["registries"]]).to_string())
}

impl TagChecks {
    fn skip(&mut self, app: &Value) -> bool {
        let id = field(app, "template");
        let meta = &app["template_images"];
        if id.is_empty() || crate::template_tags::catalog_only(id).is_some() {
            return false;
        }
        if meta.is_object()
            && (meta["enabled"] != true
                || !crate::template_tags::known(field(meta, "selected_tag")))
        {
            return true;
        }
        let key = tag_stream(app, meta);
        let cost = crate::template_tags::group(id).len();
        if self.summaries.contains_key(&key) || self.used + cost > MAX_TAG_QUERIES {
            return true;
        }
        self.used += cost;
        self.summaries.insert(key, None);
        false
    }

    fn complete(&mut self, app: &Value, reply: &mut Value, skipped: bool) {
        let meta = &reply["template_images"];
        if meta["enabled"] != true {
            return;
        }
        let resolved = tag_stream(app, meta);
        let key = tag_stream(app, &app["template_images"]);
        let slot = self.summaries.get_mut(&key);
        if skipped {
            let numeric = crate::template_tags::known(field(meta, "selected_tag"));
            let limited = numeric && slot.is_none();
            let cached = slot
                .and_then(|s| s.as_ref())
                .filter(|(source, _)| *source == resolved)
                .map(|(_, summary)| summary.clone());
            reply["tag_offers"] = cached.unwrap_or_else(
                || json!({"tag":null,"major":null,"incomplete":numeric,"limited":limited}),
            );
        } else if let Some(slot) = slot {
            let offers = &reply["tag_offers"];
            if offers["incomplete"].is_boolean()
                && ["tag", "major"].iter().all(|key| {
                    offers[key].is_null()
                        || offers[key]
                            .as_str()
                            .is_some_and(|tag| crate::template_tags::validate_tag(tag).is_ok())
                })
            {
                *slot = Some((
                    resolved,
                    json!({"tag":offers["tag"],"major":offers["major"],"incomplete":offers["incomplete"]}),
                ));
            }
        }
    }
}

async fn check_apps(
    s: &Web,
    inv: &mut Inventory,
    services: &Value,
    apps: &Value,
    supports_tags: bool,
) -> Result<()> {
    let catalogue = command(s, &inv.node, "templates", json!({})).await?;
    for row in &mut inv.rows {
        if row.kind == "template" {
            if let Some(recipe) = catalogue
                .as_array()
                .and_then(|list| list.iter().find(|r| r["id"] == row.name))
            {
                compare(row, field(recipe, "version"));
                if let Some(app) = apps
                    .as_array()
                    .and_then(|list| list.iter().find(|r| r["id"] == row.project))
                {
                    let hash = field(app, "template_hash");
                    if hash.is_empty() {
                        row.status = "unknown".into();
                        row.describe(Msg("server.versions.previous"));
                    } else if hash != field(recipe, "hash") {
                        if row.available.is_empty() && row.major.is_empty() {
                            // Earlier reminders identify this offer by its original value.
                            let hash = field(recipe, "hash").chars().take(12).collect::<String>();
                            row.candidate(&format!("Редакция {hash}"));
                            row.labels.set(
                                "available",
                                Text {
                                    key: "server.versions.revision",
                                    args: json!({"hash":hash}),
                                },
                            );
                        }
                        row.describe(Msg("server.versions.instruction"));
                    } else {
                        row.describe(Msg("server.versions.same"));
                    }
                }
            } else {
                row.status = "unknown".into();
                row.describe(Msg("server.versions.no_template"));
            }
        }
    }
    let mut checked_templates = BTreeSet::new();
    let mut tags = TagChecks::default();
    for app in apps
        .as_array()
        .ok_or(crate::language::Msg("server.automation.app_list"))?
    {
        if app["method"] == "systemd" && field(app, "repo").is_empty() {
            continue;
        }
        let id = text(app, "id")?;
        let mut query = json!({"id":id});
        let skipped = supports_tags && tags.skip(app);
        if skipped {
            query["skip_template_tags"] = json!(true);
        }
        let mut info = command(s, &inv.node, "project-version", query).await;
        if let Ok(reply) = &mut info
            && reply["template_images"].is_object()
        {
            checked_templates.insert(id);
            tags.complete(app, reply, skipped);
        }
        apply_versions(inv, id, info);
    }
    for service in services["items"].as_array().into_iter().flatten() {
        if service["manage"] != true
            || service["kind"] != "docker"
            || service["managed_by"].is_string()
        {
            continue;
        }
        let id = text(service, "id")?;
        match command(
            s,
            &inv.node,
            "service-control",
            json!({"id":id,"action":"check"}),
        )
        .await
        {
            Ok(data) => {
                for item in data["items"].as_array().into_iter().flatten() {
                    let mut row = image_status(item, "", &inv.arch);
                    row.service = id.into();
                    row.name = id.into();
                    inv.rows.push(row);
                }
            }
            Err(e) => {
                if let Some(row) = inv.rows.iter_mut().find(|r| r.service == id) {
                    row.status = "error".into();
                    row.describe(crate::problem::short_detail(&e, 220));
                }
            }
        }
    }
    let mut queried = BTreeMap::<(String, String), Option<Value>>::new();
    for row in inv.rows.iter_mut().filter(|r| {
        r.kind == "image"
            && matches!(r.status.as_str(), "available" | "unchanged")
            && !checked_templates.contains(r.project.as_str())
    }) {
        let Some((_, tag)) = row.source.rsplit_once(':') else {
            continue;
        };
        if version(tag).is_none() || row.source.contains('@') {
            continue;
        }
        let host = crate::connections::registry::host(&row.source);
        let app = apps
            .as_array()
            .and_then(|list| list.iter().find(|r| r["id"] == row.project));
        let id = app
            .and_then(|r| r["connections"]["registries"][host].as_str())
            .unwrap_or_default();
        let key = (row.source.clone(), id.into());
        if !queried.contains_key(&key) {
            if tags.used + queried.len() >= MAX_TAG_QUERIES {
                row.additional(Msg("server.versions.limit"));
                continue;
            }
            let result=command(s,&inv.node,"source-access",json!({"action":"tags","project":app.map(|a|field(a,"project")).unwrap_or_default(),"image":row.source,"id":id})).await;
            queried.insert(key.clone(), result.ok());
        }
        if let Some(tags) = queried[&key].as_ref() {
            row.next_tag = field(tags, "tag").into();
            row.major = field(tags, "major").into();
            show_tags(row);
        } else {
            row.additional(Msg("server.versions.unlisted"));
        }
    }
    Ok(())
}

#[derive(Default, Serialize, Deserialize)]
struct Reminder {
    version: String,
    until: i64,
}

fn apply_links(inv: &mut Inventory) {
    let candidates = inv
        .rows
        .iter()
        .filter(|r| matches!(r.kind.as_str(), "package" | "image" | "app" | "runtime"))
        .map(|r| (r.key(), r.clone()))
        .collect::<BTreeMap<_, _>>();
    for row in &mut inv.rows {
        if row.link.is_empty() {
            if row.kind == "service" {
                row.tags_incomplete = false;
                row.digest_incomplete = false;
            }
            continue;
        }
        if let Some(other) = candidates.get(&row.link) {
            row.version.clone_from(&other.version);
            row.status.clone_from(&other.status);
            row.available.clone_from(&other.available);
            row.major.clone_from(&other.major);
            row.next_tag.clone_from(&other.next_tag);
            // A linked service must retain the same uncertainty as its
            // source, or a partial registry reply can rearm its notification.
            row.tags_incomplete = other.tags_incomplete;
            row.digest_incomplete = other.digest_incomplete;
            row.checked = other.checked;
            row.describe(Text {
                key: "server.versions.manual",
                args: json!({"name":other.name}),
            });
            row.important = other.important;
        } else {
            row.status = "unknown".into();
            row.available.clear();
            row.major.clear();
            row.next_tag.clear();
            row.tags_incomplete = false;
            row.digest_incomplete = false;
            row.describe(Msg("server.versions.unlinked"))
        }
    }
}
async fn reminders(db: &Store, id: &str) -> Result<BTreeMap<String, Reminder>> {
    Ok(db
        .load(&format!("reminders:{id}"))
        .await?
        .unwrap_or_default())
}
#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
struct Seen {
    generation: u64,
    versions: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    deployments: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pending: BTreeMap<String, PendingUpdate>,
}

// Pending offer IDs refer to the exact versions in Seen. They never grow
// beyond that inventory, regardless of how long a channel stays full.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct PendingUpdate {
    subscriber: Uuid,
    offers: BTreeSet<String>,
}

// Component::key encodes image:name:arch:project:repository-digest.
// The project can itself contain a colon. Include legacy unprefixed keys.
fn image_project(offer: &str) -> Option<&str> {
    let key = offer.split_once('|').map_or(offer, |(_, key)| key);
    let owner = key.strip_prefix("image:")?.splitn(3, ':').nth(2)?;
    let (project, _) = owner.rsplit_once(':')?;
    (!project.is_empty()).then_some(project)
}

// Join up to eight complete offers. Two tiers of line groups leave room for
// the heading, offer and individual labels under the catalog depth limit.
fn offer_lines(rows: &[&Text]) -> Text {
    match rows {
        [only] => (*only).clone(),
        [a, b] => Text {
            key: "server.versions.lines2",
            args: json!({"first":a,"second":b}),
        },
        [a, b, c] => Text {
            key: "server.versions.lines3",
            args: json!({"first":a,"second":b,"third":c}),
        },
        [a, b, c, d] => Text {
            key: "server.versions.lines4",
            args: json!({"first":a,"second":b,"third":c,"fourth":d}),
        },
        [a, b, c, d, rest @ ..] => Text {
            key: "server.versions.lines2",
            args: json!({"first":offer_lines(&[*a,*b,*c,*d]),"second":offer_lines(rest)}),
        },
        [] => unreachable!("no update summary without offers"),
    }
}

fn update_summary(
    name: &str,
    selected: &BTreeSet<String>,
    available: &BTreeMap<String, (Text, bool)>,
) -> Option<Text> {
    let mut summary = UpdateSummary::default();
    for (line, urgent) in selected.iter().filter_map(|id| available.get(id)) {
        summary.add(*urgent, || line.clone());
    }
    summary.message(name)
}

// Keep a bounded preview for both scans and notification rules. An important
// package discovered late must not be hidden behind the first ordinary rows.
#[derive(Default)]
struct UpdateSummary {
    count: usize,
    important: bool,
    priority: Vec<Text>,
    ordinary: Vec<Text>,
}

impl UpdateSummary {
    fn add(&mut self, important: bool, line: impl FnOnce() -> Text) {
        self.count += 1;
        self.important |= important;
        let rows = if important {
            &mut self.priority
        } else {
            &mut self.ordinary
        };
        if rows.len() < 8 {
            rows.push(line());
        }
    }

    fn message(self, name: &str) -> Option<Text> {
        if self.count == 0 {
            return None;
        }
        // Avoid cutting an image tag, warning, or update target in the middle.
        let mut budget = 3400usize;
        let lines = self
            .priority
            .iter()
            .chain(&self.ordinary)
            .filter(|line| {
                if let Some(left) = budget.checked_sub(line.english().len()) {
                    budget = left;
                    true
                } else {
                    false
                }
            })
            .take(8)
            .collect::<Vec<_>>();
        let mut args = json!({"server":name,"count":self.count});
        if !lines.is_empty() {
            args["details"] = json!(offer_lines(&lines));
            if lines.len() < self.count {
                args["shown"] = json!(lines.len());
            }
        }
        let key = match (lines.len(), self.important) {
            (0, false) => "server.versions.compact",
            (0, true) => "server.versions.compact_important",
            (shown, false) if shown == self.count => "server.versions.all",
            (shown, true) if shown == self.count => "server.versions.all_important",
            (_, false) => "server.versions.report",
            (_, true) => "server.versions.report_important",
        };
        Some(Text { key, args })
    }
}

async fn notifications(
    db: &Store,
    notify: &crate::notify::Notifications,
    inv: &Inventory,
    name: &str,
) -> Result<()> {
    let key = format!("available-versions:{}", inv.node);
    let muted_items = reminders(db, &inv.node).await?;
    let old: Seen = db.load(&key).await?.unwrap_or_default();
    // A failed project-version has no image rows at all. Retain the
    // previous offers only for the same unverified deployment and never
    // use their old descriptions as evidence for delivery.
    let mut deployments = BTreeMap::new();
    let mut incomplete = BTreeSet::new();
    for row in inv.rows.iter().filter(|row| row.kind == "app") {
        if !row.deployment.is_empty() {
            deployments.insert(row.project.clone(), row.deployment.clone());
        }
        if (matches!(row.status.as_str(), "error" | "review")
            || !offers::fresh(row.checked.unwrap_or(inv.checked)))
            && old
                .deployments
                .get(&row.project)
                .is_none_or(|v| v == &row.deployment)
        {
            incomplete.insert(row.project.as_str());
        }
    }
    let mut next = BTreeMap::new();
    // Keep pre-upgrade component receipts across a temporarily missing
    // source until the first shared check can adopt them.
    for kind in ["catalog", "panel"] {
        let Some((_, receipt)) = release_keys(&inv.node, kind) else {
            continue;
        };
        let ids = release_ids(kind, None);
        if !ids.iter().any(|id| old.versions.contains_key(id))
            || db
                .load::<ObservedRelease>(&format!("observed-release:{receipt}"))
                .await?
                .is_some()
        {
            continue;
        }
        for id in ids {
            if let Some(previous) = old.versions.get(&id) {
                next.insert(id, previous.clone());
            }
        }
    }
    if !incomplete.is_empty() {
        for (id, version) in &old.versions {
            if image_project(id).is_some_and(|project| incomplete.contains(project)) {
                next.insert(id.clone(), version.clone());
            }
        }
    }
    let mut fresh = BTreeSet::new();
    let mut available = BTreeMap::new();
    let mut first_check = None;
    let mut same_check = true;
    let images = offers::linked_images(inv);
    for row in &inv.rows {
        if release_keys(&inv.node, &row.kind).is_some() {
            continue;
        }
        let key = row.key();
        let replacement = row.kind == "image"
            && !row.deployment.is_empty()
            && old
                .deployments
                .get(&row.project)
                .is_some_and(|v| v != &row.deployment);
        if matches!(row.status.as_str(), "error" | "observed")
            || (row.status == "unknown" && !row.digest_incomplete)
            || !offers::fresh(row.checked.unwrap_or(inv.checked))
        {
            if replacement {
                continue;
            }
            for id in [
                key.clone(),
                format!("direct|{key}"),
                format!("tag|{key}"),
                format!("major|{key}"),
            ] {
                if let Some(previous) = old.versions.get(&id) {
                    next.insert(id, previous.clone());
                }
            }
            continue;
        }
        if row.digest_incomplete && !replacement {
            let id = format!("direct|{key}");
            if let Some(previous) = old.versions.get(&id).or_else(|| old.versions.get(&key)) {
                next.insert(id, previous.clone());
            }
        }
        if row.tags_incomplete && !replacement {
            // A missing page cannot withdraw a previously observed version.
            for kind in ["tag", "major"] {
                let id = format!("{kind}|{key}");
                if let Some(previous) = old.versions.get(&id) {
                    next.insert(id, previous.clone());
                }
            }
        }
        for offer in offers::offers(row, &muted_items)
            .into_iter()
            .filter(|o| !o.snoozed)
        {
            let previous = old
                .versions
                .get(&offer.id)
                .or_else(|| old.versions.get(&key));
            if replacement || previous.map(String::as_str) != Some(offer.version) {
                let checked = row.checked.unwrap_or(inv.checked);
                same_check &= *first_check.get_or_insert(checked) == checked;
                fresh.insert(offer.id.clone());
            }
            if old.pending.is_empty() && !fresh.contains(&offer.id) {
                next.insert(offer.id, offer.version.to_owned());
                continue;
            }
            available.insert(
                offer.id.clone(),
                (offer.summary(row, &images), row.important),
            );
            next.insert(offer.id, offer.version.to_owned());
        }
    }
    let changed = next != old.versions || !fresh.is_empty();
    if !changed && old.pending.is_empty() && deployments == old.deployments {
        return Ok(());
    }
    let generation = old.generation + u64::from(changed);
    let name = name.to_owned();
    let period = digest(serde_json::to_vec(&(generation, &next))?);
    let node = inv.node.clone();
    let audit = update_summary(&name, &fresh, &available).map(|message| {
        let write = Store::announcement_writer(
            crate::store::UpdatePage::Updates,
            Some((&node, "check", "done")),
            &message,
        );
        (write, message)
    });
    // Detection, local history and per-recipient acknowledgements advance
    // in the same commit, including when a channel has no free slots.
    let queued = db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            ensure!(
                crate::store::get::<Seen>(&tx, &key)?.unwrap_or_default() == old,
                crate::language::Msg("server.automation.updates_changed")
            );
            // Only a new batch with a common observation can be dated.
            // A pending set stores offer IDs, not their detection instants.
            let detected = if let Some((record, message)) = audit {
                record(&tx)?;
                if same_check {
                    detected_at(
                        &tx,
                        Some(tx.last_insert_rowid()),
                        crate::store::UpdatePage::Updates,
                        Some(&node),
                        &message,
                    )?
                } else {
                    None
                }
            } else {
                None
            };
            let mut queued = Vec::new();
            let mut pending = BTreeMap::new();
            let sent = format!("available-sent:{node}");
            for (channel, subscriber) in crate::notify::update_recipients(&tx, &node)? {
                let receipt = format!("{sent}:{channel}");
                if crate::store::get::<String>(&tx, &receipt)?.as_deref() == Some(&period) {
                    continue;
                }
                let mut offers = old
                    .pending
                    .get(&channel)
                    .filter(|waiting| waiting.subscriber == subscriber)
                    .map(|waiting| waiting.offers.clone())
                    .unwrap_or_default();
                // A sibling can change or disappear while this update is
                // still offered. Drop only withdrawn and superseded IDs.
                offers.retain(|id| next.contains_key(id) && next.get(id) == old.versions.get(id));
                offers.extend(fresh.iter().cloned());
                if let Some(message) = update_summary(&name, &offers, &available) {
                    // Pending IDs without a current description are retained
                    // for a later scan and do not enter this message.
                    let at = detected.filter(|_| {
                        offers
                            .difference(&fresh)
                            .all(|id| !available.contains_key(id))
                    });
                    let render = |language, clock: &crate::notify::DisplayClock| {
                        let mut body = message.render(language);
                        if let Some(at) = at {
                            let end = body.find('\n').unwrap_or(body.len());
                            body.insert_str(
                                end,
                                &format!("\n{}", detection_line(language, clock, at)),
                            );
                        }
                        body
                    };
                    if crate::notify::enqueue_update(
                        &tx,
                        &node,
                        &channel,
                        crate::notify::Content::Localized(&render, None),
                    )? {
                        // A stale or failed source has no fresh description.
                        // Keep its offer pending until the next successful read.
                        offers.retain(|id| !available.contains_key(id));
                        if offers.is_empty() {
                            crate::store::put(&tx, &receipt, &period)?;
                        }
                        queued.push(channel.clone());
                    }
                }
                if !offers.is_empty() {
                    pending.insert(channel, PendingUpdate { subscriber, offers });
                }
            }
            if pending.is_empty() {
                crate::store::put(&tx, &sent, &period)?;
            }
            crate::store::put(
                &tx,
                &key,
                &Seen {
                    generation,
                    versions: next,
                    deployments,
                    pending,
                },
            )?;
            tx.commit()?;
            Ok(queued)
        })
        .await?;
    for channel in queued {
        notify.signal(&channel);
    }
    Ok(())
}

async fn scan_slot(s: &Web, id: &str) -> Arc<Semaphore> {
    let mut scans = s.maintenance.scans.lock().await;
    scans.retain(|_, slot| Arc::strong_count(slot) > 1);
    scans
        .entry(id.to_owned())
        .or_insert_with(|| Arc::new(Semaphore::new(1)))
        .clone()
}

pub(super) async fn scan(s: &Web, id: &str, source: &str, send: bool) -> Result<Value> {
    let _hold = scan_slot(s, id)
        .await
        .try_acquire_owned()
        .map_err(|e| crate::language::Msg("server.automation.scanning").because(e))?;
    let node = scan_target(s, id, source).await?;
    let payload = command(s, id, "software-snapshot", json!({})).await?;
    scan_reserved(s, &node, source, send, payload).await
}

async fn scan_reserved(
    s: &Web,
    node: &Value,
    source: &str,
    send: bool,
    payload: Value,
) -> Result<Value> {
    let id = text(node, "id")?;
    let (mut inv, services, apps) = inventory(s, node, payload).await?;
    let db = &s.node.db;
    if source != "inventory" {
        if source != "packages" {
            check_apps(
                s,
                &mut inv,
                &services,
                &apps,
                node["template_image_tags"] == true,
            )
            .await?;
            offers::mark_apps(&mut inv, &apps)?;
        } else {
            let saved = db
                .load(&format!("versions:{id}"))
                .await?
                .unwrap_or_default();
            offers::reuse_apps(&mut inv, &apps, saved)?;
        }
        let mut status = s.rollout.call("release", json!({})).await?;
        let mut failed_check = false;
        if source == "all" && id == "local" && status["release"]["configured"] == true {
            match s.rollout.call("check-release", json!({})).await {
                Ok(checked) => {
                    status = checked;
                    db.save("last-update-check", &now()).await?;
                }
                Err(_) => {
                    failed_check = true;
                    inv.warn(crate::language::Msg("server.inventory.channel"));
                }
            }
        }
        let latest = field(&status["release"], "available");
        if let Some(panel) = inv.rows.iter_mut().find(|c| c.kind == "panel") {
            panel.checked = Some(status["release"]["checked"].as_i64().unwrap_or_default());
            compare(panel, latest);
            if crate::update::preview(latest) {
                panel.describe(Text {
                    key: "server.versions.preview",
                    args: json!({"latest":latest}),
                });
            }
            if latest.is_empty() {
                panel.describe(Msg("server.versions.channel"));
            }
        }
        let catalog_status = command(s, id, "catalog-status", json!({})).await.ok();
        if let Some(status) = &catalog_status {
            inv.rows.push(catalog_component(status));
        }
        apply_links(&mut inv);
        db.save(&format!("versions:{id}"), &inv).await?;
        if send {
            announce_cached(
                s,
                id,
                if failed_check { &Value::Null } else { &status },
                catalog_status.as_ref().unwrap_or(&Value::Null),
            )
            .await?;
            let name = server_name(node, id);
            notifications(db, &s.notify, &inv, name).await?;
        }
    } else {
        apply_links(&mut inv)
    }
    db.save(&format!("inventory:{id}"), &inv).await?;
    Ok(
        json!({"checked":inv.checked,"count":inv.rows.len(),"warnings":inv.displayed_warnings(),"warning_keys":inv.warning_keys}),
    )
}

async fn center(s: &Web, data: &Value) -> Result<Value> {
    let target = field(data, "node");
    let mut results = Vec::new();
    let nodes = s.fleet.nodes(&s.node).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    for server in nodes
        .as_array()
        .ok_or(crate::language::Msg("server.grant.nodes"))?
    {
        let id = text(server, "id")?;
        if !target.is_empty() && target != id {
            continue;
        }
        let mut inv: Inventory = s
            .node
            .db
            .load(&format!("versions:{id}"))
            .await?
            .unwrap_or_default();
        let prefs = reminders(&s.node.db, id).await?;
        if server["template_image_tags"] == true
            && server["control"] == true
            && inv.rows.iter().any(|r| r.template_image_tags)
        {
            let verified =
                tokio::time::timeout_at(deadline, command(s, id, "projects", json!({}))).await;
            if !matches!(verified, Ok(Ok(ref apps)) if offers::reconcile_templates(&mut inv,apps).is_ok())
            {
                // An unavailable node cannot confirm an old offer for this
                // instance. Keep the last observation visible as stale.
                for row in inv.rows.iter_mut().filter(|r| r.template_image_tags) {
                    row.checked = Some(0);
                }
            }
        }
        inv.rows
            .retain(|r| r.kind != "package" || !r.available.is_empty());
        let rows = inv
            .rows
            .iter()
            .map(|r| {
                let mut v = json!(r);
                expose_key(r, &mut v);
                let checked = r.checked.unwrap_or(inv.checked);
                let items = offers::offers(r, &prefs);
                v["checked"] = json!(checked);
                v["stale"] = json!(!offers::fresh(checked));
                v["snoozed"] = json!(!items.is_empty() && items.iter().all(|o| o.snoozed));
                v["offers"] = json!(
                    items
                        .iter()
                        .map(|offer| offer.public(r))
                        .collect::<Vec<_>>()
                );
                v
            })
            .collect::<Vec<_>>();
        results.push(json!({"node":id,"online":server["online"],"checked":inv.checked,"apps_checked":inv.apps_checked,"metadata":inv.metadata,
            "warnings":inv.displayed_warnings(),"warning_keys":inv.warning_keys,"reboot":inv.reboot,"rows":rows}));
    }
    Ok(json!({"servers":results}))
}

fn expose_key(row: &Component, view: &mut Value) {
    row.display(view);
    // The existing opaque key carries the catalog revision through the UI.
    // The storage field is private to the saved inventory.
    if let Some(fields) = view.as_object_mut() {
        fields.remove("catalog_revision");
        fields.insert("key".into(), json!(row.key()));
    }
}

pub(super) async fn call(s: &Web, action: &str, data: Value) -> Result<Value> {
    if action.starts_with("probe-") {
        return availability::call(s, action, &data).await;
    }
    if action == "diagnose" {
        let node = text(&data, "node")?;
        let id = text(&data, "id")?;
        let mut result = command(s, node, "monitor-diagnosis", json!({"id":id})).await?;
        let monitor =
            availability::call(s, "probe-list", &json!({"node":node,"instance":id})).await?;
        crate::diagnosis::present(&mut result);
        result["probes"] = monitor["items"].clone();
        result["node"] = json!(node);
        return Ok(result);
    }
    if action.starts_with("app-update-") {
        return batches::call(s, action, &data).await;
    }
    if action == "jobs" || action.starts_with("job-") {
        return jobs::manage(s, action, data).await;
    }
    if action == "update-center" {
        return center(s, &data).await;
    }
    let id = text(&data, "node")?;
    let server = target(s, id).await?;
    let db = &s.node.db;
    match action {
        "software" => {
            let mut inv: Inventory = db
                .load(&format!("inventory:{id}"))
                .await?
                .unwrap_or_default();
            inv.node = id.to_owned();
            let mut v = json!(inv);
            v["warnings"] = json!(inv.displayed_warnings());
            for (record, c) in v["rows"]
                .as_array_mut()
                .ok_or(crate::language::Msg("server.automation.missing_components"))?
                .iter_mut()
                .zip(&inv.rows)
            {
                expose_key(c, record);
            }
            v["online"] = server["online"].clone();
            Ok(v)
        }
        "scan-software" | "scan-updates" => {
            let src = if action == "scan-software" {
                "inventory"
            } else {
                data["source"].as_str().unwrap_or("all")
            };
            let state = s.clone();
            let (id, source) = (id.to_owned(), src.to_owned());
            tokio::spawn(
                crate::trace::Trace::current()
                    .scope(async move { scan(&state, &id, &source, true).await }),
            )
            .await?
        }
        "version-source" => {
            let key = text(&data, "key")?;
            let src = field(&data, "source");
            let mut inv = db
                .load::<Inventory>(&format!("inventory:{id}"))
                .await?
                .ok_or(crate::language::Msg("server.automation.collect"))?;
            ensure!(
                src.is_empty()
                    || inv.rows.iter().any(|r| r.key() == src
                        && matches!(r.kind.as_str(), "package" | "image" | "runtime" | "app")),
                crate::language::Msg("server.automation.select_source")
            );
            let row = inv
                .rows
                .iter_mut()
                .find(|r| r.key() == key && r.kind == "service")
                .ok_or(crate::language::Msg("server.automation.select_service"))?;
            row.link = src.into();
            row.version.clear();
            row.status = "unknown".into();
            row.available.clear();
            row.major.clear();
            row.next_tag.clear();
            row.checked = None;
            row.detail.clear();
            row.labels = crate::language::Labels::default();
            let slot = format!("version-source:{id}");
            let mut sources: BTreeMap<String, String> = db.load(&slot).await?.unwrap_or_default();
            if src.is_empty() {
                sources.remove(key);
            } else {
                sources.insert(key.into(), src.into());
            }
            apply_links(&mut inv);
            db.save(&slot, &sources).await?;
            db.save(&format!("inventory:{id}"), &inv).await?;
            Ok(json!(true))
        }
        "version-reminder" => {
            let guard = scan_slot(s, id).await;
            let _hold = guard
                .try_acquire()
                .map_err(|e| crate::language::Msg("server.automation.wait").because(e))?;
            let key = text(&data, "key")?;
            let snapshot = db
                .load::<Inventory>(&format!("versions:{id}"))
                .await?
                .ok_or(crate::language::Msg("server.automation.versions"))?;
            let item = snapshot
                .rows
                .iter()
                .find(|r| r.key() == key)
                .ok_or(crate::language::Msg("server.automation.component"))?;
            let offer = offers::select(item, &data)?;
            let mut prefs = reminders(db, id).await?;
            if prefs.get(key).is_some_and(|r| r.version == offer.version) {
                prefs.remove(key);
            }
            let until = match text(&data, "action")? {
                "day" => now() + 86400,
                "skip" => i64::MAX,
                "resume" => 0,
                _ => bail!(crate::language::Msg("server.automation.period")),
            };
            if until == 0 {
                prefs.remove(&offer.id);
            } else {
                prefs.insert(
                    offer.id.clone(),
                    Reminder {
                        version: offer.version.into(),
                        until,
                    },
                );
            }
            let slot = format!("available-versions:{id}");
            let mut last: Seen = db.load(&slot).await?.unwrap_or_default();
            if last.versions.get(key).is_some_and(|v| v == offer.version) {
                last.versions.remove(key);
            }
            last.versions.remove(&offer.id);
            last.pending.retain(|_, waiting| {
                waiting.offers.remove(&offer.id);
                !waiting.offers.is_empty()
            });
            let reminders = format!("reminders:{id}");
            let source = release_keys(id, &item.kind);
            let shown = if item.kind == "catalog" {
                json!(item.catalog_revision)
            } else {
                json!(offer.version)
            };
            db.finish_write(move |db| {
                let tx = db.transaction()?;
                crate::store::put(&tx, &reminders, &prefs)?;
                crate::store::put(&tx, &slot, &last)?;
                // Rearm only this release. A newer dedicated check may
                // already have replaced the version shown in the UI.
                if let Some((marker, receipt)) = source
                    && !shown.is_null()
                {
                    let waiting = format!("pending-release:{receipt}");
                    let current = crate::store::get::<ObservedRelease>(
                        &tx,
                        &format!("observed-release:{receipt}"),
                    )?
                    .map(|r| r.period)
                    .or(crate::store::get::<PendingRelease>(&tx, &waiting)?.map(|r| r.period))
                    .or(crate::store::get::<Value>(&tx, &marker)?);
                    if current.is_none_or(|value| value == shown) {
                        tx.execute(
                            "DELETE FROM kv WHERE k IN (?1,?2,?3) OR k GLOB ?4",
                            rusqlite::params![marker, receipt, waiting, format!("{receipt}:*")],
                        )?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            Ok(json!(true))
        }
        _ => bail!(crate::language::Msg("server.automation.maintenance_step")),
    }
}
pub(super) async fn run(s: Web) {
    // Let activation, upgrade recovery and instance reconciliation settle
    // before contacting an executor. Due schedules catch up in the first tick.
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        batches::kick(&s);
        let slot = now() / 60;
        if let Err(e) = jobs::tick(&s, slot).await {
            eprintln!("Arivo: scheduler · {e}");
        }
        tokio::time::sleep(Duration::from_secs((60 - now().rem_euclid(60)) as u64)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn maintenance_does_not_consume_a_busy_service_list() -> Result<()> {
        let (_home, s, _listener) = web_fixture().await?;
        s.node.services.sources.write().await.mark_complete();
        let _slot = s.node.jobs.acquire().await?;
        s.node
            .sync_instances
            .store(true, std::sync::atomic::Ordering::Release);
        for refresh in [true, false] {
            let query = json!({"refresh":refresh});
            let snapshot = s.node.call("services", query.clone()).await?;
            assert_eq!(snapshot["busy"], true);
            assert_eq!(snapshot["items"], json!([]));
            let error = command(&s, "local", "services", query).await.unwrap_err();
            assert_eq!(crate::problem::detail(&error).key, "server.services.busy");
        }
        s.node
            .sync_instances
            .store(false, std::sync::atomic::Ordering::Release);
        drop(_slot);
        let available = command(&s, "local", "services", json!({})).await?;
        assert_eq!(available["items"].as_array().unwrap().len(), 3);
        Ok(())
    }

    #[test]
    fn template_scans_share_only_matching_groups_and_charge_one_slot_per_repository() {
        let mut scan = TagChecks::default();
        let meta = json!({"repository":"n8nio/n8n","repositories":{"app":"n8nio/n8n","runner":"n8nio/runners"},
            "enabled":true,"selected_tag":"2.1.0"});
        let mut app = json!({"id":"first:prod","template":"n8n","template_images":meta});
        let summary = json!({"tag":"2.1.1","major":"3.1.0","incomplete":false});
        let mut result =
            json!({"template_images":meta,"tag_offers":summary,"items":[{"current":"first"}]});
        assert!(!scan.skip(&app));
        scan.complete(&app, &mut result, false);
        assert_eq!(scan.used, 2);
        for i in 0..40 {
            app["id"] = json!(format!("second:{i}"));
            assert!(scan.skip(&app));
            let mut twin = json!({"template_images":meta,"items":[{"current":"second"}]});
            scan.complete(&app, &mut twin, true);
            assert_eq!(twin["items"][0]["current"], "second");
            assert_eq!(twin["tag_offers"], summary);
        }
        assert_eq!(scan.used, 2);
        let mut other = app.clone();
        other["connections"]["registries"]["docker.io"] = json!("different-profile");
        assert!(!scan.skip(&other));
        let mut switched = json!({"template_images":meta});
        switched["template_images"]["repositories"]["runner"] = json!("team/runner");
        scan.complete(&app, &mut switched, true);
        assert!(switched["tag_offers"]["tag"].is_null());
        assert_eq!(switched["tag_offers"]["incomplete"], true);
        other["template_images"] = switched["template_images"].clone();
        assert!(!scan.skip(&other));
        assert_eq!(scan.used, 6);
        for i in 1..=13 {
            other["template_images"]["selected_tag"] = json!(format!("2.1.{i}"));
            assert!(!scan.skip(&other));
        }
        assert_eq!(scan.used, MAX_TAG_QUERIES);
        other["template_images"]["selected_tag"] = json!("2.2.0");
        let mut over_limit = json!({"template_images":other["template_images"]});
        assert!(scan.skip(&other));
        scan.complete(&other, &mut over_limit, true);
        assert_eq!(over_limit["tag_offers"]["limited"], true);
        assert!(over_limit["tag_offers"]["tag"].is_null());
        let mut twin = json!({"template_images":meta});
        assert!(scan.skip(&app));
        scan.complete(&app, &mut twin, true);
        assert_eq!(twin["tag_offers"], summary);
        let mut opaque = json!({"template":"it-tools","template_images":{"enabled":true,"selected_tag":"latest"}});
        assert!(scan.skip(&opaque));
        scan.complete(&opaque.clone(), &mut opaque, true);
        assert_eq!(opaque["tag_offers"]["incomplete"], false);
        assert_eq!(scan.used, MAX_TAG_QUERIES);
    }

    #[test]
    fn one_actionable_template_offer_set_preserves_companion_and_instance_identity() -> Result<()> {
        let project = "automation:prod";
        let mut apps = json!([{"id":project, "template":"n8n", "image_tag":"2.1.0", "runtime":{"release":"same"}}]);
        let blank = |apps: &Value| {
            Inventory::build(&json!({"id":"local"}), Scan::default(), &json!({}), apps)
        };
        let sha = |n: &str| format!("sha256:{}", n.repeat(64));
        let result = json!({
            "kind":"images",
            "template_images":{"enabled":true, "services":["app","runner"], "selected_tag":"2.1.0", "repository":"n8nio/n8n",
                "repositories":{"app":"n8nio/n8n","runner":"n8nio/runners"},"app_digest":sha("d")},
            "items":[
                {"name":"db","current":sha("a"),"image":"postgres:17.12-alpine","source":"fixed","available":false},
                {"name":"runner","current":sha("b"),"image":"n8nio/runners:2.1.0","source":"registry","latest":sha("c"),"available":true},
                {"name":"app","current":sha("d"),"image":"n8nio/n8n:2.1.0","source":"registry","available":false}
            ],
            "tag_offers":{"tag":"2.1.1","major":"3.0.0","incomplete":true}
        });
        let mut inv = blank(&apps)?;
        apply_versions(&mut inv, project, Ok(result.clone()));
        offers::mark_apps(&mut inv, &apps)?;
        let row = inv.rows.iter().find(|r| r.template_image_tags).unwrap();
        assert_eq!(row.project, project);
        assert_eq!(row.source, "n8nio/n8n:2.1.0");
        assert_eq!(row.version, sha("d"));
        assert_eq!(row.available, sha("c"));
        assert_eq!(row.image_offer_service, "runner");
        assert_eq!(row.image_offer_current, sha("b"));
        assert!(row.tags_incomplete && row.restart);
        let mut legacy = json!(row);
        legacy
            .as_object_mut()
            .unwrap()
            .remove("image_offer_current");
        let legacy: Component = serde_json::from_value(legacy)?;
        let direct = offers::select(&legacy, &json!({"offer":"direct","version":sha("c")}))?;
        let message = direct.summary(&legacy, &BTreeMap::new()).english();
        assert!(message.contains("automation:prod · runner") && message.contains("2.1.0 → "));
        assert!(!message.contains(&sha("d")));
        let prefs = BTreeMap::new();
        assert_eq!(offers::actionable(&inv, &prefs).len(), 3);
        assert!(
            inv.rows
                .iter()
                .filter(|r| r.kind == "image" && r.name != "app")
                .all(|r| !r.template_image_tags && offers::offers(r, &prefs).is_empty())
        );
        let mut saved = blank(&apps)?;
        offers::reuse_apps(&mut saved, &apps, serde_json::from_value(json!(inv))?)?;
        assert_eq!(offers::actionable(&saved, &prefs).len(), 3);
        apps[0]["image_tag"] = json!("2.1.1");
        let mut fresh = blank(&apps)?;
        offers::reuse_apps(&mut fresh, &apps, inv)?;
        assert!(offers::actionable(&fresh, &prefs).is_empty());
        for (path, value) in [
            ("/kind", json!("git")),
            ("/template_images/app_digest", json!(sha("b"))),
            ("/items/1/image", json!("n8nio/runners:2.2.0")),
            ("/items/1/image", json!("other/runner:2.1.0")),
            ("/items/1/name", json!("other")),
            ("/template_images/repository", json!("other/image")),
            ("/tag_offers/tag", json!("1.9.9")),
            ("/tag_offers/tag", json!("other/image:2.1.1")),
            ("/tag_offers/major", json!("2.3.0")),
        ] {
            let mut invalid = result.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            let mut inventory = blank(&apps)?;
            apply_versions(&mut inventory, project, Ok(invalid));
            assert!(
                inventory
                    .rows
                    .iter()
                    .any(|r| r.kind == "app" && r.status == "error"),
                "{path}"
            );
            assert!(!inventory.rows.iter().any(|r| r.kind == "image"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn template_notices_keep_the_same_digest_through_partial_manifest_checks() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = crate::notify::Notifications::default();
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true}},
                "rules":{"local":{"routes":{"updates":["mail"]}}}}),
        )
        .await?;
        let apps = json!([
            {"id":"work:prod","template":"n8n","runtime":{"release":"one"}},
            {"id":"work:copy","template":"n8n","runtime":{"release":"two"}}
        ]);
        let sha = |n: &str| format!("sha256:{}", n.repeat(64));
        let scan = |missing: &str, moved: bool| -> Result<Inventory> {
            let mut inv =
                Inventory::build(&json!({"id":"local"}), Scan::default(), &json!({}), &apps)?;
            for (project, changed) in [("work:prod", "runner"), ("work:copy", "app")] {
                let mut items = Vec::new();
                for (service, repo, current) in
                    [("app", "n8nio/n8n", "d"), ("runner", "n8nio/runners", "b")]
                {
                    let known = service != missing;
                    let available = known && moved && service == changed;
                    items.push(json!({"name":service,"image":format!("{repo}:2.1.0"),
                        "current":sha(current),"latest":sha(if available {"c"} else {current}),
                        "source":if known {"registry"} else {"unknown"},"available":available}));
                }
                apply_versions(
                    &mut inv,
                    project,
                    Ok(json!({
                        "kind":"images","items":items,
                        "template_images":{"enabled":true,"services":["app","runner"],"selected_tag":"2.1.0",
                            "repository":"n8nio/n8n","repositories":{"app":"n8nio/n8n","runner":"n8nio/runners"},
                            "app_digest":sha("d")},
                        "tag_offers":{"tag":"2.1.1","major":null,"incomplete":false}
                    })),
                );
            }
            offers::mark_apps(&mut inv, &apps)?;
            let mut linked = Component::new("service", "worker", "", "systemd");
            linked.link = inv
                .rows
                .iter()
                .find(|r| r.project == "work:copy" && r.template_image_tags)
                .unwrap()
                .key();
            inv.rows.push(linked);
            apply_links(&mut inv);
            Ok(serde_json::from_value(json!(inv))?)
        };
        let complete = scan("", true)?;
        let expected = offers::actionable(&complete, &BTreeMap::new());
        assert_eq!(expected.len(), 6);
        let mut detached = scan("runner", true)?;
        let service = detached
            .rows
            .iter_mut()
            .find(|r| r.kind == "service")
            .unwrap();
        service.link.clear();
        service.tags_incomplete = true;
        assert!(service.digest_incomplete);
        apply_links(&mut detached);
        let service = detached.rows.iter().find(|r| r.kind == "service").unwrap();
        assert!(!service.digest_incomplete && !service.tags_incomplete);
        notifications(&db, &notify, &complete, "hub").await?;
        let events = db.events(Some("update".into()), 12).await?;
        assert_eq!(events.len(), 1);
        let text = Text::from_server(&events[0]["presentation"]).unwrap();
        let sent = db
            .run(|db| {
                Ok(db.query_row(
                    "SELECT message FROM deliveries WHERE channel='mail'",
                    [],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await?;
        let detected = crate::util::utc_stamp(events[0]["ts"].as_i64().unwrap()).english();
        assert_eq!(
            sent,
            text.english()
                .replacen('\n', &format!("\nDetected  {detected}\n"), 1)
        );
        assert!(sent.contains("work:prod · runner · Image changed under tag 2.1.0"));
        assert!(sent.contains("work:copy · app · Image changed under tag 2.1.0"));
        assert!(!sent.contains("n8nio/"));
        for language in ["en", "de", "ru"] {
            let message = text.render(crate::language::resolve("panel", language));
            for (name, from) in [("work:prod · runner", "b"), ("work:copy · app", "d")] {
                let change = format!("{} → {}", sha(from), sha("c"));
                assert!(
                    message
                        .lines()
                        .any(|line| line.contains(name) && line.contains(&change)),
                    "{message}"
                );
            }
            assert_eq!(message.matches("2.1.0 → 2.1.1").count(), 3);
            assert!(
                message
                    .lines()
                    .any(|line| line.starts_with("worker · work:copy · app · ")
                        && line.ends_with("2.1.0 → 2.1.1")),
                "{message}"
            );
        }
        for missing in ["runner", "app"] {
            let partial = scan(missing, true)?;
            let actions = offers::actionable(&partial, &BTreeMap::new());
            assert_eq!(actions.len(), 3);
            assert!(actions.keys().all(|id| id.starts_with("tag|")));
            assert!(
                partial
                    .rows
                    .iter()
                    .any(|r| r.kind == "service" && r.digest_incomplete)
            );
            notifications(&db, &notify, &partial, "hub").await?;
            let seen = db.load::<Seen>("available-versions:local").await?.unwrap();
            assert_eq!(seen.versions.len(), expected.len());
            for (id, version) in &expected {
                assert_eq!(seen.versions[id], *version);
            }
            notifications(&db, &notify, &complete, "hub").await?;
        }
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 1);
        // A complete check can withdraw the digest and rearm a later announcement.
        notifications(&db, &notify, &scan("", false)?, "hub").await?;
        notifications(&db, &notify, &complete, "hub").await?;
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 2);
        db.run(|db| {
            let sent: u32 = db.query_row(
                "SELECT COUNT(*) FROM deliveries WHERE channel='mail'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(sent, 2);
            Ok(())
        })
        .await
    }

    #[tokio::test]
    async fn linked_service_scan_and_rule_compare_the_same_companion_and_tags() -> Result<()> {
        let sha = |n: &str| format!("sha256:{}", n.repeat(64));
        for legacy in [false, true] {
            let mut image = Component::new("image", "app", &sha("a"), "private.example/app:2.1.0");
            image.project = "work:prod".into();
            image.template_image_tags = true;
            image.image_offer_service = "runner".into();
            if !legacy {
                image.image_offer_current = sha("b");
            }
            image.candidate(&sha("c"));
            image.next_tag = "2.1.1".into();
            image.major = "3.0.0".into();
            let mut service = Component::new("service", "worker", "", "systemd");
            service.link = image.key();
            let mut inv = Inventory {
                checked: now(),
                node: "local".into(),
                rows: vec![image, service],
                ..Default::default()
            };
            apply_links(&mut inv);
            let inv: Inventory = serde_json::from_value(json!(inv))?;
            let db = Store::open(std::path::Path::new(":memory:"))?;
            notifications(&db, &Default::default(), &inv, "demo").await?;
            let events = db.events(Some("update".into()), 10).await?;
            let scan = Text::from_server(&events[0]["presentation"]).unwrap();
            let mut summary = UpdateSummary::default();
            assert_eq!(
                offers::rule_offers(&inv, &BTreeMap::new(), &mut summary).len(),
                6
            );
            let rule = summary.message("demo").unwrap();
            let from = if legacy { "2.1.0".to_owned() } else { sha("b") };
            let mut outdated = inv.rows[1].clone();
            outdated.available = sha("e");
            let old = offers::select(&outdated, &json!({"offer":"direct","version":sha("e")}))?
                .summary(&outdated, &offers::linked_images(&inv));
            for (tag, changed, contents, compatible, unknown) in [
                (
                    "en",
                    "Image changed under tag",
                    "Tag contents",
                    "Compatible tag",
                    "Unknown",
                ),
                (
                    "ru",
                    "Изменился образ под тегом",
                    "Содержимое тега",
                    "Совместимый тег",
                    "Неизвестно",
                ),
                (
                    "de",
                    "Geändertes Image mit Tag",
                    "Tag-Inhalt",
                    "Kompatibler Tag",
                    "Unbekannt",
                ),
            ] {
                let expected = if legacy {
                    contents.into()
                } else {
                    format!("{changed} 2.1.0")
                };
                let language = crate::language::resolve("panel", tag);
                let stale = old.render(language);
                assert!(
                    stale.ends_with(&format!("{unknown} → {}", sha("e"))),
                    "{stale}"
                );
                assert!(!stale.contains("runner") && !stale.contains("work:prod"));
                for text in [&scan, &rule] {
                    let body = text.render(language);
                    assert!(
                        body.contains(&format!(
                            "worker · work:prod · runner · {expected} · {from} → {}",
                            sha("c")
                        )),
                        "{body}"
                    );
                    assert!(
                        body.contains(&format!(
                            "worker · work:prod · app · {compatible} · 2.1.0 → 2.1.1"
                        )),
                        "{body}"
                    );
                    assert_eq!(body.matches("2.1.0 → 3.0.0").count(), 2);
                    assert!(!body.contains(&sha("a")) && !body.contains("private.example"));
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn temporary_registry_page_loss_does_not_repeat_an_announcement() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = crate::notify::Notifications::default();
        let mut row = Component::new("image", "app", "sha256:1", "demo/app:1.2.3");
        row.project = "demo:prod".into();
        row.template_image_tags = true;
        let mut inv = Inventory {
            checked: now(),
            node: "local".into(),
            rows: vec![row],
            ..Default::default()
        };
        for tag in ["1.2.4", "", "1.2.4", "1.2.5"] {
            let row = &mut inv.rows[0];
            row.tags_incomplete = tag.is_empty();
            row.next_tag = tag.into();
            row.status = if tag.is_empty() {
                "unchanged"
            } else {
                "new-tag"
            }
            .into();
            notifications(&db, &notify, &inv, "demo").await?;
        }
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 2);
        Ok(())
    }

    #[test]
    fn pinned_images_registry_failures_and_new_major_are_distinct() {
        let mut inv = Inventory::default();
        inv.rows
            .push(Component::new("app", "web:prod", "1.2.3", "Git"));
        apply_versions(
            &mut inv,
            "web:prod",
            Ok(json!({"items":[
                {"name":"cache","current":"1","source":"fixed","image":"vendor/cache@sha256:test","available":false},
                {"name":"db","current":"2","source":"unknown","image":"vendor/db","available":false},
                {"name":"web","current":"1","source":"registry","image":"vendor/web","latest":"2","available":true}
            ]})),
        );
        assert_eq!(inv.rows[1].status, "pinned");
        assert_eq!(inv.rows[2].status, "unknown");
        assert_eq!(inv.rows[3].available, "2");
        compare(&mut inv.rows[0], "2.0.0");
        assert_eq!(inv.rows[0].major, "2.0.0");
        assert_eq!(inv.rows[0].available, "");
        let mut row = Component::new("image", "app", "latest", "registry");
        compare(&mut row, "nightly");
        assert_eq!(row.status, "unknown");
    }
    #[tokio::test]
    async fn incomplete_image_checks_preserve_only_the_same_deployment_until_verified() -> Result<()>
    {
        for case in [
            "error",
            "legacy",
            "unknown",
            "malformed",
            "empty-row",
            "partial-row",
            "packages",
            "changed",
            "withdrawn",
            "deleted",
            "replaced",
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("panel.db");
            let notify = crate::notify::Notifications::default();
            let db = Store::open(&path)?;
            db.save(
                "channels",
                &json!({
                    "channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
                    "rules":{"local":{"routes":{"updates":["mail","webhook"]}}}
                }),
            )
            .await?;
            db.run(|db| {
                for _ in 0..64 {
                    db.execute(
                        "INSERT INTO deliveries(ts,channel,node,message,state,due,tries)
                        VALUES(1,'webhook','local','old','waiting',1,0)",
                        [],
                    )?;
                }
                Ok(())
            })
            .await?;
            drop(db);
            let withdrawn = matches!(case, "withdrawn" | "deleted" | "replaced");
            for pass in 0..4 {
                let db = Store::open(&path)?;
                let release = if case == "replaced" && pass > 0 {
                    "second"
                } else {
                    "first"
                };
                let mut apps = json!([{"id":"shop:prod","method":"docker","version":"1.0",
                    "runtime":{"release":release}}]);
                if pass == 0 {
                    apps.as_array_mut()
                        .unwrap()
                        .push(json!({"id":"other:prod","method":"docker"}));
                } else if pass == 1 && case == "deleted" {
                    apps = json!([]);
                }
                let mut inv =
                    Inventory::build(&json!({"id":"local"}), Scan::default(), &json!({}), &apps)?;
                inv.checked = now();
                let report = |tag: &str, unknown: bool| {
                    json!({"kind":"images","items":[{
                        "name":"web","image":"registry.test/shop/web:latest","current":"sha256:111",
                        "latest":tag,"available":!unknown,"source":if unknown {"unknown"} else {"remote"}
                    }]})
                };
                if pass == 1 && case == "packages" {
                    offers::reuse_apps(&mut inv, &apps, Inventory::default())?;
                } else {
                    if pass == 0 {
                        apply_versions(&mut inv, "other:prod", Ok(report("sha256:333", false)));
                    }
                    let result = if pass == 1 {
                        match case {
                            "unknown" => Ok(report("sha256:222", true)),
                            "malformed" => Ok(json!({"kind":"images"})),
                            "empty-row" => Ok(json!({"kind":"images","items":[{}]})),
                            "partial-row" => Ok(json!({"kind":"images","items":[{
                                "name":"web","image":"registry.test/shop/web:latest","current":"sha256:111"
                            }]})),
                            "withdrawn" | "deleted" => Ok(json!({"kind":"images","items":[]})),
                            _ => Err(anyhow::anyhow!("source offline")),
                        }
                    } else {
                        Ok(report(
                            if case == "changed" && pass > 1 {
                                "sha256:444"
                            } else {
                                "sha256:222"
                            },
                            false,
                        ))
                    };
                    apply_versions(&mut inv, "shop:prod", result);
                    offers::mark_apps(&mut inv, &apps)?;
                }
                notifications(&db, &notify, &inv, "box").await?;
                if pass == 0 && case == "legacy" {
                    db.run(|db| {
                        db.execute("UPDATE kv SET v=json_remove(v,'$.deployments') WHERE k='available-versions:local'",[])?;
                        Ok(())
                    }).await?;
                }
                if pass == 0 {
                    db.run(|db| {
                        db.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
                        Ok(())
                    })
                    .await?;
                }
                if pass == 1 {
                    let seen = db.load::<Seen>("available-versions:local").await?.unwrap();
                    assert_eq!(seen.pending.contains_key("webhook"), !withdrawn, "{case}");
                    assert_eq!(seen.versions.len(), usize::from(!withdrawn), "{case}");
                    assert!(offers::actionable(&inv, &BTreeMap::new()).is_empty());
                }
            }
            let db = Store::open(&path)?;
            let count = async |value: &'static str| {
                db.run(move |db| Ok(db.query_row(
                "SELECT count(*) FILTER(WHERE channel='mail'),count(*) FILTER(WHERE channel='webhook')
                    FROM deliveries WHERE instr(message,?1)>0",
                [value], |row| Ok((row.get::<_,u32>(0)?,row.get::<_,u32>(1)?))
            )?)).await
            };
            assert_eq!(count("sha256:333").await?, (1, 0), "{case}");
            assert_eq!(
                count("sha256:222").await?,
                (1 + u32::from(withdrawn), u32::from(case != "changed")),
                "{case}"
            );
            assert_eq!(
                count("sha256:444").await?,
                if case == "changed" { (1, 1) } else { (0, 0) },
                "{case}"
            );
            assert_eq!(
                db.events(Some("update".into()), 20).await?.len(),
                1 + usize::from(withdrawn || case == "changed"),
                "{case}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn repeated_checks_enqueue_each_channel_once_and_report_a_new_version() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = crate::notify::Notifications::default();
        db.save(
            "channels",
            &json!({"channels":{"telegram":{"enabled":true},"webhook":{"enabled":true}},
            "rules":{"local":{"routes":{"updates":["telegram","webhook"]}}}}),
        )
        .await?;
        let mut inv = Inventory {
            node: "local".into(),
            checked: now(),
            ..Inventory::default()
        };
        let mut row = Component::new("package", "curl", "1.0", "APT");
        row.candidate("1.1");
        inv.rows.push(row);
        for _ in 0..2 {
            notifications(&db, &notify, &inv, "local").await?
        }
        db.run(|c| {
            assert_eq!(
                c.query_row("SELECT COUNT(*) FROM deliveries", [], |row| row
                    .get::<_, i64>(0))?,
                2
            );
            c.execute(
                "UPDATE deliveries SET state='failed' WHERE channel='webhook'",
                [],
            )?;
            Ok(())
        })
        .await?;
        notifications(&db, &notify, &inv, "local").await?;
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 1);
        inv.rows[0].important = true;
        inv.rows[0].candidate("1.2");
        notifications(&db, &notify, &inv, "local").await?;
        let notices = db.events(Some("update".into()), 12).await?;
        assert_eq!(notices.len(), 2);
        let ru = crate::language::resolve("panel", "ru");
        for (index, important) in [(0, true), (1, false)] {
            let text = Text::from_server(&notices[index]["presentation"]).unwrap();
            assert_eq!(text.render(ru).contains("есть важные"), important);
            assert_eq!(
                field(&notices[index], "message").contains("important"),
                important
            );
            assert_eq!(notices[index]["message"], text.english());
        }
        db.run(|c| {
            assert_eq!(
                c.query_row("SELECT COUNT(*) FROM deliveries", [], |row| row
                    .get::<_, i64>(0))?,
                4
            );
            Ok(())
        })
        .await?;
        Ok(())
    }
}
