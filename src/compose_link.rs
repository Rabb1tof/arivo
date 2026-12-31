//! Owner-only, reversible references to externally launched Compose projects.
//! The privileged executor reads and compares. Only the local node writes a
//! reference, in one SQLite transaction. No Deployment or management grant
//! is manufactured, and no integration, route or scheduler consumes a link.
use crate::{
    broker::Task,
    language::Msg,
    local_policy::Feature,
    node::Node,
    runtime,
    store::{self, Store},
    util::{digest, field, ident, secure_eq, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

#[path = "compose_bundle.rs"]
mod bundle;
#[path = "compose_inventory.rs"]
mod inventory;

const PREFIX: &str = "compose-link:";
const STALE: Msg = Msg("server.compose.stale");
const MISSING: Msg = Msg("server.compose.missing");

#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct Source {
    directory: String,
    files: Vec<String>,
    environment: Vec<String>,
    profiles: Vec<String>,
    replicas: BTreeMap<String, usize>,
    commit: String,
}

#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    project: String,
    engine: String,
    ids: Vec<String>,
    #[serde(default)]
    source: Source,
}
impl Selection {
    fn validate(&self) -> Result<()> {
        project_name(&self.project)?;
        let valid = crate::docker_inventory::valid_id;
        ensure!(
            valid(&self.engine)
                && (1..=64).contains(&self.ids.len())
                && self.ids.iter().all(|id| valid(id))
                && self.ids.windows(2).all(|p| p[0] < p[1]),
            crate::language::Msg("server.ops.select_project")
        );
        let s = &self.source;
        ensure!(
            s.files.len() <= 16
                && s.environment.len() <= 16
                && s.profiles.len() <= 32
                && s.replicas.len() <= 64
                && s.directory.len() <= 512
                && s.profiles.iter().all(|p| ident(p).is_ok())
                && s.replicas
                    .iter()
                    .all(|(k, n)| ident(k).is_ok() && (1..=64).contains(n))
                && (s.commit.is_empty() || runtime::commit_id(&s.commit)),
            crate::language::Msg("server.ops.check_commit")
        );
        Ok(())
    }
}
fn project_name(name: &str) -> Result<&str> {
    ident(name)?;
    ensure!(
        name.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b)),
        crate::language::Msg("server.ops.compose_name")
    );
    Ok(name)
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Report {
    source: Source,
    service_files: BTreeMap<String, Vec<String>>,
    members: Vec<Value>,
    issues: Vec<Value>,
    #[serde(default)]
    variables: BTreeMap<String, Vec<String>>,
}
impl Report {
    fn port_issue(
        &mut self,
        service: &str,
        current: runtime::deploy_review::labels::Line,
        proposed: runtime::deploy_review::labels::Line,
    ) {
        let index = self.issues.len();
        self.issue(service, "ports", &current.source, &proposed.source);
        if let Some(item) = self.issues.get_mut(index) {
            current.save(&mut item["display_labels"], "current");
            proposed.save(&mut item["display_labels"], "proposed");
        }
    }

    fn issue(&mut self, service: &str, key: &str, current: &str, proposed: &str) {
        if self.issues.len() < 128 {
            self.issues
                .push(json!({"service":service,"field":key,"current":current,"proposed":proposed}));
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Evidence {
    // A digest over private inputs stays on this node. Only a scoped
    // confirmation signed by the long-running node is returned to the hub.
    basis: String,
    report: Report,
}
pub(crate) async fn review(root: &Path, selection: Selection) -> Result<Value> {
    selection.validate()?;
    let _hold = runtime::lock_raw(root)?;
    let mut report = Report::default();
    let mut stage = "inventory";
    let result = inventory::compare(&selection, &mut report, &mut stage).await;
    let basis = match result {
        Ok(stamp) if report.issues.is_empty() && report.members.len() == selection.ids.len() => {
            stamp
        }
        Ok(_) => String::new(),
        Err(_) => {
            // Neither parse failures nor diagnostic output from Compose,
            // Docker, Git or the filesystem can cross the socket.
            report.issue("", stage, "unknown", "unknown");
            String::new()
        }
    };
    let evidence = Evidence { basis, report };
    ensure!(
        serde_json::to_vec(&evidence)?.len() <= 384 * 1024,
        crate::language::Msg("server.ops.description_length")
    );
    Ok(json!(evidence))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    service: String,
    #[serde(default)]
    image: String,
    #[serde(default)]
    replicas: Option<usize>,
}
impl Draft {
    fn validate(&self, report: &Report) -> Result<()> {
        ensure!(
            ident(&self.service).is_ok()
                && report.members.iter().any(|m| m["service"] == self.service),
            crate::language::Msg("server.ops.select_service")
        );
        ensure!(
            (!self.image.is_empty() || self.replicas.is_some())
                && (self.image.is_empty() || inventory::image_name(&self.image))
                && self.replicas.is_none_or(|n| (1..=64).contains(&n)),
            crate::language::Msg("server.ops.image_replicas")
        );
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Link {
    operation: Uuid,
    selection: Selection,
    source: Source,
    basis: String,
    receipt: String,
    created: i64,
    draft: Option<Draft>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Slot {
    version: Uuid,
    link: Option<Link>,
}
impl Slot {
    fn public(&self) -> Option<Value> {
        self.link.as_ref().map(|link| {
            json!({
                "project":link.selection.project,"engine":link.selection.engine,
                "ids":link.selection.ids,"version":self.version,"created":link.created,"operation":link.operation,
                "draft":link.draft,"source":link.source,
            })
        })
    }
    fn checked(&self, data: &Value) -> Result<&Link> {
        let link = self.link.as_ref().ok_or(MISSING)?;
        ensure!(data["version"] == self.version.to_string(), STALE);
        Ok(link)
    }
}

async fn save(
    node: &Node,
    project: &str,
    prior: Uuid,
    next: Option<Link>,
    message: Msg,
) -> Result<Value> {
    node.require_feature(Feature::ComposeLink).await?;
    let key = format!("{PREFIX}{project}");
    let project = project.to_owned();
    let record = Store::text_writer(
        "project",
        Some((&project, "owner", "done")),
        message.into(),
        Value::Null,
    );
    node.db
        .finish_write(move |db| {
            let tx = db.transaction()?;
            let current = store::get::<Slot>(&tx, &key)?.unwrap_or_default();
            ensure!(current.version == prior, STALE);
            // Keep only a new generation after unlinking. An old approval cannot
            // recreate a link even when the external stack has not changed.
            let slot = Slot {
                version: Uuid::new_v4(),
                link: next,
            };
            store::put(&tx, &key, &slot)?;
            record(&tx)?;
            tx.commit()?;
            Ok(json!({"project":project,"version":slot.version,"linked":slot.link.is_some()}))
        })
        .await
}

pub(crate) async fn call(node: &Node, op: &str, data: &Value) -> Result<Value> {
    if op == "compose-links" {
        let links = node.db.list::<Slot>(PREFIX).await?;
        return Ok(json!({"links":links.iter().filter_map(Slot::public).collect::<Vec<_>>()}));
    }
    let project = project_name(text(data, "project")?)?;
    let _check = tokio::time::timeout(std::time::Duration::from_secs(30), node.checks.acquire())
        .await
        .map_err(|error| crate::language::Msg("server.ops.comparing").because(error))??;
    let slot = node
        .db
        .load::<Slot>(&format!("{PREFIX}{project}"))
        .await?
        .unwrap_or_default();
    if op == "compose-unlink" {
        slot.checked(data)?;
        ensure!(
            data["confirm"] == true,
            crate::language::Msg("server.ops.unlink")
        );
        return save(
            node,
            project,
            slot.version,
            None,
            Msg("server.compose.unlinked"),
        )
        .await;
    }
    let selection = if data.get("selection").is_some()
        && matches!(op, "compose-review" | "compose-link")
    {
        let s: Selection = serde_json::from_value(data["selection"].clone())
            .map_err(|error| crate::language::Msg("server.ops.select_compose").because(error))?;
        ensure!(s.project == project, STALE);
        s.validate()?;
        s
    } else {
        slot.checked(data)?.selection.clone()
    };
    let result = node
        .broker
        .run(Task::ComposeReview {
            selection: Box::new(selection.clone()),
        })
        .await?;
    let Evidence { basis, mut report } = serde_json::from_value(result)
        .map_err(|error| crate::language::Msg("server.ops.compose_agent").because(error))?;
    let returned = report
        .members
        .iter()
        .map(|m| field(m, "id"))
        .collect::<BTreeSet<_>>();
    let complete = crate::docker_inventory::valid_id(&basis)
        && report.issues.is_empty()
        && report.members.len() == selection.ids.len()
        && returned
            .iter()
            .copied()
            .eq(selection.ids.iter().map(String::as_str));
    if !complete && report.issues.is_empty() {
        report.issue("", "members", "unknown", "unknown");
    }
    let changed = slot
        .link
        .as_ref()
        .is_some_and(|v| !complete || v.selection != selection || v.basis != basis);
    if changed {
        report.issue("", "drift", "unknown", "unknown");
    }
    let stamp = runtime::launch_state::seal(&basis, &json!(["compose", slot.version, selection]))?;
    let ready = complete && !changed;
    match op {
        "compose-review" | "compose-plan" => {
            let plan = if op == "compose-plan" {
                let draft = slot
                    .checked(data)?
                    .draft
                    .as_ref()
                    .ok_or(crate::language::Msg("server.ops.save_draft"))?;
                Some(json!({"draft":draft,"current":ready,"can_apply":false,
                    "downtime":true,"writable_layer":"unknown","backup":"unknown",
                    "affected":report.members.iter().filter(|v|v["service"]==draft.service)
                        .map(|v|&v["id"]).collect::<Vec<_>>()}))
            } else {
                None
            };
            Ok(
                json!({"project":project,"engine":selection.engine,"review":report,"ready":ready,
                "linked":slot.link.is_some(),"version":slot.version,"checked":crate::now(),
                "token":ready.then_some(stamp),"plan":plan}),
            )
        }
        "compose-link" => {
            ensure!(
                data["confirm"] == true && ready && data["selection"].is_object(),
                STALE
            );
            let accepted = text(data, "token")?;
            if let Some(link) = slot.link.as_ref() {
                ensure!(secure_eq(&link.receipt, accepted), STALE);
                return Ok(json!({"project":project,"version":slot.version,"linked":true}));
            }
            ensure!(secure_eq(&stamp, accepted), STALE);
            let link = Link {
                operation: Uuid::parse_str(text(data, "request_id")?)?,
                selection,
                source: report.source,
                basis,
                receipt: stamp,
                created: crate::now(),
                draft: None,
            };
            save(
                node,
                project,
                slot.version,
                Some(link),
                Msg("server.compose.linked"),
            )
            .await
        }
        "compose-draft" => {
            let mut link = slot.checked(data)?.clone();
            ensure!(ready && secure_eq(&stamp, text(data, "token")?), STALE);
            let draft: Draft = serde_json::from_value(data["draft"].clone())
                .map_err(|error| crate::language::Msg("server.ops.revise_draft").because(error))?;
            draft.validate(&report)?;
            link.operation = Uuid::parse_str(text(data, "request_id")?)?;
            link.draft = Some(draft);
            save(
                node,
                project,
                slot.version,
                Some(link),
                Msg("server.compose.draft"),
            )
            .await
        }
        _ => bail!(crate::language::Msg("server.ops.compose_action")),
    }
}

#[cfg(test)]
#[path = "../tests/cases/compose_link.rs"]
mod tests;
