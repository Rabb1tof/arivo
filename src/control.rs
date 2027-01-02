//! All delegated calls use the same registry, grants and node dispatch as the
//! UI. A key is never converted into an installation owner's browser session.
use super::maintenance::automation;
use super::{
    Grant, HeaderMap, IntoResponse, Json, NodeOperation, Operation, OperationInput, Path, Response,
    Router, State, StatusCode, Web, error, get, json_result, panel_call, post, unauthorized,
};
use crate::{
    auth::members::Member,
    keys::Key,
    language::Msg,
    permission::{self, Mode, OPS, Op, Policy},
    trace::Trace,
    util::{field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::Mutex;
use uuid::Uuid;

#[path = "protocol.rs"]
mod protocol;
#[path = "control_queue.rs"]
mod queue;
pub(super) use queue::{ask_rule, cancel_trigger};
#[path = "node_route_access.rs"]
mod node_route_access;
pub(super) use node_route_access::{routes_owner, routes_read, routes_request};

#[derive(Clone, Default)]
pub(super) struct Control {
    gate: Arc<Mutex<HashMap<Uuid, queue::Pending>>>,
    active: queue::Active,
    administration: Arc<Mutex<()>>,
    boot: UuidSeed,
}

#[derive(Clone)]
struct UuidSeed(Uuid);
impl Default for UuidSeed {
    fn default() -> Self {
        Self(Uuid::new_v4())
    }
}

#[derive(Clone)]
struct Actor {
    id: Uuid,
    kind: &'static str,
    name: String,
    generation: u64,
    diagnostic: bool,
    policy: Policy,
    source: Option<Uuid>,
}
impl Actor {
    fn for_member(m: &Member, source: Option<Uuid>, policy: &Policy) -> Self {
        Self {
            id: m.id,
            kind: "user",
            name: m.name.clone(),
            generation: m.version,
            diagnostic: false,
            policy: policy.clone(),
            source,
        }
    }
}
impl From<Key> for Actor {
    fn from(k: Key) -> Self {
        Self {
            id: k.id,
            kind: "key",
            name: k.name,
            generation: k.version,
            diagnostic: k.diagnostic,
            policy: k.policy,
            source: None,
        }
    }
}
impl Actor {
    fn workflow_origin(&self) -> automation::Origin {
        automation::Origin::delegated(
            self.id,
            self.generation,
            self.kind == "key",
            self.name.clone(),
            self.source,
        )
    }
    async fn lookup(s: &Web, h: &HeaderMap) -> Option<Self> {
        let token = h
            .get("authorization")?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")?;
        let key = Key::authenticate(&s.node.db, token).await?;
        Trace::user(&key.name);
        crate::requests::identity(&format!("API · {}", key.name));
        Trace::method("API");
        Some(key.into())
    }
    async fn refresh(&self, s: &Web) -> Result<Self> {
        if self.kind == "trigger" {
            automation::check_proposal(s, self.id, self.generation).await?;
            return Ok(self.clone());
        }
        let current: Self = if self.kind == "key" {
            Key::active(&s.node.db, self.id).await?.into()
        } else {
            let member = s.auth.member(self.id).await?;
            Self::for_member(&member, self.source, member.assignment(self.source)?)
        };
        ensure!(
            current.generation == self.generation,
            Msg("server.grant.changed")
        );
        Ok(current)
    }
}

pub(super) fn machine_path(path: &str) -> bool {
    path.starts_with("/api/v1/control/") || matches!(path, "/api/v1/openapi.json" | "/api/v1/mcp")
}
pub(super) fn routes(router: Router<Web>) -> Router<Web> {
    router
        .route("/api/v1/openapi.json", get(protocol::spec))
        .route("/api/v1/mcp", post(protocol::mcp))
        .route("/api/v1/control/capabilities", get(capabilities))
        .route("/api/v1/control/operations/{id}", get(operation))
        .route("/api/v1/control/nodes/{node}/{action}", post(api_node))
        .route("/api/v1/control/panel/{action}", post(api_panel))
}

async fn capabilities(State(s): State<Web>, h: HeaderMap) -> Response {
    let Some(actor) = Actor::lookup(&s, &h).await else {
        return unauthorized();
    };
    json_result(available(&s, &actor).await)
}
async fn available(s: &Web, a: &Actor) -> Result<Value> {
    // Iterate only the actor's explicit targets, but keep the private
    // capability snapshot even when the actor cannot read host metrics.
    let nodes = s.fleet.nodes(&s.node).await?;
    let mut list = vec![];
    for t in &a.policy.targets {
        let resource = if t.instance.is_empty() {
            String::new()
        } else {
            format!("{}:{}", t.project, t.instance)
        };
        let current = nodes
            .as_array()
            .and_then(|v| v.iter().find(|r| r["id"] == t.node));
        let Some(node) = current else { continue };
        let allowed = OPS
            .iter()
            .filter_map(|op| {
                if !op.per_server() && t.node != "local" && op.name != "nodes" {
                    return None;
                }
                let mode = a.policy.mode_for(op, &t.node, &resource);
                if mode == Mode::Deny
                    || !agent_allows(node, op)
                    || !crate::local_policy::advertised(node, op)
                    || (a.diagnostic && !crate::keys::diagnostic_available(node, op))
                {
                    return None;
                }
                let mut value = json!({"operation":op.id(),"mode":mode});
                if op.name == "deploy" {
                    value["config_mode"] = json!("ask");
                    value["requires_checked_update"] = json!(true);
                }
                Some(value)
            })
            .collect::<Vec<_>>();
        list.push(
            json!({"target":t,"online":node["online"],"name":node["name"],"operations":allowed,
                "template_image_tags":node["template_image_tags"]==true}),
        );
    }
    Ok(
        json!({"version":env!("CARGO_PKG_VERSION"),"targets":list,"full_spec":a.policy.full_spec,"rules":a.policy.rules,"templates":a.policy.templates,"packages":a.policy.packages}),
    )
}

#[derive(Deserialize)]
struct OperationId {
    id: Uuid,
}
async fn operation(State(s): State<Web>, Path(path): Path<OperationId>, h: HeaderMap) -> Response {
    let Some(actor) = Actor::lookup(&s, &h).await else {
        return unauthorized();
    };
    json_result(queue::status(&s, &actor, path.id).await)
}
async fn api_node(
    State(s): State<Web>,
    Path(path): Path<NodeOperation>,
    h: HeaderMap,
    OperationInput(data): OperationInput,
) -> Response {
    api_call(s, h, "node", &path.node, &path.action, data).await
}
async fn api_panel(
    State(s): State<Web>,
    Path(path): Path<Operation>,
    h: HeaderMap,
    OperationInput(data): OperationInput,
) -> Response {
    api_call(s, h, "panel", "local", &path.action, data).await
}
async fn api_call(
    s: Web,
    h: HeaderMap,
    scope: &str,
    node: &str,
    name: &str,
    mut data: Value,
) -> Response {
    let Some(actor) = Actor::lookup(&s, &h).await else {
        return unauthorized();
    };
    if let Some(key) = h.get("idempotency-key") {
        let Ok(value) = key.to_str() else {
            return error(StatusCode::BAD_REQUEST, Msg("server.api.idempotency"));
        };
        if !data.is_object() || data.get("request_id").is_some_and(|v| v != value) {
            return error(StatusCode::BAD_REQUEST, Msg("server.api.request_ids"));
        }
        data["request_id"] = json!(value);
    }
    respond(invoke(&s, &actor, scope, node, name, data).await)
}

pub(super) async fn member_call(
    s: &Web,
    m: Member,
    scope: &str,
    node: &str,
    action: &str,
    data: Value,
) -> Response {
    let actors = m
        .assignments()
        .map(|(id, p)| Actor::for_member(&m, id, p))
        .collect::<Vec<_>>();
    respond(dispatch(s, &actors, scope, node, action, data).await)
}
fn respond(result: Result<Value>) -> Response {
    match &result {
        Err(e) if e.downcast_ref::<Denied>().is_some() => {
            error(StatusCode::FORBIDDEN, Msg("server.api.denied"))
        }
        Ok(v)
            if v.get("operation_id").is_some()
                && matches!(field(v, "state"), "pending" | "running") =>
        {
            (StatusCode::ACCEPTED, Json(v)).into_response()
        }
        _ => json_result(result),
    }
}
#[derive(Debug)]
struct Denied;
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Msg("server.api.denied").fmt(f)
    }
}
impl std::error::Error for Denied {}

async fn node_call(s: &Web, node: &str, op: &str, mut data: Value) -> Result<Value> {
    if op == "projects" {
        // This list also establishes service and template ownership.
        data = json!({});
    }
    if data.is_object() && !crate::node::Node::read_only(op) && data.get("request_id").is_none() {
        data["request_id"] = json!(Uuid::new_v4());
    }
    if node == "local" {
        s.node.call(op, data).await
    } else {
        s.fleet.call(node, op, &data).await
    }
}

fn agent_allows(server: &Value, op: &Op) -> bool {
    if op.scope == "panel" || server["local"] == true {
        return true;
    }
    if op.name == "docker-logs" {
        return crate::containers::logs::supported(field(server, "version"));
    }
    if op.name == "bind-domains" {
        return server["control"] == true
            && crate::fleet::Fleet::at_least(field(server, "version"), (0, 18, 0));
    }
    if op.name == "deploy" || op.zone == "clients" {
        return server["control"] == true
            && crate::fleet::Fleet::at_least(field(server, "version"), (0, 17, 0));
    }
    if op.name.starts_with("package-")
        || op.name.starts_with("ssh-")
        || op.name.starts_with("linux-account")
        || matches!(op.name, "dependency-plan" | "personal-preview")
    {
        return server["control"] == true;
    }
    if op.name == "system-update" {
        return server["control"] == true && server["updates"] == true;
    }
    server["control"] == true || crate::node::Node::read_only(op.name)
}

async fn can_read_target(s: &Web, p: &Policy, node: &str, target: &str, op: &Op) -> Result<bool> {
    let whole = p.permits(node, "");
    let allowed = |id: &str| p.permits(node, id) && p.mode_for(op, node, id) == Mode::Allow;
    if let Some(id) = target.strip_prefix("build:") {
        return Ok(allowed(id));
    }
    if !(target.starts_with("systemd:") || target.starts_with("docker:")) {
        return Ok(whole);
    }
    if crate::broker::unit(target).is_err() {
        return Ok(false);
    }
    if whole
        && !p
            .rules
            .iter()
            .any(|r| r.node == node && r.operation == op.id() && !r.resource.is_empty())
    {
        return Ok(true);
    }
    let list = node_call(s, node, "projects", json!({})).await?;
    let rows = list.as_array().ok_or(Msg("server.grant.projects"))?;
    let mut matched = false;
    for row in rows.iter().filter(|row| {
        row["runtime"]["targets"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == target))
    }) {
        if !allowed(field(row, "id")) {
            return Ok(false);
        }
        matched = true;
    }
    Ok(matched || (whole && allowed(target)))
}

pub(super) async fn stream_allowed(s: &Web, g: &Grant, node: &str, target: Option<&str>) -> bool {
    if g.member.is_none() {
        return true;
    }
    let Ok(member) = s.auth.current_member(g).await else {
        return false;
    };
    if member.role == "owner" {
        return true;
    }
    let Some(op) = permission::lookup(
        "node",
        if matches!(target, Some("server:journal" | "panel:arivo")) {
            "log-export"
        } else if target.is_some() {
            "service-log-export"
        } else {
            "overview"
        },
    ) else {
        return false;
    };
    for (_, p) in member.assignments() {
        let permission = permission::lookup("node", "service-log-read")
            .filter(|read| {
                target.is_some_and(|t| t.starts_with("docker:") || t.starts_with("systemd:"))
                    && p.operations.contains(&read.id())
            })
            .unwrap_or(op);
        if p.mode_for(permission, node, "") != Mode::Allow {
            continue;
        }
        if let Some(value) = target
            && !can_read_target(s, p, node, value, permission)
                .await
                .unwrap_or(false)
        {
            continue;
        }
        return true;
    }
    false
}

async fn authorize(s: &Web, a: &Actor, op: &Op, node: &str, data: &Value) -> Result<Mode> {
    let p = &a.policy;
    ensure!(p.operations.contains(&op.id()), Denied);
    // Only the hub may recheck an existing approval at its original expiry.
    ensure!(
        !matches!(op.name, "template-plan" | "template-apply")
            || data.get("review_expires").is_none(),
        Denied
    );
    // The operator of the external proxy must check the actual destination
    // from an owner session. Machine grants cannot attest on their behalf.
    ensure!(
        !(op.name == "placements" && data.get("review_stop").is_some()
            || op.name == "placement-stop"
                && (data.get("external_ticket").is_some()
                    || data.get("confirm_external").is_some())
            || op.name == "verify-instance" && data.get("review_external").is_some()),
        Denied
    );
    let resource = if matches!(op.name, "personal-template" | "personal-delete") {
        ensure!(p.templates.is_empty() && p.permits(node, ""), Denied);
        // Missing rows must still allow replay of the caller's own completed
        // deletion receipt. New requests re-read the saved row before approval.
        crate::personal::saved_origin(&s.node, data)
            .await?
            .unwrap_or_default()
    } else {
        permission::resource(op, data)?
    };
    let servers = s.fleet.nodes(&s.node).await?;
    let list = servers.as_array().ok_or(Msg("server.grant.nodes"))?;
    let node = if op.name == "nodes" {
        p.targets
            .first()
            .map(|t| t.node.as_str())
            .ok_or(Msg("server.account.server"))?
    } else {
        node
    };
    let mode = if op.name.starts_with("migration-") {
        let source = text(data, "source")?;
        ensure!(
            node != source
                && p.templates.is_empty()
                && p.permits(node, "")
                && p.permits(source, "")
                && list.iter().any(|r| r["id"] == source),
            Msg("server.grant.both")
        );
        if op.name != "migration-status" {
            ensure!(
                list.iter()
                    .filter(|r| r["id"] == source || r["id"] == node)
                    .all(|r| r["control"] == true),
                Msg("server.grant.observation")
            );
        }
        let (source_id, target_id) = s
            .placements
            .migration_instances(&s.node, op.name, data)
            .await?;
        let source_mode = p.check(op, source, &source_id, data)?;
        let target_mode = p.check(op, node, &target_id, data)?;
        if source_mode == Mode::Ask {
            Mode::Ask
        } else {
            target_mode
        }
    } else {
        p.check(op, node, &resource, data)?
    };
    let server = list
        .iter()
        .find(|r| r["id"] == node)
        .ok_or(Msg("server.account.no_server"))?;
    if op.name == "deploy" && data["config"].get("image_tag").is_some() {
        ensure!(
            permission::lookup("node", "preview")
                .is_some_and(|read| p.mode_for(read, node, &resource) != Mode::Deny),
            Denied
        );
    }
    if a.diagnostic {
        ensure!(crate::keys::diagnostic_available(server, op), Denied);
    }
    ensure!(
        agent_allows(server, op)
            || (op.name == "deploy"
                && server["online"] == false
                && server["control"] == true
                && queue::replay(s, a, op, node, data).await?),
        Msg("server.agent.observe")
    );
    // Fleet-wide requests must not smuggle an unrelated server through a
    // nested placement, delivery target, retry, or previously saved plan.
    if !op.per_server()
        && !matches!(
            op.name,
            "nodes"
                | "access"
                | "access-check"
                | "settings"
                | "save-settings"
                | "update-checks"
                | "rollback-panel"
        )
    {
        ensure!(
            list.iter().all(|r| p.permits(field(r, "id"), "")),
            Msg("server.grant.all")
        );
    }
    if matches!(
        op.name,
        "service-config" | "service-restart" | "service-control" | "docker-logs"
    ) {
        let id = field(data, "id");
        ensure!(p.permits(node, ""), Denied);
        if op.name == "service-control" && data["project"] == true {
            ensure!(
                !p.rules
                    .iter()
                    .any(|r| r.node == node && r.operation == op.id() && !r.resource.is_empty()),
                Denied
            );
        }
        if let Some(services) = permission::lookup("node", "services")
            && p.operations.contains(&services.id())
        {
            ensure!(p.mode_for(services, node, id) != Mode::Deny, Denied);
        }
    }
    if op.scope == "panel" && automation::handles(op.name) {
        automation::authorize(s, p, &a.workflow_origin(), op.name, data).await?;
    }
    if matches!(
        op.name,
        "history" | "log-export" | "service-log-export" | "service-log-read"
    ) {
        let target = field(
            data,
            if op.name == "history" {
                "series"
            } else if op.name == "service-log-read" {
                "id"
            } else {
                "target"
            },
        );
        ensure!(
            can_read_target(s, p, node, target, op).await?,
            Msg("server.grant.source")
        );
    }
    if op.name == "timeline" && !p.permits(node, "") {
        let key = text(data, "target")?;
        ensure!(
            !key.starts_with("docker:")
                && !key.starts_with("systemd:")
                && field(data, "project").is_empty()
                && p.permits(node, key),
            Msg("server.grant.instance")
        );
    }
    if op.name == "events" && !p.permits(node, "") {
        ensure!(
            p.permits(node, text(data, "target")?),
            Msg("server.grant.journal")
        );
    }
    if matches!(op.name, "job-save" | "job-pause" | "job-run" | "job-delete") {
        let id = if op.name == "job-save" {
            field(&data["job"], "id")
        } else {
            field(data, "id")
        };
        let saved = if id.is_empty() {
            Value::Null
        } else {
            s.node
                .db
                .load::<Value>(&format!("job:{id}"))
                .await?
                .unwrap_or_default()
        };
        if !id.is_empty() {
            let revision = if op.name == "job-save" {
                data["job"].get("revision")
            } else {
                data.get("revision")
            };
            ensure!(
                !saved.is_null()
                    && (revision.is_none() && op.name != "job-save"
                        || revision.is_some_and(
                            |v| v.as_u64() == Some(saved["revision"].as_u64().unwrap_or(0))
                        )),
                Msg("server.grant.job_changed")
            );
        }
        let mut need_approval = false;
        for job in [&saved, &data["job"]] {
            if job["action"] == "disks" {
                let required =
                    permission::lookup("node", "disk-scan").ok_or(Msg("server.grant.unknown"))?;
                let targets = job["targets"]
                    .as_array()
                    .ok_or(Msg("server.account.server"))?;
                for target in targets {
                    let server = target.as_str().ok_or(Msg("server.grant.check_server"))?;
                    if p.check(required, server, "", &json!({}))? == Mode::Ask {
                        need_approval = true;
                    }
                }
            }
            if job["action"] != "backup" {
                continue;
            }
            let server = job["targets"][0]
                .as_str()
                .ok_or(Msg("server.grant.one_server"))?;
            let resource = text(job, "instance")?;
            for action in ["backup-create", "backup-verify"] {
                if action == "backup-verify" && job["verify"] != true {
                    continue;
                }
                let required =
                    permission::lookup("node", action).ok_or(Msg("server.grant.unknown"))?;
                p.check(required, server, resource, &json!({}))?;
            }
            need_approval = true;
        }
        if need_approval {
            return Ok(Mode::Ask);
        }
    }
    if matches!(
        op.name,
        "installed-recipe"
            | "template-plan"
            | "template-apply"
            | "client-list"
            | "client-plan"
            | "client-user"
            | "client-issue"
            | "client-revoke"
    ) && !p.templates.is_empty()
    {
        let apps = node_call(s, node, "projects", json!({})).await?;
        ensure!(
            apps.as_array().is_some_and(|rows| rows
                .iter()
                .any(|r| r["id"] == resource && p.templates.iter().any(|v| r["template"] == *v))),
            Msg("server.grant.templates")
        );
    }
    if matches!(
        op.name,
        "probe-save" | "probe-run" | "probe-pause" | "probe-delete"
    ) {
        let observer = text(data, "observer")?;
        ensure!(
            observer != node
                && p.permits(node, "")
                && p.permits(observer, "")
                && list.iter().any(|r| r["id"] == observer),
            Msg("server.grant.observer")
        );
        if p.check(op, observer, "", data)? == Mode::Ask {
            return Ok(Mode::Ask);
        }
    }
    if op.name == "infrastructure-link" {
        let other = text(data, "other_node")?;
        let read = permission::lookup("panel", "infrastructure").ok_or(Msg("server.grant.map"))?;
        for key in [node, other] {
            ensure!(
                list.iter().any(|r| r["id"] == key)
                    && p.permits(key, "")
                    && p.mode_for(read, key, "") == Mode::Allow,
                Msg("server.grant.endpoints")
            );
            p.check(op, key, "", data)?;
        }
        return Ok(Mode::Ask);
    }
    if op.name.starts_with("app-update-") {
        ensure!(p.templates.is_empty(), Msg("server.grant.app_group"));
    }
    if op.name.starts_with("personal-") {
        ensure!(
            p.templates.is_empty() && p.permits(node, ""),
            Msg("server.grant.server_templates")
        );
        let read = permission::lookup("node", "projects").ok_or(Msg("server.grant.no_listing"))?;
        ensure!(
            p.check(read, node, &resource, data)? == Mode::Allow,
            Msg("server.grant.server_projects")
        );
        if op.name == "personal-save" || op.name == "personal-delete" {
            let view = if op.name == "personal-save" {
                permission::lookup("node", "personal-preview")
            } else {
                permission::lookup("panel", "personal-template")
            }
            .ok_or(Msg("server.grant.preview"))?;
            ensure!(
                p.check(view, node, &resource, data)? == Mode::Allow,
                Msg("server.grant.template_preview")
            );
        }
    }
    // A full-IP grant does not grant access to owner-only header text.
    if matches!(op.name, "access-log" | "access-log-full") {
        ensure!(data["include_user_agent_raw"] != true, Denied);
    }
    if op.name == "access-log-save" {
        ensure!(
            data["settings"]["user_agent_raw"] != true && data["clear_agent_headers"] != true,
            Denied
        );
        ensure!(
            permission::lookup("node", "access-log-settings")
                .is_some_and(|read| p.mode_for(read, node, "") == Mode::Allow),
            Msg("server.grant.log_settings")
        );
        if data["clear_history"] == true {
            let clear = permission::lookup("node", "access-log-clear")
                .ok_or(Msg("server.grant.cleanup"))?;
            p.check(clear, node, "", data)?;
        }
    }
    if matches!(op.name, "dependency-branch-plan" | "dependency-branch") {
        // These reuse the installation's read grant on the selected server.
        // A per-resource deny or a lack of Git/plan access also blocks writes.
        for action in ["source-access", "dependencies", "dependency-branch-plan"] {
            let needed = permission::lookup("node", action).with_context(|| {
                crate::problem::UNKNOWN_OPERATION
                    .localized(crate::language::Msg("server.account.operation"))
            })?;
            ensure!(
                p.mode_for(needed, node, &resource) == Mode::Allow,
                Msg("server.grant.dependencies")
            );
        }
    }
    if matches!(op.name, "dependency-plan" | "dependency-apply") {
        ensure!(p.templates.is_empty(), Msg("server.grant.prebuilt"));
        for name in ["project-version", "dependencies", "dependency-plan"] {
            let read = permission::lookup("node", name).ok_or(Msg("server.grant.check_build"))?;
            ensure!(
                p.check(read, node, &resource, data)? == Mode::Allow,
                Msg("server.grant.instance_version")
            );
        }
        if op.name == "dependency-apply" {
            let deploy = permission::lookup("node", "deploy")
                .ok_or(Msg("server.grant.update_unavailable"))?;
            p.check(deploy, node, &resource, &json!({"update_id":resource}))?;
        }
    }
    if op.name == "dependency-requests"
        || data["config"].get("connections").is_some()
        || data.get("git_access").is_some()
    {
        ensure!(
            permission::lookup("node", "source-access")
                .is_some_and(|read| p.mode_for(read, node, "") == Mode::Allow
                    && p.mode_for(read, node, &resource) == Mode::Allow),
            Msg("server.grant.connections")
        );
    }
    if matches!(op.name, "deploy" | "preview") && data["config"]["template"] == "adguard-home" {
        let options = permission::lookup("node", "dns-options").ok_or(Msg("server.grant.dns"))?;
        ensure!(
            p.mode_for(options, node, "") == Mode::Allow,
            Msg("server.grant.dns_publish")
        );
        if op.name == "deploy" {
            return Ok(Mode::Ask);
        }
    }
    if matches!(op.name, "placement-review" | "placement-start") && !p.templates.is_empty() {
        ensure!(
            p.templates.iter().any(|v| data["config"]["template"] == *v),
            Msg("server.grant.templates")
        );
    }
    if op.name == "deploy" {
        ensure!(
            data["config"].is_object() != data.get("update_id").is_some(),
            Msg("server.grant.checked")
        );
        if data.get("update_id").is_some() {
            ensure!(
                !text(data, "check")?.is_empty(),
                Msg("server.grant.versions")
            );
        } else {
            // A direct grant covers an update with an unchanged launch plan only.
            return Ok(Mode::Ask);
        }
    }
    Ok(mode)
}

async fn invoke(
    s: &Web,
    a: &Actor,
    scope: &str,
    node: &str,
    name: &str,
    data: Value,
) -> Result<Value> {
    dispatch(s, std::slice::from_ref(a), scope, node, name, data).await
}

async fn dispatch(
    s: &Web,
    actors: &[Actor],
    scope: &str,
    node: &str,
    name: &str,
    data: Value,
) -> Result<Value> {
    let op = permission::lookup(scope, name).ok_or(Denied)?;
    ensure!(data.is_object(), Msg("server.grant.json"));
    let chosen = if scope == "panel" && op.per_server() {
        // A delegated aggregate may only request the named node.
        Some(text(&data, "node").map_err(|_| Denied)?.to_owned())
    } else {
        None
    };
    let node = chosen.as_deref().unwrap_or(node);
    // Saving, pausing and deleting a job invalidate the original revision.
    // Replays only read a receipt. Approval and execution still use the
    // strict revision and nested permission checks in authorize().
    if let Some(receipt) = queue::job_replay(s, actors, op, node, &data).await? {
        return Ok(receipt);
    }
    // Each source must qualify on its own, including nested operations.
    // Combine rows only for read-only lists after these independent checks.
    let mut allowed = Vec::new();
    let mut ask = None;
    for a in actors {
        match authorize(s, a, op, node, &data).await {
            Ok(Mode::Allow) => {
                allowed.push(a);
                if !matches!(
                    op.name,
                    "nodes"
                        | "services"
                        | "projects"
                        | "deployment-tasks"
                        | "templates"
                        | "template-plan"
                        | "personal-templates"
                        | "package-list"
                        | "package-requirements"
                        | "backup-status"
                        | "probe-list"
                        | "diagnose"
                        | "access-log"
                        | "access-log-full"
                        | "infrastructure"
                ) {
                    break;
                }
            }
            Ok(Mode::Ask) if ask.is_none() => ask = Some(a),
            _ => {}
        }
    }
    let (a, mode) = if let Some(a) = allowed.first() {
        (*a, Mode::Allow)
    } else {
        (ask.ok_or(Denied)?, Mode::Ask)
    };
    if (op.right == "read" && mode == Mode::Allow)
        || matches!(
            op.name,
            "preview" | "detect" | "source-files" | "placement-review"
        )
    {
        let extra = allowed
            .iter()
            .skip(1)
            .map(|a| &a.policy)
            .collect::<Vec<_>>();
        return execute(s, a, op, node, data, None, &extra).await;
    }
    if op.name == "placement-stop" {
        s.placements
            .delegated_stop(&s.node, &s.fleet, text(&data, "id")?)
            .await?;
    }
    queue::submit(s, a, op, node, data, mode).await
}

// Lists and successful mutations both return instance metadata. Neither
// grants a delegated caller the owner's source credentials or launch settings.
fn redact_instance(value: &mut Value, show_dns: bool) {
    if let Some(obj) = value.as_object_mut() {
        if !show_dns {
            obj.remove("dns");
        }
        for key in [
            "connections",
            "build",
            "start",
            "env",
            "variables",
            "compose_yaml",
        ] {
            obj.remove(key);
        }
    }
}

async fn execute(
    s: &Web,
    a: &Actor,
    op: &Op,
    node: &str,
    data: Value,
    human: Option<&Grant>,
    extra: &[&Policy],
) -> Result<Value> {
    let p = &a.policy;
    if matches!(op.name, "client-issue" | "invite") {
        ensure!(human.is_some(), Denied);
    }
    let readers = || std::iter::once(p).chain(extra.iter().copied());
    // Delegated clients get their own permission-checked receipts in the inbox.
    ensure!(
        op.name != "deployment-tasks" || data["recent"] != true,
        Denied
    );
    ensure!(op.name != "services" || data["boot"] != true, Denied);
    if op.name == "nodes" {
        return Ok(Member::visible(&s.fleet.nodes(&s.node).await?, readers()));
    }
    let mut data = data;
    if op.name == "deploy" {
        data["delegated"] = json!(true);
        data["guard_launch"] = json!(data.get("update_id").is_some());
        ensure!(data["guard_launch"] == true || human.is_some(), Denied);
    }
    let backup_query = if op.name == "backup-status" {
        let query = crate::backups::listing::Query::restrict(&mut data, node, op, readers())?;
        ensure!(query.allowed(), Denied);
        Some(query)
    } else {
        None
    };
    if op.name == "access-log" && !readers().any(|grant| grant.permits(node, "")) {
        data["allowed_targets"] = json!(
            readers()
                .flat_map(|grant| grant.targets.iter())
                .filter(|t| t.node == node)
                .collect::<Vec<_>>()
        );
    }
    if op.scope == "panel" && automation::handles(op.name) {
        return automation::call(s, a.workflow_origin(), op.name, data).await;
    }
    if matches!(op.name, "infrastructure" | "infrastructure-link") {
        return crate::topology::call_with_groups(
            &s.node,
            &s.fleet,
            op.name,
            &data,
            Some(p),
            extra,
        )
        .await;
    }
    let invitation_rights = if op.name == "invite" {
        Some((
            data["control"] == true,
            data["control"] == true && data["updates"] == true,
        ))
    } else {
        None
    };
    let mut value = if op.scope == "node" {
        node_call(s, node, op.name, data).await?
    } else {
        panel_call(s, human, op.name, data).await?
    };
    // A previous owner-only repair is also visible in the shared boot
    // summary. Do not return that package list via a different read grant.
    if op.name.starts_with("package-") || op.name == "system-boot" {
        if value["system"]["last"]["mode"] == "configure" {
            value["system"]["last"] = Value::Null;
        }
        if value["last"]["mode"] == "configure" {
            value["last"] = Value::Null;
        }
    }
    match op.name {
        "overview" => p.filter_metrics(node, &mut value),
        "services" => {
            let domains = permission::lookup("node", "domains").is_some_and(|read| {
                readers().any(|grant| grant.mode_for(read, node, "") == Mode::Allow)
            });
            if let Some(rows) = value["items"].as_array_mut() {
                rows.retain_mut(|row| {
                    let id = field(row, "id");
                    let project = field(row, "managed_by");
                    if !readers().any(|grant| {
                        grant.permits(node, "")
                            && grant.mode_for(op, node, id) == Mode::Allow
                            && (project.is_empty()
                                || grant.mode_for(op, node, project) == Mode::Allow)
                    }) {
                        return false;
                    }
                    if let Some(details) = row["docker"].as_object_mut() {
                        if !domains {
                            details.remove("domains");
                            details.remove("routes");
                        }
                        details.remove("origin");
                        for mount in details["mounts"].as_array_mut().into_iter().flatten() {
                            if mount["kind"] == "bind" {
                                mount["source"] = Value::Null;
                            }
                            if let Some(m) = mount.as_object_mut() {
                                m.remove("key");
                            }
                        }
                    }
                    true
                });
            }
            value["limited"] = json!(true);
        }
        "access-log" | "access-log-full" => {
            // Targets can overlap. Require one grant that covers the row
            // and its effective rule, even for an otherwise whole-node read.
            let records = value["items"]
                .as_array_mut()
                .ok_or(Msg("server.grant.empty_log"))?;
            records.retain_mut(|row| {
                if let Some(event) = row.as_object_mut() {
                    event.remove("user_agent_raw");
                    event.remove("user_agent_hidden");
                }
                let can_log = permission::lookup("node", "service-log-read").is_some_and(|read| {
                    readers().any(|grant| {
                        let instance = field(row, "instance");
                        grant.permits(node, instance)
                            && grant.mode_for(read, node, instance) == Mode::Allow
                            && grant.mode_for(read, node, field(row, "log_target")) == Mode::Allow
                    })
                });
                let instance = field(row, "instance");
                if instance == "@unknown" {
                    return false;
                }
                let visible = readers().any(|grant| {
                    let mode = grant.mode_for(op, node, instance);
                    grant.permits(node, instance)
                        && (mode == Mode::Allow
                            || (mode == Mode::Ask
                                && human.is_some()
                                && grant.mode_for(op, node, "") == Mode::Ask))
                });
                let external = instance.starts_with("@http:docker:");
                if !can_log && let Some(obj) = row.as_object_mut() {
                    obj.remove("log_target");
                    obj.remove("log_container");
                    if external {
                        obj.insert("instance".into(), json!("@unknown"));
                        obj.remove("backend");
                    }
                }
                visible
            });
        }
        "personal-templates" => {
            let projects =
                permission::lookup("node", "projects").ok_or(Msg("server.grant.no_listing"))?;
            // Even the summary includes the origin, variable names and plan.
            // A second grant cannot contribute missing rights to this row.
            let detail = permission::lookup("panel", "personal-template")
                .ok_or(Msg("server.grant.no_template_read"))?;
            let items = value["items"]
                .as_array_mut()
                .ok_or(Msg("server.grant.personal"))?;
            items.retain(|row| {
                let origin = field(row, "origin");
                row["node"] == node
                    && !origin.is_empty()
                    && readers().any(|grant| {
                        grant.permits(node, origin)
                            && grant.mode_for(projects, node, origin) == Mode::Allow
                            && grant.mode_for(detail, node, origin) == Mode::Allow
                            && grant.mode_for(op, node, origin) == Mode::Allow
                    })
            });
        }
        "placements" => {
            // The migration capability is independent of ordinary deployments.
            if let Some(rows) = value.as_array_mut() {
                rows.retain(|p| p.get("migration").is_none());
            } else if value.get("migration").is_some() {
                return Err(Denied.into());
            }
        }
        "probe-list" | "diagnose" => {
            let read =
                permission::lookup("panel", "probe-list").ok_or(Msg("server.grant.checks"))?;
            if op.name == "diagnose"
                && !permission::lookup("node", "access-log")
                    .is_some_and(|o| readers().any(|p| p.mode_for(o, node, "") == Mode::Allow))
            {
                value["access_log"] = json!(false);
            }
            if let Some(rows) = value[if op.name == "diagnose" {
                "probes"
            } else {
                "items"
            }]
            .as_array_mut()
            {
                rows.retain(|r| {
                    let observer = field(r, "observer");
                    readers().any(|p| {
                        p.permits(node, "")
                            && p.permits(observer, "")
                            && p.mode_for(read, node, "") == Mode::Allow
                            && p.mode_for(read, observer, "") == Mode::Allow
                    })
                });
            }
        }
        "package-requirements" => {
            for tool in value["tools"].as_array_mut().into_iter().flatten() {
                if let Some(choices) = tool["providers"].as_array_mut() {
                    choices.retain(|name| {
                        readers().any(|grant| grant.packages.iter().any(|allowed| name == allowed))
                    });
                }
            }
        }
        "package-list" => {
            // The full recovery set can include packages outside a delegated allowlist.
            if crate::packages::needs_repair(&value) {
                value["repair_needed"] = json!(true);
            }
            if value["activity"]["action"] == "package-configure" {
                value["activity"] = Value::Null;
            }
            if let Some(fields) = value.as_object_mut() {
                fields.remove("package_states");
                fields.remove("recovery");
            }
            if let Some(list) = value["choices"].as_array_mut() {
                list.retain(|pck| {
                    readers().any(|p| p.packages.iter().any(|id| pck["name"] == *id))
                });
            }
        }
        "backup-refresh" | "backup-save" => {
            // Permission to change storage does not grant access to this
            // server's snapshots or failure diagnostics. Read through the
            // independently scoped backup-status operation.
            value = json!({"ok":true});
        }
        "backup-status" => {
            backup_query
                .ok_or(Denied)?
                .check_response(&mut value, |id| {
                    readers()
                        .any(|p| p.permits(node, id) && p.mode_for(op, node, id) == Mode::Allow)
                })?;
            let save =
                permission::lookup("node", "backup-save").ok_or(Msg("server.grant.storage"))?;
            if !readers().any(|p| p.permits(node, "") && p.mode_for(save, node, "") != Mode::Deny) {
                value["configured"] = json!(value["settings"].is_object());
                value["settings"] = Value::Null;
                value["local"] = Value::Null;
            }
        }
        "deploy" | "lifecycle" | "bind-domains" | "template-apply" | "dependency-apply" => {
            redact_instance(&mut value, false);
        }
        "template-plan"
            if !permission::lookup("node", "dns-options").is_some_and(|required| {
                readers().any(|grant| grant.mode_for(required, node, "") == Mode::Allow)
            }) =>
        {
            if let Some(report) = value.as_object_mut() {
                report.remove("dns");
            }
        }
        "projects" | "deployment-tasks" => {
            let attr = if op.name == "projects" {
                "id"
            } else {
                "target"
            };
            let rows = value.as_array_mut().ok_or(Msg("server.grant.agent"))?;
            let dns = permission::lookup("node", "dns-options");
            rows.retain_mut(|row| {
                let id = field(row, attr);
                let mut grants = readers()
                    .filter(|grant| {
                        grant.permits(node, id) && grant.mode_for(op, node, id) == Mode::Allow
                    })
                    .peekable();
                if grants.peek().is_none() {
                    return false;
                }
                // DNS bindings must be visible under a single grant for this row.
                let show_dns = row.get("dns").is_some()
                    && dns.is_some_and(|required| {
                        grants.any(|grant| grant.mode_for(required, node, "") == Mode::Allow)
                    });
                redact_instance(row, show_dns);
                if a.diagnostic {
                    let runtime=&row["runtime"];
                    *row=json!({"id":row["id"],"project":row["project"],"instance":row["instance"],
                        "runtime":{"targets":runtime["targets"],"running":runtime["running"],
                        "unknown":runtime["unknown"],"changed":runtime["changed"]}});
                }
                true
            });
        }
        "templates" => {
            if let Some(rows) = value.as_array_mut() {
                rows.retain(|v| {
                    readers().any(|p| {
                        p.templates.is_empty() || p.templates.iter().any(|n| v["id"] == *n)
                    })
                });
                for row in rows {
                    let id = field(row, "id").to_owned();
                    row["config"] = json!({"project":id,"instance":"prod","method":"compose","service":"app","template":id,
                        "source":format!("templates/{id}/compose.yaml"),"port":row["port"],"repo":field(row,"repo"),"branch":field(row,"branch")});
                    if let Some(proof) = row.get("recipe").cloned() {
                        row["config"]["recipe"] = proof;
                    }
                    if row["ports"].is_array() {
                        row["config"]["ports"] = row["ports"].clone();
                    }
                }
            }
        }
        "invite" => {
            let (control, updates) = invitation_rights.ok_or(Msg("server.grant.invitation"))?;
            value["kind"] = json!("agent");
            value["control"] = json!(control);
            value["updates"] = json!(updates);
            value = json!({"ok":true,"one_time":value});
        }
        "save-rule" | "access-domain" | "access-stage" | "access-lan" | "access-ip"
        | "access-mode" | "access-confirm" => {
            // Activation and handoff material stays in the human UI.
            value = json!({"ok":true});
        }
        _ => {}
    }
    if matches!(op.name, "templates" | "installed-recipe") {
        crate::templates::present(&mut value, crate::language::current());
    }
    crate::store::present(op.name, &mut value);
    crate::requests::present(op.name, &mut value);
    crate::backups::present(op.name, &mut value);
    crate::code_profiles::present(op.name, &mut value);
    crate::services::present(op.name, &mut value);
    crate::packages::present(op.name, &mut value);
    crate::netchange::present(op.name, &mut value);
    crate::ssh_admin::present(op.name, &mut value);
    crate::dependencies::present(op.name, &mut value);
    crate::recipes::present(op.name, &mut value);
    crate::disks::present(op.name, &mut value);
    crate::client_access::present(op.name, &mut value);
    crate::personal::present(op.name, &mut value);
    crate::runtime::deploy_review::present(op.name, &mut value);
    Ok(value)
}

// Check a single concrete target using the same policy and agent restrictions
// as dispatch. There is deliberately no command execution or queue submission.
async fn check_member(s: &Web, data: &Value, nodes: &Value) -> Result<Value> {
    let id = Uuid::parse_str(text(data, "id")?)?;
    let member = s.auth.member_for_review(id).await?;
    ensure!(member.role != "owner", Msg("server.grant.all_servers"));
    let node = text(data, "node")?;
    let server = nodes
        .as_array()
        .into_iter()
        .flatten()
        .find(|n| n["id"] == node)
        .ok_or(Msg("server.account.no_server"))?;
    let op =
        permission::lookup("node", text(data, "operation")?).ok_or(Msg("server.grant.select"))?;
    let mut args = json!({});
    let target = match op.name {
        "overview"
        | "ssh-users"
        | "ssh-apply"
        | "linux-accounts"
        | "linux-account-apply"
        | "linux-account-delete" => String::new(),
        "projects" | "lifecycle" | "deploy" | "remove-instance" | "verify-instance" => {
            let project = text(data, "project")?;
            let instance = text(data, "instance")?;
            ensure!(
                crate::deploy::slug(project) && crate::deploy::slug(instance),
                Msg("server.permission.target")
            );
            if op.name == "deploy" {
                args["config"] = json!({"project":project,"instance":instance,"method":"docker"});
            }
            if op.name == "lifecycle" {
                args["action"] = json!("restart");
            }
            format!("{project}:{instance}")
        }
        _ => bail!(Msg("server.grant.test")),
    };
    let mut mode = Mode::Deny;
    let mut sources = Vec::new();
    if agent_allows(server, op) {
        for (source, p) in member.assignments() {
            let Ok(result) = p.check(op, node, &target, &args) else {
                continue;
            };
            if result == Mode::Allow || mode == Mode::Deny {
                mode = result;
            }
            let group = member.inherited.iter().find(|g| Some(g.id) == source);
            sources.push(json!({"group":group.map(|g|&g.name),"mode":result}));
        }
    }
    Ok(
        json!({"mode":mode,"sources":sources,"target":target,"operation":op.title,
       "observer":!agent_allows(server,op),"online":server["online"]}),
    )
}

pub(super) async fn manage(s: &Web, g: &Grant, action: &str, data: Value) -> Response {
    let result = async {
        let member = match g.member {
            Some(_) => Some(s.auth.current_member(g).await?),
            None => None,
        };
        ensure!(!*g.revoked.borrow(), Denied);
        let primary = member.is_none();
        let owner = member.as_ref().is_none_or(|m| m.role == "owner");
        if action == "my-access" {
            let nodes = s.fleet.nodes(&s.node).await?;
            return Ok(match member {
                Some(m) if m.role != "owner" => {
                    // A client cannot infer fleet-wide authority from the
                    // already filtered list of visible nodes. Do not send the
                    // identities or number of any hidden servers.
                    let workflows = m.assignments()
                        .filter(|(_, p)| {
                            p.targets.iter().any(|t| t.project.is_empty()) &&
                            p.operations.iter().any(|op| op.strip_prefix("panel.").is_some_and(automation::handles))
                        })
                        .map(|(source,p)| {
                            let all=nodes.as_array().is_some_and(|rows|rows.iter().all(|n|p.permits(field(n,"id"),"")));
                            json!({"source":source,"all":all})
                        })
                        .collect::<Vec<_>>();
                    json!({"role":m.role,"nodes":m.visible_for_ui(&nodes),"policy":m.policy,"groups":m.inherited,"workflows":workflows})
                }
                _ => json!({"role":"owner","primary":primary,"nodes":nodes}),
            });
        }
        if action == "inbox" {
            return queue::inbox(s, g, owner, &data).await;
        }
        if action == "decision" {
            ensure!(owner, Denied);
            return queue::decide(s, g, &data).await;
        }
        if action == "team" && field(&data, "action") == "password" && g.member.is_some() {
            return queue::team(s, g, data, Value::Null).await;
        }
        ensure!(owner, Denied);
        if action == "operations" {
            return Ok(json!({"operations":OPS,"version":env!("CARGO_PKG_VERSION"),"components":crate::packages::COMPONENTS}));
        }
        let _admin = s.control.administration.lock().await;
        let nodes = s.fleet.nodes(&s.node).await?;
        match action {
            "team" if field(&data,"action")=="check" => check_member(s,&data,&nodes).await,
            "team" => queue::team(s, g, data, nodes).await,
            "api-keys" if primary => crate::keys::manage(&s.node, &data, &nodes).await,
            _ => bail!(Denied),
        }
    }
    .await;
    respond(result)
}

#[cfg(test)]
mod capability_tests {
    use super::*;
    #[test]
    fn delegated_client_and_launch_capabilities_follow_agent_version_and_local_limits() {
        let list = permission::lookup("node", "client-list").unwrap();
        let launch = permission::lookup("node", "deploy").unwrap();
        for (version, available) in [
            ("", false),
            ("unknown", false),
            ("0.3.3", false),
            ("0.16.0-rc.1", false),
            ("0.17.0-rc.1", true),
            ("0.17.0", true),
        ] {
            let node = json!({"local":false,"control":true,"version":version,"snapshot":{"privileges":{"enabled":["apps"]}}});
            assert_eq!(agent_allows(&node, list), available);
            assert_eq!(agent_allows(&node, launch), available);
            assert!(!crate::local_policy::advertised(&node, list));
            assert!(crate::local_policy::advertised(&node, launch));
        }
        let read_only = json!({"control":false,"version":"0.17.0"});
        assert!(!agent_allows(&read_only, list));
        assert!(!agent_allows(&read_only, launch));
        let binding = permission::lookup("node", "bind-domains").unwrap();
        for (version, available) in [
            ("", false),
            ("unknown", false),
            ("0.17.0", false),
            ("0.18.0-rc.1", true),
            ("0.18.0", true),
        ] {
            let mut agent = json!({"version":version,"control":true});
            assert_eq!(agent_allows(&agent, binding), available);
            agent["control"] = json!(false);
            assert!(!agent_allows(&agent, binding));
        }
    }
}
