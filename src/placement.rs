//! Hub coordination for a new deployment, a copy, or an explicitly confirmed move.
//! Review receipts are bounded and non-secret. Configurations (including variables)
//! are re-read when confirmed, never sent back to the browser or written to a hub job.
use crate::language::{Msg, Text};
use crate::{
    deploy::{Config, Deployment, Method},
    fleet::Fleet,
    node::Node,
    now,
    template_update::Pin,
    trace::Trace,
    util::{digest, field, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[path = "migration.rs"]
mod migration;

#[derive(Default, Clone)]
pub struct Placements(
    Arc<Mutex<VecDeque<Plan>>>,
    Arc<Mutex<BTreeMap<String, ExternalReview>>>,
);

struct ExternalReview {
    ticket: Uuid,
    checked: std::time::Instant,
    stamp: String,
}

impl ExternalReview {
    fn allows(&self, stamp: &str, data: &Value) -> bool {
        data["confirm_external"] == true
            && data["external_ticket"] == json!(self.ticket)
            && self.checked.elapsed().as_secs() < 180
            && self.stamp == stamp
    }
}

const VERIFY_EXTERNAL: crate::language::Msg = crate::language::Msg("server.backup.external_proxy");

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Deploy,
    Copy,
    Move,
}

pub(crate) struct ApprovalSummary {
    pub details: Value,
    pub deadline: Option<i64>,
    pub instance: String,
    pub parallel_required: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    mode: Mode,
    targets: Vec<String>,
    config: Option<Config>,
    source: Option<String>,
    instance: Option<String>,
    #[serde(default)]
    data_ready: bool,
}

#[derive(Serialize, Clone)]
struct Step {
    node: String,
    name: String,
    request_id: String,
    state: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    presentation: Option<Text>,
    changes: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    template_pins: Vec<Pin>,
    #[serde(skip)]
    review: Value,
    #[serde(skip)]
    builds: Option<String>,
    #[serde(skip)]
    preview: Option<String>,
    #[serde(skip)]
    receipt: Option<String>,
    #[serde(skip)]
    release: String,
}

impl Step {
    fn explain(&mut self, message: impl Into<Text>) {
        let text = message.into();
        self.message = text.english();
        self.presentation = Some(text);
    }
}

#[derive(Serialize, Clone)]
struct Plan {
    id: String,
    instance: String,
    mode: Mode,
    method: Method,
    source: Option<String>,
    #[serde(skip)]
    source_running: bool,
    created: i64,
    targets: Vec<Step>,
    state: &'static str,
    variables: usize,
    publish: u16,
    ports: Vec<crate::deploy::ContainerPort>,
    domains: Vec<String>,
    health: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    revision: String,
    #[serde(skip)]
    fingerprint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    migration: Option<migration::Details>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    parallel_required: bool,
}

pub(crate) fn reviewed_builds(preview: &Value) -> Result<Option<String>> {
    if preview["build_review"].is_null() {
        return Ok(None);
    }
    let hash = text(preview, "build_review")?;
    ensure!(
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        crate::language::Msg("server.backup.agent_build")
    );
    Ok(Some(hash.into()))
}

// Never persist an arbitrary agent reply in a placement or human approval.
// Only the selected service, image and immutable platform IDs are public.
pub(crate) fn reviewed_template_pins(
    preview: &Value,
    template: &str,
    tag: &str,
) -> Result<Vec<Pin>> {
    let invalid = Msg("server.automation.images");
    crate::template_tags::validate_tag(tag)?;
    let pins = preview["template_pins"]
        .as_array()
        .filter(|rows| (1..=32).contains(&rows.len()))
        .ok_or(invalid)?;
    let mut names = BTreeSet::new();
    let mut checked = Vec::new();
    for row in pins {
        let pin: Pin = serde_json::from_value(row.clone()).map_err(|e| invalid.because(e))?;
        ensure!(
            names.insert(crate::util::ident(&pin.service)?.to_owned())
                && image_reference(&pin.reference)
                && crate::versions::image_id(&pin.manifest)
                && crate::versions::image_id(&pin.config)
                && (!crate::template_tags::coupled(template, &pin.service)
                    || pin.reference.ends_with(&format!(":{tag}"))),
            invalid
        );
        checked.push(pin);
    }
    ensure!(
        crate::template_tags::group(template)
            .iter()
            .all(|service| names.contains(*service)),
        invalid
    );
    Ok(checked)
}

fn image_reference(reference: &str) -> bool {
    crate::deploy::image(reference)
        && reference
            .split_once('@')
            .is_none_or(|(_, digest)| crate::versions::image_id(digest))
}

pub(crate) fn pin_summary(pins: &[Pin]) -> String {
    pins.iter()
        .map(|p| {
            format!(
                "{} · {} · {} · {}",
                p.service, p.reference, p.manifest, p.config
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// Approval summaries and group plans use only checked image fields from the
// service comparison. Never retain the whole model, credentials or variables.
pub(crate) fn template_images(plan: &Value) -> Result<(String, String)> {
    let invalid = Msg("server.automation.images");
    let template = text(plan, "template")?;
    let rows = plan["services"]
        .as_array()
        .filter(|rows| (1..=32).contains(&rows.len()))
        .ok_or(invalid)?;
    let mut names = BTreeSet::new();
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut replaces_image = false;
    for row in rows {
        let name = crate::util::ident(text(row, "service")?)?;
        let from = field(row, "from");
        let to = text(row, "to")?;
        let old = field(row, "current_digest");
        let next = text(row, "next_digest")?;
        replaces_image |= old != next;
        ensure!(
            names.insert(name) && image_reference(to) && crate::versions::image_id(next),
            invalid
        );
        if let Some(tag) = plan["proposed_tag"].as_str() {
            ensure!(row["change"] != "added", invalid);
            if crate::template_tags::coupled(template, name) {
                ensure!(to.ends_with(&format!(":{tag}")), invalid);
            } else {
                ensure!(from == to && old == next, invalid);
            }
        }
        if row["change"] != "added" {
            ensure!(
                image_reference(from)
                    && crate::versions::image_id(old)
                    && crate::template_update::repository(from)
                        == crate::template_update::repository(to),
                invalid
            );
            before.push(format!("{name} · {from} · {old}"));
        }
        let mut line = format!("{name} · {to} · {next}");
        let manifest = field(row, "manifest");
        if !manifest.is_empty() && manifest != next {
            ensure!(crate::versions::image_id(manifest), invalid);
            line.push_str(&format!(" · {manifest}"));
        }
        after.push(line);
    }
    ensure!(
        crate::template_tags::group(template)
            .iter()
            .all(|service| names.contains(*service)),
        invalid
    );
    if plan["selection_only"] == true {
        ensure!(
            plan["proposed_tag"].is_string()
                && !replaces_image
                && plan["changed"] == true
                && plan["major"] == false
                && plan["unknown_version"] == false,
            invalid
        );
    } else if plan["proposed_tag"].is_string() {
        ensure!(plan["changed"] == replaces_image, invalid);
    }
    Ok((before.join("\n"), after.join("\n")))
}

pub(crate) fn image_summary(
    labels: &mut crate::review_text::ReviewText,
    prefix: crate::runtime::deploy_review::labels::Line,
    summary: &str,
) -> String {
    let key = crate::runtime::deploy_review::labels::Line::from(Msg("server.launch.images"));
    let mut metadata = json!({});
    key.save(&mut metadata, "name");
    labels.deployment(prefix, &key.source, summary, &metadata);
    key.source
}

pub(crate) fn identity(item: &Deployment) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(
        &item.config,
        &item.runtime.release,
        item.runtime.changed,
        item.runtime.running,
        &item.runtime.revision,
    ))?))
}

async fn command(node: &Node, fleet: &Fleet, server: &str, op: &str, data: Value) -> Result<Value> {
    guarded_command(node, fleet, server, op, data, MoveGuard::None).await
}

async fn guarded_command(
    node: &Node,
    fleet: &Fleet,
    server: &str,
    op: &str,
    mut data: Value,
    guard: MoveGuard,
) -> Result<Value> {
    if data["request_id"].is_null() {
        data["request_id"] = json!(Uuid::new_v4().to_string());
    }
    if server == "local" {
        node.call(op, data).await
    } else {
        fleet.call_guarded(server, op, &data, guard).await
    }
}

fn validate_placement(cfg: &Config) -> Result<()> {
    cfg.validate()?;
    ensure!(cfg.dns.is_none(), crate::language::Msg("server.backup.dns"));
    ensure!(
        cfg.template != "headscale",
        crate::language::Msg("server.backup.headscale")
    );
    Ok(())
}

const UNCERTAIN_SOURCE: crate::language::Msg =
    crate::language::Msg("server.backup.uncertain_source");

pub(crate) async fn checked_source(node: &Node, id: &str) -> Result<Deployment> {
    let item = node.deployment(id).await?;
    ensure!(
        !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
        UNCERTAIN_SOURCE
    );
    if item.config.port == 0 {
        let _slot = node.write_slot().await?;
        let verified = node
            .broker
            .run(crate::broker::Task::CheckWorkerSource {
                id: id.into(),
                identity: identity(&item)?,
            })
            .await?;
        ensure!(verified == true, UNCERTAIN_SOURCE);
    }
    Ok(item)
}

async fn config_for(
    node: &Node,
    fleet: &Fleet,
    source: Option<&str>,
    id: Option<&str>,
    draft: Option<Config>,
) -> Result<(Config, String, String, bool)> {
    if let Some(server) = source {
        ensure!(
            draft.is_none(),
            crate::language::Msg("server.backup.from_source")
        );
        let instance = id.ok_or(crate::language::Msg("server.backup.select_source"))?;
        let item = if server == "local" {
            checked_source(node, instance).await?
        } else {
            fleet.transfer_source(server, instance).await?
        };
        // A legacy agent may have sent a pending manifest without checking it.
        ensure!(
            !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
            UNCERTAIN_SOURCE
        );
        let mark = identity(&item)?;
        let mut cfg = item.config;
        cfg.automatic = false;
        validate_placement(&cfg)?;
        // An older Immich installation can have the same version but
        // a different database mount. Check before sending any settings.
        ensure!(
            cfg.template != "immich" || !cfg.template_hash.is_empty(),
            Msg("server.backup.template")
        );
        ensure!(
            cfg.id() == instance,
            crate::language::Msg("server.backup.source_new")
        );
        Ok((cfg, mark, item.runtime.revision, item.runtime.running))
    } else {
        let mut cfg = draft.ok_or(crate::language::Msg("server.backup.project_settings"))?;
        cfg.automatic = false;
        validate_placement(&cfg)?;
        let mark = digest(serde_json::to_vec(&cfg)?);
        Ok((cfg, mark, String::new(), false))
    }
}

fn server_name(nodes: &Value, id: &str) -> Result<String> {
    let s = nodes
        .as_array()
        .and_then(|list| list.iter().find(|n| n["id"] == id))
        .ok_or(crate::language::Msg("server.backup.not_connected"))?;
    let name = s["name"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| field(&s["snapshot"]["host"], "name"));
    ensure!(
        s["online"] == true,
        crate::language::Text {
            key: "server.checks.offline",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    ensure!(
        s["control"] == true,
        crate::language::Text {
            key: "server.checks.observe",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    ensure!(
        semver::Version::parse(field(s, "version"))
            .is_ok_and(|v| v >= semver::Version::new(0, 2, 0)),
        crate::language::Text {
            key: "server.checks.upgrade",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    Ok(name.to_owned())
}

fn display_error(e: &anyhow::Error, cfg: &Config) -> String {
    let mut msg = e.to_string();
    for value in cfg.env.values().filter(|s| !s.is_empty()) {
        msg = msg.replace(value, "•••");
    }
    msg.chars().take(360).collect()
}

fn confirmed_release(out: &Value, id: &str, revision: &str) -> Result<String> {
    ensure!(
        out["id"] == id
            && out["runtime"]["running"] == true
            && out["runtime"]["publication_pending"] != true
            && out["runtime"]["unknown"] != true
            && field(&out["runtime"], "recovery").is_empty(),
        crate::language::Msg("server.backup.server_launch")
    );
    ensure!(
        revision.is_empty() || out["runtime"]["revision"] == revision,
        crate::language::Msg("server.backup.server_git")
    );
    let release = text(&out["runtime"], "release")?;
    ensure!(
        release.len() == 32 && release.bytes().all(|b| b.is_ascii_hexdigit()),
        crate::language::Msg("server.backup.release")
    );
    Ok(release.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveGuard {
    None,
    Publication,
    Images,
    Systemd,
}

const CHECK_SYSTEMD: crate::language::Msg = crate::language::Msg("server.backup.check_systemd");
const CHECK_BINDINGS: crate::language::Msg = crate::language::Msg("server.backup.check_bindings");

impl MoveGuard {
    fn for_target(method: Method) -> Self {
        if method != Method::Systemd {
            // Even a worker with no declared mappings must prove the
            // absence of extra host ports before the source is stopped.
            Self::Images
        } else {
            Self::Systemd
        }
    }

    pub(crate) fn check(self, version: &str, protocol: u32) -> Result<()> {
        match self {
            Self::Systemd => ensure!(
                protocol >= 2 && Fleet::at_least(version, (0, 18, 0)),
                CHECK_SYSTEMD
            ),
            Self::Images => {
                let required = semver::Version::parse("0.18.0-rc.2")?;
                ensure!(
                    protocol >= 1
                        && semver::Version::parse(version)
                            .is_ok_and(|v| v.cmp_precedence(&required).is_ge()),
                    CHECK_BINDINGS
                )
            }
            Self::Publication => ensure!(
                Fleet::at_least(version, (0, 18, 0)),
                crate::language::Msg("server.backup.target_agent")
            ),
            Self::None => {}
        }
        Ok(())
    }
}

impl Plan {
    fn confirm(&self, op: &str, data: &Value) -> Result<()> {
        ensure!(
            self.migration.is_none(),
            crate::language::Msg("server.backup.own_plan")
        );
        match op {
            "placement-start" => ensure!(
                self.state != "review"
                    || !self.parallel_required
                    || data["confirm_parallel"] == true,
                crate::language::Msg("server.backup.worker_launch")
            ),
            "placement-stop" => ensure!(
                data["confirm_stop"] == true,
                crate::language::Msg("server.backup.confirm_stop")
            ),
            _ => bail!(crate::language::Msg("server.account.operation")),
        }
        Ok(())
    }

    async fn verify_destination(
        &self,
        node: &Node,
        fleet: &Fleet,
        step: &Step,
        release: &str,
    ) -> Result<Option<(String, Vec<String>)>> {
        let public =
            !self.domains.is_empty() || self.publish != 0 || self.ports.iter().any(|p| p.public);
        let guard = if self.mode == Mode::Move {
            MoveGuard::for_target(self.method)
        } else if public {
            MoveGuard::Publication
        } else {
            MoveGuard::None
        };
        let current = guard != MoveGuard::None
            || step.node == "local"
            || fleet
                .connected_version(&step.node)
                .await
                .is_some_and(|v| (v.major, v.minor) >= (0, 18));
        let needs_image_proof =
            guard == MoveGuard::Images || !public && self.method != Method::Systemd;
        ensure!(current || !needs_image_proof, CHECK_BINDINGS);
        let mut query = json!({"id":self.instance,"release":release});
        if current {
            query["expected_publication"] = json!([self.domains, self.publish, self.ports]);
            if !self.domains.is_empty() || needs_image_proof || guard == MoveGuard::Systemd {
                query["review_external"] = json!(true);
            }
        }
        let verified =
            guarded_command(node, fleet, &step.node, "verify-instance", query, guard).await?;
        if guard == MoveGuard::Systemd {
            // A new agent may still be connected to an older local executor.
            ensure!(
                verified["verified"] == true && verified["systemd_verified"] == true,
                CHECK_SYSTEMD
            );
        } else if needs_image_proof {
            // Previous agents only confirmed the process name for private
            // workers. Never stop the source on such an acknowledgement.
            ensure!(
                verified["verified"] == true
                    && verified["images_verified"] == true
                    && (guard != MoveGuard::Images || verified["bindings_verified"] == true),
                CHECK_BINDINGS
            );
        } else if self.domains.is_empty() {
            ensure!(
                verified == true,
                crate::language::Msg("server.backup.ready")
            );
        }
        if self.domains.is_empty() {
            return Ok(None);
        }
        let proof = field(&verified, "publication");
        ensure!(
            verified["verified"] == true
                && proof.len() == 64
                && proof.bytes().all(|v| v.is_ascii_hexdigit()),
            crate::language::Msg("server.backup.publication_kind")
        );
        let external: Vec<String> = serde_json::from_value(verified["external"].clone())
            .map_err(|e| crate::language::Msg("server.backup.routes").because(e))?;
        ensure!(
            external.iter().all(|name| self.domains.contains(name))
                && external.iter().collect::<BTreeSet<_>>().len() == external.len(),
            crate::language::Msg("server.backup.external")
        );
        let stamp = digest(serde_json::to_vec(&(
            &self.id,
            &self.instance,
            &step.node,
            release,
            proof,
            &external,
        ))?);
        Ok((!external.is_empty()).then_some((stamp, external)))
    }

    fn summarize(&mut self) {
        self.state = if self.targets.iter().any(|t| t.state == "running") {
            "running"
        } else if self.targets.iter().any(|t| t.state == "unknown") {
            "unknown"
        } else if self.targets.iter().all(|t| t.state == "done") {
            "done"
        } else if self.targets.iter().all(|t| t.state == "failed") {
            "failed"
        } else {
            "partial"
        }
    }

    async fn confirm_target(
        &self,
        node: &Node,
        fleet: &Fleet,
        step: &Step,
    ) -> Result<Option<String>> {
        ensure!(
            fleet
                .connected_version(&step.node)
                .await
                .is_some_and(|v| (v.major, v.minor) >= (0, 17)),
            crate::language::Msg("server.backup.reconcile_version")
        );
        let fingerprint = step
            .receipt
            .as_ref()
            .ok_or(crate::language::Msg("server.backup.fingerprint"))?;
        let answer = fleet.care_receipt(&step.node,&json!({
            "action":"placement-deploy",
            "payload":{"request_id":step.request_id,"id":self.instance,"fingerprint":fingerprint}
        })).await?;
        if answer["state"] == "not_started" {
            return Ok(None);
        }
        ensure!(
            answer["state"] == "done",
            crate::language::Msg("server.backup.agent_result")
        );
        let release = confirmed_release(&answer["result"], &self.instance, &self.revision)?;
        self.verify_destination(node, fleet, step, &release).await?;
        Ok(Some(release))
    }
}

impl Placements {
    // Lost acknowledgements may only trigger reads. A matching instance name
    // alone is insufficient: use the agent's exact request ID and fingerprint,
    // the release it returned, then the live process and its health check.
    async fn reconcile(&self, node: &Node, fleet: &Fleet, plan: &Plan) -> Result<Value> {
        let mut checks = Vec::new();
        for (index, step) in plan.targets.iter().enumerate() {
            if step.state == "unknown" && step.receipt.is_some() {
                checks.push(async move {
                    let result = tokio::time::timeout(
                        std::time::Duration::from_secs(12),
                        plan.confirm_target(node, fleet, step),
                    )
                    .await;
                    (index, result)
                });
            }
        }
        if checks.is_empty() {
            return Ok(serde_json::to_value(plan)?);
        }
        let answers = futures_util::future::join_all(checks).await;
        let mut list = self.0.lock().unwrap();
        let saved = list
            .iter_mut()
            .find(|p| p.id == plan.id)
            .ok_or(crate::language::Msg("server.backup.plan"))?;
        for (index, answer) in answers {
            let Ok(Ok(release)) = answer else { continue };
            let target = &mut saved.targets[index];
            if target.state != "unknown" || target.request_id != plan.targets[index].request_id {
                continue;
            }
            if let Some(release) = release {
                target.release = release;
                target.state = "done";
                target.explain(Msg("server.placement.applied"));
            } else {
                target.state = "failed";
                target.explain(Msg("server.placement.refused"));
            }
            target.receipt = None;
            saved.summarize();
        }
        Ok(serde_json::to_value(saved)?)
    }

    async fn review(&self, node: &Node, fleet: &Fleet, input: Review) -> Result<Value> {
        ensure!(
            (1..=16).contains(&input.targets.len()),
            crate::language::Msg("server.backup.server_count")
        );
        ensure!(
            input.targets.iter().collect::<BTreeSet<_>>().len() == input.targets.len(),
            crate::language::Msg("server.backup.duplicate")
        );
        if input.mode == Mode::Deploy {
            ensure!(
                input.source.is_none() && input.instance.is_none(),
                crate::language::Msg("server.backup.launch_source")
            );
        } else {
            ensure!(
                input.data_ready,
                crate::language::Msg("server.backup.ready_data")
            );
            ensure!(
                input.mode != Mode::Move || input.targets.len() == 1,
                crate::language::Msg("server.backup.single")
            );
            let source = input
                .source
                .as_ref()
                .ok_or(crate::language::Msg("server.backup.source_node"))?;
            ensure!(
                !input.targets.contains(source),
                crate::language::Msg("server.backup.different_node")
            );
        }
        let nodes = fleet.nodes(node).await?;
        if let Some(src) = &input.source {
            server_name(&nodes, src)?;
        }
        let mut steps = Vec::new();
        // Validate every grant before sending anything to any destination.
        for id in input.targets {
            let name = server_name(&nodes, &id)?;
            steps.push(Step {
                node: id,
                name,
                request_id: Uuid::new_v4().to_string(),
                state: "ready",
                message: String::new(),
                presentation: None,
                changes: 0,
                template_pins: Vec::new(),
                review: Value::Null,
                builds: None,
                preview: None,
                receipt: None,
                release: String::new(),
            });
        }
        let (config, fingerprint, mut revision, running) = config_for(
            node,
            fleet,
            input.source.as_deref(),
            input.instance.as_deref(),
            input.config,
        )
        .await?;
        let guard = if input.mode == Mode::Move {
            let guard = MoveGuard::for_target(config.method);
            fleet.check_move_destination(&steps[0].node, guard).await?;
            guard
        } else {
            MoveGuard::None
        };
        let mut failures = Vec::new();
        let mut ready = Vec::new();
        for step in &mut steps {
            let review = guarded_command(
                node,
                fleet,
                &step.node,
                "preview",
                json!({"config":config,"placement":true}),
                guard,
            )
            .await;
            let review = match review {
                Ok(review) => review,
                Err(e) => {
                    failures.push(format!("{} · {}", step.name, display_error(&e, &config)));
                    continue;
                }
            };
            ensure!(
                guard != MoveGuard::Systemd || review["systemd_verification"] == true,
                CHECK_SYSTEMD
            );
            ensure!(
                review["choose_service"] != true,
                crate::language::Text {
                    key: "server.checks.primary",
                    args: serde_json::json!({"node": step.name.to_string()})
                }
            );
            ensure!(
                !review["missing"].as_array().is_some_and(|v| !v.is_empty()),
                crate::language::Text {
                    key: "server.checks.required",
                    args: serde_json::json!({"node": step.name.to_string()})
                }
            );
            if config.method == Method::Compose {
                let hash = text(&review, "hash")?;
                ensure!(
                    hash.len() == 64,
                    crate::language::Text {
                        key: "server.checks.invalid_compose",
                        args: serde_json::json!({"node": step.name.to_string()})
                    }
                );
                step.preview = Some(hash.into());
                // A settings-only copy still has to deploy the reviewed
                // recipe. An older executor can use a different built-in
                // with the same version but a different database mount.
                if input.source.is_some()
                    && !config.template.is_empty()
                    && !config.template_hash.is_empty()
                {
                    let revision = if config.image_tag.is_some() {
                        field(&review, "template_hash")
                    } else {
                        hash
                    };
                    ensure!(
                        revision == config.template_hash,
                        Msg("server.backup.template")
                    );
                }
                if let Some(tag) = &config.image_tag {
                    step.template_pins = reviewed_template_pins(&review, &config.template, tag)?;
                }
            }
            if !config.repo.is_empty() {
                let sha = field(&review, "revision");
                // Older agents can still honor a revision supplied by a
                // transfer source. A new group needs at least one pinned SHA.
                if !sha.is_empty() {
                    ensure!(
                        matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                        crate::language::Text {
                            key: "server.checks.revision",
                            args: serde_json::json!({"node": step.name.to_string()})
                        }
                    );
                    ensure!(
                        revision.is_empty() || revision == sha,
                        crate::language::Text {
                            key: "server.checks.moved",
                            args: serde_json::json!({"node": step.name.to_string()})
                        }
                    );
                    revision = sha.to_owned();
                }
            }
            step.changes = review["changes"].as_array().map_or(0, Vec::len);
            // The public fields remain part of the approval. Display labels
            // are carried beside them, outside the placement fingerprint.
            step.review =
                json!({"summary":review["deployment_review"],"labels":review["deployment_labels"]});
            step.builds = reviewed_builds(&review)?;
            ready.push(step.name.as_str());
        }
        if !failures.is_empty() {
            let failures = failures.join(" / ");
            if ready.is_empty() {
                anyhow::bail!(Text {
                    key: "server.placement.failed",
                    args: json!({"failures":failures})
                })
            }
            anyhow::bail!(Text {
                key: "server.placement.partial",
                args: json!({"ready":ready.join(", "),"failures":failures})
            });
        }
        ensure!(
            config.repo.is_empty() || !revision.is_empty(),
            crate::language::Msg("server.backup.git_unverified")
        );
        let parallel_required = config.port == 0 && (running || steps.len() > 1);
        let plan = Plan {
            id: Uuid::new_v4().to_string(),
            instance: config.id(),
            source: input.source,
            source_running: running,
            mode: input.mode,
            method: config.method,
            created: now(),
            targets: steps,
            state: "review",
            variables: config.env.len(),
            publish: config.publish,
            ports: config.ports,
            domains: config.domains,
            health: config.health,
            revision,
            fingerprint,
            migration: None,
            parallel_required,
        };
        self.remember(plan)
    }

    fn remember(&self, plan: Plan) -> Result<Value> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.backup.plans")))?;
        state.retain(|p| p.state != "review" || p.created + 600 > now());
        if state.len() >= 64 {
            let i = state
                .iter()
                .rposition(|p| !matches!(p.state, "running" | "stopping"))
                .ok_or(crate::language::Msg("server.backup.wait"))?;
            state.remove(i);
        }
        let response = serde_json::to_value(&plan)?;
        state.push_front(plan);
        Ok(response)
    }

    fn get(&self, id: &str) -> Result<Plan> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| crate::language::Msg("server.backup.check_instances").into())
    }

    /// Only the reviewed plan determines where the instance runs. A delegated
    /// request cannot describe a different source or hide a parallel launch.
    pub(crate) fn approval_summary(
        &self,
        nodes: &Value,
        op: &str,
        data: &Value,
        labels: &mut crate::review_text::ReviewText,
    ) -> Result<ApprovalSummary> {
        let plan = self.get(text(data, "id")?)?;
        plan.confirm(op, data)?;
        let stop = op == "placement-stop";
        let expires = plan.created + 600;
        if stop {
            ensure!(
                plan.mode == Mode::Move && plan.state == "done" && plan.targets.len() == 1,
                crate::language::Msg("server.backup.wait_success")
            );
        } else {
            ensure!(
                plan.state == "review" && expires > now(),
                crate::language::Msg("server.backup.placement_plan")
            );
        }
        let label = |id: &str| -> Result<String> {
            let name = server_name(nodes, id)?;
            Ok(if name.is_empty() || name == id {
                id.to_owned()
            } else {
                format!("{name} ({id})")
            })
        };
        let targets = plan
            .targets
            .iter()
            .map(|step| label(&step.node))
            .collect::<Result<Vec<_>>>()?;
        labels.set(
            "Сценарий",
            Msg(match plan.mode {
                Mode::Deploy => "server.placement.deploy",
                Mode::Copy => "server.placement.copy",
                Mode::Move if stop => "server.placement.stop",
                Mode::Move => "server.placement.move",
            }),
        );
        let mut details = json!({
            "Инстанс":plan.instance,
            "Серверы назначения":targets.join(", "),
            "Сценарий":match plan.mode {
                Mode::Deploy => "Новый запуск",
                Mode::Copy => "Копирование настроек",
                Mode::Move if stop => "Остановка источника после переноса",
                Mode::Move => "Перенос без остановки источника",
            }
        });
        if let Some(source) = &plan.source {
            labels.set(
                "Источник при проверке",
                Msg(if plan.source_running {
                    "server.placement.running"
                } else {
                    "server.placement.stopped"
                }),
            );
            details["Исходный сервер"] = json!(label(source)?);
            details["Источник при проверке"] = json!(if plan.source_running {
                "Работает"
            } else {
                "Остановлен"
            });
        }
        if stop {
            labels.set(
                "Последствия",
                Msg(if plan.source_running {
                    "server.placement.stop_after"
                } else {
                    "server.placement.remain_stopped"
                }),
            );
            details["Релиз назначения"] = json!(plan.targets[0].release);
            details["Последствия"] = json!(if plan.source_running {
                "После проверки назначения остановится только исходный инстанс. Копия продолжит работать, данные на источнике сохранятся."
            } else {
                "Исходный инстанс останется остановленным. Копия продолжит работать, данные на источнике сохранятся."
            });
            return Ok(ApprovalSummary {
                details,
                deadline: None,
                instance: plan.instance,
                parallel_required: false,
            });
        }
        labels.set(
            "Последствия",
            Msg(if plan.source_running && plan.mode == Mode::Move {
                "server.placement.source_running"
            } else if plan.source_running {
                "server.placement.copied"
            } else if plan.source.is_some() {
                "server.placement.kept"
            } else {
                "server.placement.servers"
            }),
        );
        details["Последствия"] = json!(if plan.source_running && plan.mode == Mode::Move {
            "Исходный инстанс продолжит работать. Его остановку нужно подтвердить отдельно."
        } else if plan.source_running {
            "После запуска копии исходный инстанс продолжит работать."
        } else if plan.source.is_some() {
            "Инстанс запустится на серверах назначения. Исходный инстанс останется остановленным."
        } else {
            "Инстанс запустится на каждом из выбранных серверов."
        });
        if plan.parallel_required {
            labels.set("Параллельный запуск", Msg("server.placement.parallel"));
            details["Параллельный запуск"] =
                json!("Несколько фоновых процессов могут дважды обработать одну и ту же задачу.");
        }
        if !plan.revision.is_empty() {
            details["Коммит"] = json!(plan.revision);
        }
        for (index, target) in plan.targets.iter().enumerate() {
            let prefix = format!("{} · {}", index + 1, targets[index]);
            let fields = target.review["summary"]
                .as_object()
                .filter(|r| !r.is_empty())
                .ok_or(crate::language::Msg("server.backup.placement_update"))?;
            for (name, value) in fields {
                ensure!(
                    value.is_string() && name.len() <= 256,
                    crate::language::Msg("server.backup.description")
                );
                details[format!("{prefix} · {name}")] = value.clone();
                labels.deployment(
                    prefix.as_str().into(),
                    name,
                    value.as_str().unwrap_or_default(),
                    &target.review["labels"][name],
                );
            }
            if !target.template_pins.is_empty() {
                let pins = pin_summary(&target.template_pins);
                let name = image_summary(labels, prefix.as_str().into(), &pins);
                details[format!("{prefix} · {name}")] = json!(pins);
            }
        }
        ensure!(
            serde_json::to_vec(&details)?.len() <= 128 * 1024,
            crate::language::Msg("server.backup.split")
        );
        Ok(ApprovalSummary {
            details,
            deadline: Some(expires),
            instance: plan.instance,
            parallel_required: plan.parallel_required,
        })
    }

    async fn start(
        &self,
        node: &Node,
        fleet: &Fleet,
        mut plan: Plan,
        draft: Option<Config>,
    ) -> Result<Value> {
        if plan.state != "review" {
            return self.reconcile(node, fleet, &plan).await;
        }
        ensure!(
            plan.created + 600 > now(),
            crate::language::Msg("server.backup.stale")
        );
        let nodes = fleet.nodes(node).await?;
        let guard = if plan.mode == Mode::Move {
            MoveGuard::for_target(plan.method)
        } else {
            MoveGuard::None
        };
        for dest in &plan.targets {
            server_name(&nodes, &dest.node)?;
            // Validate every target before starting any deployment. The
            // dispatch below also checks the actual link after a reconnect.
            if !dest.template_pins.is_empty() {
                ensure!(
                    nodes.as_array().is_some_and(|entries| entries
                        .iter()
                        .any(|entry| entry["id"] == dest.node
                            && entry["template_image_tags"] == true)),
                    crate::fleet::IMAGE_TAG_UPGRADE
                );
            }
            fleet.check_move_destination(&dest.node, guard).await?;
        }
        if let Some(src) = &plan.source {
            server_name(&nodes, src)?;
        }
        let (cfg, signature, _, _) = config_for(
            node,
            fleet,
            plan.source.as_deref(),
            Some(&plan.instance),
            draft,
        )
        .await?;
        ensure!(
            plan.fingerprint == signature,
            crate::language::Msg("server.backup.settings_changed")
        );
        {
            let mut list = self.0.lock().unwrap();
            let saved = list
                .iter_mut()
                .find(|p| p.id == plan.id)
                .ok_or(crate::language::Msg("server.backup.check_servers"))?;
            if saved.state != "review" {
                return Ok(serde_json::to_value(saved)?);
            }
            plan.state = "running";
            for t in &mut plan.targets {
                t.state = "running";
            }
            *saved = plan.clone();
        }
        // Independent node jobs survive a closed editor. A failure on one node
        // does not undo a successful deployment or re-submit another job.
        let config = Arc::new(cfg);
        for (index, target) in plan.targets.iter().cloned().enumerate() {
            let (store, node, fleet, job) =
                (self.clone(), node.clone(), fleet.clone(), plan.id.clone());
            let revision = plan.revision.clone();
            let cfg = config.clone();
            tokio::spawn(Trace::current().scope(async move {
                let mut data = json!({
                    "request_id": target.request_id,
                    "config": cfg.as_ref(),
                    "preview": target.preview,
                    "placement_revision": revision,
                });
                if let Some(builds) = target.builds {
                    data["reviewed_builds"] = json!(builds);
                }
                let mut receipt = None;
                let result = async {
                    let fingerprint = Node::operation_hash("deploy", &data)?;
                    let answer =
                        guarded_command(&node, &fleet, &target.node, "deploy", data, guard).await;
                    if answer
                        .as_ref()
                        .is_err_and(|e| e.is::<crate::broker::MissingMutationReply>())
                    {
                        receipt = Some(fingerprint);
                    }
                    confirmed_release(&answer?, &cfg.id(), &revision)
                }
                .await;
                let mut list = store.0.lock().unwrap();
                if let Some(saved) = list.iter_mut().find(|p| p.id == job) {
                    let step = &mut saved.targets[index];
                    match result {
                        Ok(release) => {
                            step.state = "done";
                            step.release = release;
                            step.explain(Msg("server.placement.checked"));
                        }
                        Err(error) => {
                            step.state = if receipt.is_some() {
                                "unknown"
                            } else {
                                "failed"
                            };
                            step.receipt = receipt;
                            // Preserve the existing environment-value filter and size
                            // limit. Never transport raw arguments from a failed launch.
                            let safe = display_error(&error, &cfg);
                            if let Some(text) = crate::problem::presentation(&error)
                                && Msg::known(text.key).is_some()
                                && text.english() == safe
                            {
                                step.explain(text);
                            } else {
                                step.message = safe;
                                step.presentation = None;
                            }
                        }
                    }
                    saved.summarize();
                }
            }));
        }
        Ok(serde_json::to_value(plan)?)
    }

    /// Do not queue an ordinary approval for a step that actually requires
    /// a human to check an independently managed proxy. Do not return hosts.
    pub(crate) async fn delegated_stop(&self, node: &Node, fleet: &Fleet, id: &str) -> Result<()> {
        if let Ok(plan) = self.get(id)
            && plan.mode == Mode::Move
            && plan.state == "done"
            && plan.migration.is_none()
            && !plan.domains.is_empty()
            && let [target] = plan.targets.as_slice()
        {
            ensure!(
                plan.verify_destination(node, fleet, target, &target.release)
                    .await?
                    .is_none(),
                VERIFY_EXTERNAL
            );
        }
        Ok(())
    }

    async fn stop(
        &self,
        node: &Node,
        fleet: &Fleet,
        plan: Plan,
        data: &Value,
        review: bool,
    ) -> Result<Value> {
        ensure!(
            plan.mode == Mode::Move && plan.state == "done" && plan.targets.len() == 1,
            crate::language::Msg("server.backup.wait_success")
        );
        let src = plan
            .source
            .as_deref()
            .ok_or(crate::language::Msg("server.backup.source_missing"))?;
        let dst = &plan.targets[0];
        let nodes = fleet.nodes(node).await?;
        server_name(&nodes, src)?;
        server_name(&nodes, &dst.node)?;
        // Re-check the actual processes, optional HTTP health check and the exact
        // new release, not a stale snapshot. The source also checks its identity
        // inside its job lock before stopping.
        let external = plan
            .verify_destination(node, fleet, dst, &dst.release)
            .await?;
        if review {
            let mut view = serde_json::to_value(&plan)?;
            let mut checks = self.1.lock().unwrap();
            checks.retain(|_, check| check.checked.elapsed().as_secs() < 180);
            checks.remove(&plan.id);
            view["stop_check"] = if let Some((stamp, domains)) = external {
                ensure!(
                    checks.len() < 64,
                    crate::language::Msg("server.backup.too_many")
                );
                let ticket = Uuid::new_v4();
                checks.insert(
                    plan.id.clone(),
                    ExternalReview {
                        ticket,
                        checked: std::time::Instant::now(),
                        stamp,
                    },
                );
                json!({"external":domains,"ticket":ticket,"expires":now()+180})
            } else {
                json!({"external":[]})
            };
            return Ok(view);
        }
        {
            let mut list = self.0.lock().unwrap();
            let saved = list
                .iter_mut()
                .find(|p| p.id == plan.id)
                .ok_or(crate::language::Msg("server.backup.plan"))?;
            ensure!(
                saved.state == "done",
                crate::language::Msg("server.backup.instance_status")
            );
            let mut checks = self.1.lock().unwrap();
            if let Some((stamp, _)) = external {
                let checked = checks.get(&plan.id).ok_or(VERIFY_EXTERNAL)?;
                ensure!(checked.allows(&stamp, data), VERIFY_EXTERNAL);
            } else {
                ensure!(
                    data.get("external_ticket").is_none() && data.get("confirm_external").is_none(),
                    crate::language::Msg("server.backup.check_publication")
                );
            }
            checks.remove(&plan.id);
            saved.state = "stopping";
        }
        let src = src.to_owned();
        let (store, node, fleet) = (self.clone(), node.clone(), fleet.clone());
        tokio::spawn(Trace::current().scope(async move {
            let result = command(
                &node,
                &fleet,
                &src,
                "lifecycle",
                json!({"id":plan.instance,"action":"stop","expected_source":plan.fingerprint}),
            )
            .await;
            let mut list = store.0.lock().unwrap();
            let saved = list
                .iter_mut()
                .find(|p| p.id == plan.id)
                .ok_or(crate::language::Msg("server.backup.source_instance"))?;
            // The destination is still verified. Do not turn a lost
            // acknowledgement into a fresh offer to stop the source.
            saved.state = match &result {
                Ok(_) => "stopped",
                Err(e) if e.is::<crate::broker::MissingMutationReply>() => "unknown",
                Err(_) => "done",
            };
            result?;
            Ok::<_, anyhow::Error>(serde_json::to_value(saved)?)
        }))
        .await?
    }

    pub async fn call(&self, node: &Node, fleet: &Fleet, op: &str, data: Value) -> Result<Value> {
        let mut result = self.execute(node, fleet, op, data).await?;
        let plans = match &mut result {
            Value::Array(items) => items.as_mut_slice(),
            item => std::slice::from_mut(item),
        };
        for plan in plans {
            if let Some(targets) = plan.get_mut("targets").and_then(Value::as_array_mut) {
                for step in targets {
                    let Some(message) = step["message"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let text = Text::from_server(&step["presentation"])
                        .unwrap_or_else(|| Text::original(message));
                    step["message"] = json!(text.to_string());
                    step["presentation"] = json!(text);
                }
            }
        }
        Ok(result)
    }

    async fn execute(&self, node: &Node, fleet: &Fleet, op: &str, data: Value) -> Result<Value> {
        if op == "placement-review" {
            let mut data = data;
            if let Some(value) = data.as_object_mut().and_then(|v| v.remove("request_id")) {
                Uuid::parse_str(
                    value
                        .as_str()
                        .ok_or(crate::language::Msg("server.backup.preview_uuid"))?,
                )
                .map_err(|e| crate::language::Msg("server.backup.preview_uuid").because(e))?;
            }
            return self
                .review(
                    node,
                    fleet,
                    serde_json::from_value(data)
                        .map_err(|e| crate::language::Msg("server.backup.placement").because(e))?,
                )
                .await;
        }
        if op == "migration-review" {
            return self.migration_review(node, fleet, data).await;
        }
        if op == "placements" && data.get("id").is_none() {
            return self.history(node).await;
        }
        let id = text(&data, "id")?;
        if op == "placements"
            && let Ok(plan) = self.get(id)
            && plan.migration.is_none()
        {
            if data["review_stop"] == true {
                return self.stop(node, fleet, plan, &data, true).await;
            }
            return self.reconcile(node, fleet, &plan).await;
        }
        if matches!(op, "placements" | "migration-status") {
            let result = self.status(node, id).await?;
            if op == "migration-status" {
                migration::match_servers(&result, &data)?;
            }
            return Ok(result);
        }
        let plan = self.get(id)?;
        if op == "migration-start" {
            return self.migration_start(node, fleet, plan, data).await;
        }
        plan.confirm(op, &data)?;
        match op {
            "placement-start" => {
                let draft = serde_json::from_value(data["config"].clone()).map_err(|e| {
                    crate::language::Msg("server.backup.project_settings").because(e)
                })?;
                self.start(node, fleet, plan, draft).await
            }
            "placement-stop" => self.stop(node, fleet, plan, &data, false).await,
            _ => bail!(crate::language::Msg("server.account.operation")),
        }
    }
}

#[test]
fn external_check_cannot_be_extended_by_an_old_client_clock() {
    let mut review = ExternalReview {
        ticket: Uuid::new_v4(),
        checked: std::time::Instant::now(),
        stamp: "route".into(),
    };
    let data =
        json!({"confirm_external":true,"external_ticket":review.ticket,"expires":now()+86400});
    assert!(review.allows("route", &data));
    review.checked -= std::time::Duration::from_secs(181);
    assert!(!review.allows("route", &data));
}
