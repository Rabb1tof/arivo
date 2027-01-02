//! Outbound agents, live commands only. Each connection owns its pending
//! requests. Disconnecting fails them instead of replaying them on another VM.
use crate::{
    broker::MissingMutationReply,
    logs::Frame as LogFrame,
    metrics::Snapshot,
    node::Node,
    now,
    store::{Store, put},
    util::{digest, random_token, text, write_atomic},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, RwLock, mpsc, watch};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{
    Request, Response, Status, Streaming,
    transport::{Certificate, ClientTlsConfig, Endpoint, Identity, Server, ServerTlsConfig},
};

pub mod rpc {
    tonic::include_proto!("arivo.v1");
}
use rpc::{
    Frame,
    fleet_client::FleetClient,
    fleet_server::{Fleet as Service, FleetServer},
};

const HUB_NAME: &str = "arivo-hub.internal";
const TIMEOUT: u64 = 35;
#[path = "migration_link.rs"]
mod migration_link;
pub(crate) use migration_link::Tunnel;
const LIMIT: usize = 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
struct IdentityFiles {
    cert: String,
    key: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct Authority {
    ca: IdentityFiles,
    server: IdentityFiles,
}
impl Authority {
    fn new() -> Result<Self> {
        let mut p = CertificateParams::default();
        p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        p.distinguished_name = DistinguishedName::new();
        p.distinguished_name
            .push(DnType::CommonName, format!("Arivo {}", random_token(8)));
        let k = KeyPair::generate()?;
        let ca = IdentityFiles {
            cert: p.self_signed(&k)?.pem(),
            key: k.serialize_pem(),
        };
        let server = Self::issue(&ca, HUB_NAME, true)?.0;
        Ok(Self { ca, server })
    }
    fn issue(ca: &IdentityFiles, id: &str, server: bool) -> Result<(IdentityFiles, String)> {
        let signer = Issuer::from_ca_cert_pem(&ca.cert, KeyPair::from_pem(&ca.key)?)?;
        let secret = KeyPair::generate()?;
        let mut p = CertificateParams::new(vec![id.into()])?;
        p.distinguished_name = DistinguishedName::new();
        p.distinguished_name.push(DnType::CommonName, id);
        p.extended_key_usages = vec![if server {
            ExtendedKeyUsagePurpose::ServerAuth
        } else {
            ExtendedKeyUsagePurpose::ClientAuth
        }];
        let cert = p.signed_by(&secret, &signer)?;
        Ok((
            IdentityFiles {
                cert: cert.pem(),
                key: secret.serialize_pem(),
            },
            digest(cert.der()),
        ))
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Invitation {
    address: String,
    #[serde(default)]
    local: bool,
    ca: String,
    secret: String,
    expires: i64,
}
#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    name: String,
    control: bool,
    updates: bool,
    expires: i64,
}
#[derive(Clone, Serialize, Deserialize)]
struct Device {
    id: String,
    name: String,
    fingerprint: String,
    control: bool,
    updates: bool,
    created: i64,
    #[serde(default)]
    last_seen: Option<i64>,
}
#[derive(Serialize, Deserialize)]
struct AgentConfig {
    address: String,
    ca: String,
    id: String,
    identity: IdentityFiles,
    control: bool,
    updates: bool,
}
#[derive(Clone)]
pub struct Fleet {
    db: Store,
    links: Arc<RwLock<HashMap<String, Arc<Link>>>>,
    server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    admission: Arc<Mutex<()>>,
}
type PendingCalls = HashMap<u64, watch::Sender<Frame>>;
const OPERATION_PROTOCOL: u32 = 4;
const TRAEFIK_PROTOCOL: u32 = 4;
const IMAGE_TAG_PROTOCOL: u32 = 3;
pub(crate) const IMAGE_TAG_UPGRADE: crate::language::Msg =
    crate::language::Msg("server.automation.agent_image_tags");

struct Link {
    tx: mpsc::Sender<std::result::Result<Frame, Status>>,
    id: AtomicU64,
    replies: Mutex<PendingCalls>,
    last: watch::Sender<Arc<Snapshot>>,
    services: watch::Sender<()>,
    stop: watch::Sender<bool>,
    logs: std::sync::Mutex<HashMap<u64, mpsc::Sender<Arc<LogFrame>>>>,
    version: String,
    operation_protocol: u32,
}
impl Frame {
    fn rejection(id: u64, error: &anyhow::Error) -> Self {
        let error_presentation = crate::problem::presentation(error)
            .and_then(|message| serde_json::to_vec(&message).ok())
            .filter(|data| data.len() <= 4096)
            .unwrap_or_default();
        let hint = crate::problem::code(error);
        Self {
            id,
            kind: "error".into(),
            payload: error.to_string().into_bytes(),
            error_code: if hint.is_empty() && error_presentation.is_empty() {
                "unclassified".into()
            } else {
                hint.into()
            },
            error_presentation,
            ..Default::default()
        }
    }
}

impl Link {
    fn next_id(&self) -> u64 {
        self.id.fetch_add(1, Ordering::Relaxed)
    }
    fn send(&self, id: u64, kind: &str, payload: Vec<u8>) -> Result<()> {
        ensure!(
            payload.len() <= LIMIT,
            crate::language::Msg("server.automation.agent_request")
        );
        self.tx
            .try_send(Ok(Frame {
                id,
                kind: kind.into(),
                payload,
                expires_at: now() + 20,
                accept_progress: kind == "deploy",
                ..Default::default()
            }))
            .map_err(|_| crate::problem::Busy::Channel)?;
        Ok(())
    }
    async fn request(&self, op: &str, data: &Value) -> Result<Value> {
        let id = self.next_id();
        let (reply, mut rx) = watch::channel(Frame::default());
        {
            let mut replies = self.replies.lock().await;
            replies.retain(|_, r| !r.is_closed());
            ensure!(replies.len() < 16, crate::problem::Busy::Agent);
            replies.insert(id, reply);
        }
        let seconds = match op {
            "package-list"
            | "package-install-plan"
            | "package-upgrade-plan"
            | "package-configure-plan"
            | "template-plan" => 220,
            "transfer-data" => match crate::util::field(data, "op") {
                "pull" | "block" | "pulse" => 45,
                _ => 7500,
            },
            "care-receipt" => 25,
            "dependency-plan" => 900,
            "compose-plan" | "compose-review" => 180,
            // A plan may verify several accounts in isolated units.
            // A read timeout must not be shorter than a single key check.
            "ssh-config"
            | "ssh-config-plan"
            | "ssh-mfa-plan"
            | "ssh-protection"
            | "ssh-protection-plan" => 120,
            "dependency-apply" | "backup-create" | "backup-verify" | "package-upgrade"
            | "package-install" | "package-configure" => 7500,
            _ if Node::read_only(op) => 25,
            _ => 900,
        };
        self.send(id, op, serde_json::to_vec(data)?)?;
        let response = loop {
            let result = tokio::time::timeout(Duration::from_secs(seconds), rx.changed()).await;
            if op != "deploy"
                || !matches!(result, Ok(Ok(())))
                || rx.borrow_and_update().kind != "progress"
            {
                break result;
            }
        };
        self.replies.lock().await.remove(&id);
        let received = response
            .map_err(|_| crate::problem::NoReply(crate::language::Msg("server.agent.timeout")))
            .and_then(|result| {
                result
                    .map_err(|_| crate::problem::NoReply(crate::language::Msg("server.agent.lost")))
            });
        // A pre-flight read can fail normally. Only a command accepted by
        // the transport may have changed state without a usable reply.
        let route_write = matches!(op, "traefik-apply" | "traefik-dashboard-set");
        let mutation = route_write
            || crate::ssh_admin::policy_write(op)
            || matches!(
                op,
                "backup-trim"
                    | "package-configure"
                    | "compose-link"
                    | "compose-draft"
                    | "compose-unlink"
            )
            || !matches!(op, "preview" | "detect" | "source-files")
                && !(op == "service-control" && data["action"] == "check")
                && crate::permission::lookup("node", op).is_some_and(|op| op.right != "read");
        if mutation {
            received.context(MissingMutationReply)?;
        } else {
            received?;
        }
        let frame = rx.borrow();
        if frame.kind == "error" {
            return Err(crate::problem::from_agent(
                &String::from_utf8_lossy(&frame.payload),
                &frame.error_code,
                &frame.error_presentation,
            ));
        }
        if mutation || frame.kind == "unknown" {
            ensure!(frame.kind == "result", MissingMutationReply);
            let result: Value =
                serde_json::from_slice(&frame.payload).context(MissingMutationReply)?;
            if route_write {
                ensure!(result.is_object(), MissingMutationReply);
            }
            return Ok(result);
        }
        Ok(serde_json::from_slice(&frame.payload)?)
    }
}
pub struct RemoteLog {
    link: Arc<Link>,
    id: u64,
    rx: mpsc::Receiver<Arc<LogFrame>>,
    language: crate::language::Language,
}
impl RemoteLog {
    pub async fn next(&mut self) -> Option<Arc<LogFrame>> {
        let mut frame = self.rx.recv().await?;
        if !frame.error_key.is_empty() {
            Arc::make_mut(&mut frame).localize_error(self.language);
        }
        Some(frame)
    }
}
impl Drop for RemoteLog {
    fn drop(&mut self) {
        self.link.logs.lock().unwrap().remove(&self.id);
        let _ = self.link.send(self.id, "stop-log", vec![]);
    }
}
// The ordinary proxy and infrastructure reads predate the node editor.
// An observation-only connection retains those reads at both ends.
fn omit_node_routes(op: &str, value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    match op {
        "proxy" => {
            fields.remove("route_domains");
            fields.remove("dashboard");
        }
        "monitor-infrastructure" => {
            if let Some(extra) = fields.remove("route_objects")
                && let Some(links) = fields.get_mut("links").and_then(Value::as_array_mut)
            {
                links.retain(|link| {
                    extra.get(crate::util::field(link, "from")).is_none()
                        && extra.get(crate::util::field(link, "to")).is_none()
                });
            }
        }
        _ => {}
    }
}

impl Fleet {
    pub fn new(db: Store) -> Self {
        Self {
            db,
            links: Default::default(),
            server: Default::default(),
            admission: Default::default(),
        }
    }
    async fn authority(&self) -> Result<Authority> {
        if let Some(authority) = self.db.load::<Authority>("authority").await? {
            return Ok(authority);
        }
        let a = Authority::new()?;
        self.db.save("authority", &a).await?;
        Ok(a)
    }
    pub async fn resume(&self) -> Result<()> {
        let _admit = self.admission.lock().await;
        if let Some(addr) = self.db.load::<SocketAddr>("fleet-address").await? {
            let mut server = self.server.lock().await;
            if server.as_ref().is_none_or(|task| task.is_finished()) {
                let authority = self.authority().await?;
                *server = Some(tokio::spawn(self.listener(addr, &authority).await?));
            }
        }
        Ok(())
    }
    // Reserve the port and validate TLS without accepting registrations.
    // Dropping this future on a failed commit releases only the new socket.
    async fn listener(
        &self,
        addr: SocketAddr,
        a: &Authority,
    ) -> Result<impl Future<Output = ()> + Send + 'static + use<>> {
        ensure!(
            addr.port() >= 1024,
            crate::language::Msg("server.automation.agent_port")
        );
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| crate::language::Msg("server.automation.listen").because(e))?;
        let tls = ServerTlsConfig::new()
            .identity(Identity::from_pem(&a.server.cert, &a.server.key))
            .client_ca_root(Certificate::from_pem(&a.ca.cert))
            .client_auth_optional(true);
        // Initial registration uses the short-lived invitation over pinned TLS.
        // Connect additionally requires the exact client certificate we issued.
        let mut grpc = Server::builder()
            .tls_config(tls)?
            .concurrency_limit_per_connection(4)
            .max_concurrent_streams(4)
            .http2_keepalive_interval(Some(Duration::from_secs(20)))
            .http2_keepalive_timeout(Some(Duration::from_secs(10)));
        let api = FleetServer::new(self.clone())
            .max_decoding_message_size(LIMIT + 512)
            .max_encoding_message_size(LIMIT + 512);
        Ok(async move {
            if let Err(e) = grpc
                .add_service(api)
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
            {
                eprintln!("Fleet transport: {e}")
            }
        })
    }
    async fn device(&self, id: &str) -> Result<Device> {
        self.db
            .load(&format!("device:{id}"))
            .await?
            .ok_or_else(|| crate::language::Msg("server.automation.agent_missing").into())
    }
    async fn link(&self, id: &str) -> Result<Arc<Link>> {
        let link = self
            .links
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or(crate::language::Msg("server.automation.offline"))?;
        ensure!(
            !*link.stop.borrow(),
            crate::language::Msg("server.automation.unreachable")
        );
        Ok(link)
    }
    pub(crate) async fn connected_version(&self, id: &str) -> Option<semver::Version> {
        semver::Version::parse(&self.link(id).await.ok()?.version).ok()
    }
    pub(crate) async fn supports_image_tags(&self, id: &str) -> Result<bool> {
        Ok(id == "local" || self.link(id).await?.operation_protocol >= IMAGE_TAG_PROTOCOL)
    }
    // The full configuration must never be routed to an API caller or
    // persisted as an operation result. Only the authenticated hub reads it.
    pub(crate) async fn transfer_source(
        &self,
        id: &str,
        instance: &str,
    ) -> Result<crate::deploy::Deployment> {
        ensure!(
            self.device(id).await?.control,
            crate::language::Msg("server.agent.observe")
        );
        let link = self.link(id).await?;
        let value = link
            .request("transfer-source", &json!({"id":instance}))
            .await?;
        Self::decode_transfer_source(value, instance)
    }

    fn decode_transfer_source(value: Value, instance: &str) -> Result<crate::deploy::Deployment> {
        let worker_checked = value["worker_checked"] == true;
        let item: crate::deploy::Deployment = serde_json::from_value(value)
            .map_err(|e| crate::language::Msg("server.automation.instance_read").because(e))?;
        ensure!(
            item.config.id() == instance,
            crate::language::Msg("server.automation.source")
        );
        ensure!(
            item.config.port != 0 || worker_checked,
            crate::language::Msg("server.automation.agent_worker")
        );
        Ok(item)
    }

    pub(crate) async fn care_receipt(&self, id: &str, query: &Value) -> Result<Value> {
        ensure!(
            self.device(id).await?.control,
            crate::language::Msg("server.agent.observe")
        );
        let link = self.link(id).await?;
        ensure!(
            Self::at_least(&link.version, (0, 13, 0)),
            crate::language::Msg("server.automation.agent_maintenance")
        );
        link.request("care-receipt", query).await
    }
    pub async fn call(&self, id: &str, op: &str, data: &Value) -> Result<Value> {
        self.call_guarded(id, op, data, crate::placement::MoveGuard::None)
            .await
    }

    pub(crate) async fn check_move_destination(
        &self,
        id: &str,
        guard: crate::placement::MoveGuard,
    ) -> Result<()> {
        if id != "local" && guard != crate::placement::MoveGuard::None {
            let link = self.link(id).await?;
            guard.check(&link.version, link.operation_protocol)?;
        }
        Ok(())
    }

    pub(crate) async fn call_guarded(
        &self,
        id: &str,
        op: &str,
        data: &Value,
        guard: crate::placement::MoveGuard,
    ) -> Result<Value> {
        ensure!(
            !matches!(op, "transfer-source" | "transfer-data" | "care-receipt"),
            crate::language::Msg("server.automation.unavailable")
        );
        let d = self.device(id).await?;
        ensure!(
            Self::allowed(op, d.control, d.updates),
            crate::language::Msg("server.agent.observe")
        );
        let link = self.link(id).await?;
        guard.check(&link.version, link.operation_protocol)?;
        // Check the actual connection before any legacy path sends a plan.
        if op.starts_with("traefik-") {
            ensure!(
                link.operation_protocol >= TRAEFIK_PROTOCOL,
                crate::language::Msg("server.automation.agent_traefik")
            );
        }
        // A reconnect can replace the agent between preview and approval.
        if matches!(op, "deploy" | "preview") && data["config"].get("image_tag").is_some()
            || matches!(op, "template-plan" | "template-apply")
                && (data.get("image_tag").is_some()
                    || data.get("review_expires").is_some()
                    || data["approval"]["unknown_version"] == true)
        {
            ensure!(
                link.operation_protocol >= IMAGE_TAG_PROTOCOL,
                IMAGE_TAG_UPGRADE
            );
        }
        // An approval may outlive the connection that supplied its preview.
        // Earlier agents accept service actions by name but ignore the reviewed
        // container, phase and access mode. Unpinned exports remain compatible.
        let service_guard = match op {
            "service-control" | "service-restart" | "service-config" => {
                data.get("container").is_some()
                    || data.get("phase").is_some()
                    || (op == "service-config" && data.get("expected_access").is_some())
            }
            "service-log-export" => data.get("container").is_some(),
            "service-log-read" => true,
            _ => false,
        };
        if service_guard {
            ensure!(
                Self::at_least(&link.version, (0, 19, 0)),
                crate::language::Msg("server.automation.agent_service_guard")
            );
        }
        // Check the link used below, never a cached node or a previous
        // connection. An older rc.2 silently ignores new JSON fields.
        if matches!(op, "package-configure" | "package-configure-plan") {
            ensure!(
                link.operation_protocol >= 2,
                crate::language::Msg("server.automation.agent_dpkg")
            );
        }
        if link.operation_protocol < 1 {
            ensure!(
                !matches!(op, "package-install" | "package-upgrade"),
                crate::language::Msg("server.automation.agent_packages")
            );
            ensure!(
                !matches!(op, "cleanup-preview" | "cleanup-run") || data.get("cursor").is_none(),
                crate::language::Msg("server.automation.agent_cleanup")
            );
        }
        // Check the actual connection again after an approval. A legacy
        // owner UI can still use the old contract without either guard,
        // but an old agent would silently ignore a supplied running state.
        if matches!(op, "deploy" | "preview" | "bind-domains")
            && data.get("expected_config").is_some()
            || op == "bind-domains" && data.get("direct_running").is_some()
            || op == "lifecycle" && data["action"] == "reconcile"
            || op == "verify-instance" && data.get("expected_publication").is_some()
        {
            ensure!(
                Self::at_least(&link.version, (0, 18, 0)),
                crate::language::Msg("server.automation.agent_reconcile")
            );
        }
        if op == "docker-logs"
            || matches!(op, "deploy" | "preview") && data["config"].get("log_rotation").is_some()
        {
            ensure!(
                crate::containers::logs::supported(&link.version),
                crate::language::Msg("server.automation.agent_logs")
            );
        }
        if op == "backup-verify" && data["keep"] == true {
            ensure!(
                link.operation_protocol >= 2,
                crate::language::Msg("server.automation.agent_trial")
            );
        }
        if link.operation_protocol < 1 || !crate::backups::supports_retention(&link.version) {
            match op {
                "backup-create" | "backup-verify" | "backup-trim" | "backup-refresh"
                | "backup-save" => bail!(crate::backups::UPGRADE),
                "backup-status" => {
                    let mut status = link.request(op, data).await?;
                    crate::backups::mark_legacy(&mut status);
                    return Ok(status);
                }
                "template-plan" | "app-update-check" => {
                    let plan = link.request(op, data).await?;
                    crate::backups::legacy_update(&plan)?;
                    return Ok(plan);
                }
                "template-apply" => {
                    // This is the only legacy mutation whose mandatory
                    // backup is checked by the agent alone. Re-read its
                    // signed recipe instead of trusting an old approval.
                    let plan = link
                        .request(
                            "template-plan",
                            &json!({"id":data["id"],
                        "values":data.get("values").cloned().unwrap_or_else(||json!({}))}),
                        )
                        .await?;
                    crate::backups::legacy_update(&plan)?;
                }
                _ => {}
            }
        }
        if op == "deploy" && (data["guard_launch"] == true || data["delegated"] == true) {
            ensure!(
                Self::at_least(&link.version, (0, 17, 0)),
                crate::language::Msg("server.automation.agent_settings")
            );
        }
        if crate::ssh_admin::is_extended(op)
            || (matches!(op, "package-install-plan" | "package-install")
                && matches!(
                    data["component"].as_str(),
                    Some("fail2ban" | "libpam-google-authenticator")
                ))
        {
            Self::check_ssh_version(&link.version, op, data)?;
        }
        if op.starts_with("client-") {
            ensure!(
                Self::at_least(&link.version, (0, 17, 0)),
                crate::language::Msg("server.automation.agent_clients")
            );
        }
        if op == "dns-options"
            || (matches!(op, "preview" | "deploy")
                && (data["config"].get("dns").is_some()
                    || matches!(
                        data["config"]["template"].as_str(),
                        Some("adguard-home" | "headscale")
                    )))
        {
            ensure!(
                Self::at_least(&link.version, (0, 16, 0)),
                crate::language::Msg("server.automation.agent_network")
            );
        }
        if matches!(op, "personal-preview" | "code-profiles")
            || data.get("delivery").is_some() && matches!(op, "deploy" | "preview")
            || (op == "package-requirements" && data.get("runtime").is_some())
            || (matches!(op, "package-install-plan" | "package-install")
                && matches!(
                    data["component"].as_str(),
                    Some(
                        "python3"
                            | "python3-venv"
                            | "python3-pip"
                            | "nodejs"
                            | "npm"
                            | "dotnet-sdk-8.0"
                            | "dotnet-sdk-10.0"
                    )
                ))
        {
            ensure!(
                Self::at_least(&link.version, (0, 15, 0)),
                crate::language::Msg("server.automation.agent_personal")
            );
        }
        if op.starts_with("linux-account") {
            ensure!(
                Self::at_least(&link.version, (0, 12, 1)),
                crate::language::Msg("server.automation.agent_linux")
            );
        }
        if op.starts_with("ssh-") || op == "monitor-infrastructure" {
            ensure!(
                Self::at_least(&link.version, (0, 12, 0)),
                crate::language::Msg("server.automation.agent_map")
            );
        }
        if matches!(op, "package-install-plan" | "package-install")
            && matches!(
                data["component"].as_str(),
                Some(
                    "smartmontools"
                        | "openssh-client"
                        | "openssh-clients"
                        | "docker-buildx"
                        | "docker-compose"
                )
            )
        {
            ensure!(
                Self::at_least(&link.version, (0, 11, 1)),
                crate::language::Msg("server.automation.agent_component")
            );
        }
        if matches!(
            op,
            "package-requirements" | "dependency-plan" | "dependency-apply"
        ) {
            ensure!(
                Self::at_least(&link.version, (0, 11, 1)),
                crate::language::Msg("server.automation.agent_dependencies")
            );
        }
        if matches!(op, "dependency-branch-plan" | "dependency-branch") {
            ensure!(
                Self::at_least(&link.version, (0, 11, 2)),
                crate::language::Msg("server.automation.agent_git_write")
            );
        }
        // Old agents accept optional fields they cannot enforce. Never report
        // a verified connection or a private-only result from such an agent.
        if op == "source-access" && Self::needs_git_verification(data) {
            ensure!(
                Self::at_least(&link.version, (0, 11, 0)),
                crate::language::Msg("server.automation.agent_git")
            );
        }
        if op == "access-log-save"
            && (data["settings"]["user_agent_raw"] == true || data["clear_agent_headers"] == true)
            || matches!(op, "access-log" | "access-log-full")
                && data["include_user_agent_raw"] == true
        {
            let required = semver::Version::parse("0.18.0-rc.2")?;
            ensure!(
                semver::Version::parse(&link.version).is_ok_and(|v| v >= required),
                crate::language::Msg("server.automation.agent_raw")
            );
        }
        if op == "access-log-save" && data["settings"]["user_agent"] == true {
            ensure!(
                Self::at_least(&link.version, (0, 11, 0)),
                crate::language::Msg("server.automation.agent_detect")
            );
        }
        if op == "system-update" && !crate::update::Track::parse(data)?.initial() {
            ensure!(
                Self::at_least(&link.version, (0, 11, 0)),
                crate::language::Msg("server.automation.agent_channel")
            );
        }
        // A reconnect may replace the agent between preview and approval.
        // Old agents ignore the draft, server paths and policy revision.
        if (op == "save-cleanup"
            && (data.get("expected_revision").is_some() || !data["policy"]["server"].is_null()))
            || (op == "cleanup-preview" && data.get("policy").is_some())
        {
            let required = semver::Version::parse("0.18.0-rc.2")?;
            ensure!(
                semver::Version::parse(&link.version).is_ok_and(|v| v >= required),
                crate::language::Msg("server.automation.agent_rules")
            );
        }
        // Older agents ignore unrecognized JSON fields on cleanup-run.
        // Never allow a subset to turn into a full cleanup on that wire.
        if op.starts_with("disk-")
            || op.starts_with("unit-")
            || (matches!(op, "cleanup-preview" | "cleanup-run") && data.get("only").is_some())
        {
            ensure!(
                Self::supports_storage(&link.version),
                crate::language::Msg("server.automation.agent_disk")
            );
        }
        if matches!(op, "source-files" | "source-access")
            || data["config"].get("compose_yaml").is_some()
            || data["config"].get("connections").is_some()
            || data.get("git_access").is_some()
        {
            ensure!(
                semver::Version::parse(&link.version).is_ok_and(|v| (v.major, v.minor) >= (0, 4)),
                crate::language::Msg("server.automation.agent_files")
            );
        }
        if op == "remove-instance" {
            ensure!(
                semver::Version::parse(&link.version)
                    .is_ok_and(|v| v >= semver::Version::new(0, 3, 3)),
                crate::language::Msg("server.automation.agent_remove")
            );
        }
        if matches!(
            op,
            "ports"
                | "ports-preview"
                | "ports-apply"
                | "ports-confirm"
                | "ports-cancel"
                | "proxy"
                | "proxy-ca"
                | "proxy-preview"
                | "proxy-apply"
                | "proxy-confirm"
                | "proxy-cancel"
                | "route-save"
                | "route-delete"
                | "route-check"
        ) {
            ensure!(
                semver::Version::parse(&link.version)
                    .is_ok_and(|v| v >= semver::Version::new(0, 3, 0)),
                crate::language::Msg("server.automation.agent_proxy")
            );
        }
        let read = Node::read_only(op);
        if read && op != "service-log-export" {
            let mut reply = link.request(op, data).await?;
            if !d.control || link.operation_protocol < TRAEFIK_PROTOCOL {
                omit_node_routes(op, &mut reply);
            }
            return Ok(reply);
        }
        let mut payload = data.clone();
        if let Some(fields) = payload.as_object_mut() {
            if !read {
                fields.insert(
                    "_arivo_request".into(),
                    json!(crate::trace::Trace::current()),
                );
            }
            // Generic exports require controller access. Service journals
            // keep their narrower permission. Both formats use this viewer.
            if matches!(op, "log-export" | "service-log-export") {
                fields.insert(
                    "_arivo_language".into(),
                    json!(crate::language::current().tag()),
                );
            }
        }
        let reply = link.request(op, &payload).await?;
        if matches!(op, "remove-instance" | "lifecycle")
            && reply["removed"] == true
            && let Some(lineage) = reply["lineage"].as_str()
        {
            let node = id.to_owned();
            let instance = crate::util::field(data, "id").to_owned();
            let lineage = lineage.to_owned();
            if let Err(error) = self
                .db
                .finish_write(move |db| crate::backups::detach_jobs(db, &node, &instance, &lineage))
                .await
            {
                // Removal has already committed. The scheduler checks this
                // identity independently, even after a lost removal reply.
                crate::trace::Trace::failure("backup-schedule", &error);
            }
        }
        Ok(reply)
    }
    fn needs_git_verification(data: &Value) -> bool {
        match data["action"].as_str() {
            Some("save") => data["verify_account"] == true || data["defer_host"] == true,
            Some("confirm-host") => true,
            Some("repositories") => {
                data["private"] == true || data["page"].as_u64().unwrap_or(1) > 1
            }
            _ => false,
        }
    }
    fn check_ssh_version(version: &str, op: &str, data: &Value) -> Result<()> {
        // Earlier 0.20 candidates predate coordinated SSH/Fail2ban trials.
        // Check the current connection again after approval or reconnect.
        if crate::ssh_admin::port_sync(op, data) {
            let required = semver::Version::parse("0.20.0-rc.3")?;
            ensure!(
                semver::Version::parse(version).is_ok_and(|v| v.cmp_precedence(&required).is_ge()),
                crate::language::Msg("server.automation.agent_ssh_sync")
            );
        }
        // Agents from 0.19 recheck the SSH listener before adding restrictions.
        // Keep inspection, alerts and lifting an existing ban available.
        if matches!(op, "ssh-protection-plan" | "ssh-protection-apply") && data["action"] != "unban"
        {
            ensure!(
                Self::at_least(version, (0, 19, 0)),
                crate::language::Msg("server.automation.agent_ssh_ports")
            );
        } else {
            ensure!(
                Self::at_least(version, (0, 18, 0)),
                crate::language::Msg("server.automation.agent_ssh")
            );
        }
        Ok(())
    }
    // Prereleases of a feature version already implement its wire format.
    pub(crate) fn at_least(version: &str, required: (u64, u64, u64)) -> bool {
        semver::Version::parse(version).is_ok_and(|v| (v.major, v.minor, v.patch) >= required)
    }
    fn supports_storage(version: &str) -> bool {
        semver::Version::parse(version).is_ok_and(|v| (v.major, v.minor) >= (0, 10))
    }
    fn allowed(op: &str, control: bool, updates: bool) -> bool {
        if op.starts_with("traefik-")
            || op.starts_with("package-")
            || op.starts_with("compose-")
            || op.starts_with("client-")
            || op.starts_with("ssh-")
            || op.starts_with("linux-account")
            || matches!(op, "dependency-plan" | "personal-preview")
        {
            return control;
        }
        if op == "system-update" {
            return control && updates;
        }
        control || Node::read_only(op)
    }
    pub async fn subscribe(&self, id: &str, services: bool) -> Result<crate::metrics::Feed> {
        self.device(id).await?;
        let link = self.link(id).await?;
        let rx = link.last.subscribe();
        let interest = services.then(|| link.services.subscribe());
        link.send(
            0,
            "live",
            vec![u8::from(link.services.receiver_count() > 0)],
        )?;
        Ok((rx, interest))
    }
    pub async fn log(&self, id: &str, target: &str) -> Result<RemoteLog> {
        let device = self.device(id).await?;
        ensure!(
            target != "server:journal" || device.control,
            crate::language::Msg("server.automation.server_journal")
        );
        let link = self.link(id).await?;
        let sub = link.next_id();
        let (tx, rx) = mpsc::channel(8);
        {
            let mut logs = link.logs.lock().unwrap();
            ensure!(
                logs.len() < 12,
                crate::language::Msg("server.automation.streams")
            );
            logs.insert(sub, tx);
        }
        let reader = RemoteLog {
            language: crate::language::current(),
            link: link.clone(),
            id: sub,
            rx,
        };
        link.send(sub, "start-log", target.as_bytes().to_vec())?;
        Ok(reader)
    }
    pub async fn snapshots(&self) -> Result<Vec<(String, String, Option<Arc<Snapshot>>)>> {
        let devices = self.db.list::<Device>("device:").await?;
        let links = self.links.read().await;
        Ok(devices
            .into_iter()
            .map(|d| {
                let snap = links.get(&d.id).map(|l| l.last.borrow().clone());
                (d.id, d.name, snap)
            })
            .collect())
    }
    pub async fn nodes(&self, node: &Node) -> Result<Value> {
        let mut list = vec![
            json!({"id":"local","local":true,"online":true,"control":true,"updates":true,"workflows":true,
            "version":env!("CARGO_PKG_VERSION"),"broker":node.broker.enabled(),"template_image_tags":true,
            "snapshot":node.metrics.latest.borrow().as_ref()}),
        ];
        let devices = self.db.list::<Device>("device:").await?;
        let links = self.links.read().await;
        for d in devices {
            let l = links.get(&d.id);
            let snap = l.map(|l| l.last.borrow().clone());
            list.push(json!({"id":d.id,"name":d.name,"local":false,"control":d.control,"updates":d.updates,
                "fingerprint":d.fingerprint,"online":l.is_some(),"version":l.map(|l|l.version.clone()),
                "template_image_tags":l.is_some_and(|link|link.operation_protocol >= IMAGE_TAG_PROTOCOL),
                "traefik_routes":l.is_some_and(|link|link.operation_protocol >= TRAEFIK_PROTOCOL),
                "snapshot":snap.as_deref(),"last_seen":snap.as_ref().map(|s|s.ts).filter(|ts|*ts>0).or(d.last_seen)}));
        }
        Ok(Value::Array(list))
    }
    // Only held while publishing the local probe checkpoint. Network
    // measurements never keep an agent's revocation waiting.
    pub(crate) async fn probe_membership(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.admission.lock().await
    }

    // Retire the rule and any outstanding approval in the same commit
    // as the certificate. No operation already in flight is replayed.
    pub(crate) fn deactivate_rules(
        db: &rusqlite::Connection,
        node: &str,
        name: &str,
    ) -> Result<usize> {
        let count = db.execute(
            "UPDATE kv SET v=json_set(v,
            '$.paused',json('true'),'$.since',NULL,'$.pending',NULL,
            '$.generation',COALESCE(json_extract(v,'$.generation'),0)+1,
            '$.former_node',?2,'$.reason',?3,'$.labels',json(?4))
            WHERE k GLOB 'trigger:*' AND json_valid(v) AND json_extract(v,'$.node')=?1
              AND COALESCE(json_extract(v,'$.former_node'),'')=''",
            rusqlite::params![
                node,
                name,
                crate::language::Msg("server.trigger.retired").english(),
                json!({"reason":crate::language::Msg("server.trigger.retired").presentation()})
                    .to_string()
            ],
        )?;
        db.execute(
            "UPDATE kv SET v=json_set(v,'$.state','expired')
            WHERE k GLOB 'receipt:*' AND json_extract(v,'$.state')='pending'
              AND json_extract(v,'$.kind')='trigger' AND json_extract(v,'$.node')=?1",
            [node],
        )?;
        Ok(count)
    }

    pub async fn status(&self) -> Result<Value> {
        let _guard = self.admission.lock().await;
        self.listener_status().await
    }

    // Called with admission locked so invitation redemption, cancellation and
    // registering a new device cannot change the set during confirmation.
    async fn listener_status(&self) -> Result<Value> {
        let address = self.db.load::<SocketAddr>("fleet-address").await?;
        let running = self
            .server
            .lock()
            .await
            .as_ref()
            .is_some_and(|t| !t.is_finished());
        let keys = self
            .db
            .run(|c| {
                let mut query = c.prepare(
                    "SELECT k FROM kv WHERE k GLOB 'device:*'
                 OR (k GLOB 'invite:*' AND json_extract(v,'$.expires')>?) ORDER BY k",
                )?;
                Ok(query
                    .query_map([now()], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await?;
        let servers = keys.iter().filter(|k| k.starts_with("device:")).count();
        let mut online: Vec<_> = self.links.read().await.keys().cloned().collect();
        online.sort_unstable();
        let revision = digest(serde_json::to_vec(&(address, running, &keys, &online))?);
        Ok(json!({
            "listening":running, "port":address.map(|a| a.port()),
            "local_only":address.is_some_and(|a| a.ip().is_loopback()),
            "online":online.len(), "servers":servers, "invitations":keys.len()-servers,
            "revision":revision
        }))
    }

    pub fn invitation(data: &Value) -> Result<(&str, &str, u16)> {
        let name = text(data, "name")?.trim();
        ensure!(
            !name.is_empty() && name.len() <= 80 && !name.chars().any(char::is_control),
            crate::language::Msg("server.automation.node_name")
        );
        let address = text(data, "address")?;
        Ok((name, address, Self::invitation_port(address)?))
    }

    fn invitation_port(address: &str) -> Result<u16> {
        ensure!(
            address.len() <= 320
                && !address.chars().any(|c| c.is_control() || c.is_whitespace())
                && address.parse::<axum::http::uri::Authority>().is_ok()
                && !address.contains(['@', '/', '\\', '#', '?']),
            crate::language::Msg("server.automation.endpoint")
        );
        let parsed = url::Url::parse(&format!("https://{address}"))?;
        ensure!(
            parsed.host().is_some()
                && parsed.path() == "/"
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            crate::language::Msg("server.automation.endpoint")
        );
        let port = parsed
            .port()
            .ok_or(crate::language::Msg("server.automation.port"))?;
        ensure!(
            port >= 1024,
            crate::language::Msg("server.automation.agent_port")
        );
        Ok(port)
    }

    async fn invite(&self, data: Value) -> Result<Value> {
        let _guard = self.admission.lock().await;
        let (name, address, port) = Self::invitation(&data)?;
        let name = name.to_owned();
        if let Some(expected) = data.get("revision") {
            ensure!(
                expected == &self.listener_status().await?["revision"],
                crate::language::Msg("server.automation.invitation_changed")
            );
        }
        let ip = if data["local"] == true {
            "127.0.0.1"
        } else {
            "0.0.0.0"
        };
        let addr = format!("{ip}:{port}").parse()?;
        let mut server = self.server.lock().await;
        let existing = self.db.load::<Authority>("authority").await?;
        let fresh = existing.is_none();
        let a = match existing {
            Some(authority) => authority,
            None => Authority::new()?,
        };
        let start = if server.as_ref().is_some_and(|task| !task.is_finished()) {
            ensure!(
                !fresh && self.db.load::<SocketAddr>("fleet-address").await? == Some(addr),
                crate::language::Msg("server.automation.disable")
            );
            None
        } else {
            Some(self.listener(addr, &a).await?)
        };
        let code = Invitation {
            address: address.to_string(),
            local: data["local"] == true,
            ca: a.ca.cert.clone(),
            secret: random_token(32),
            expires: now() + 600,
        };
        let hash = digest(&code.secret);
        let grant = Pending {
            name,
            control: data["control"] == true,
            updates: data["control"] == true && data["updates"] == true,
            expires: code.expires,
        };
        let result = json!({"code":URL_SAFE_NO_PAD.encode(serde_json::to_vec(&code)?),"expires":code.expires,
                    "fingerprint":digest(&a.ca.cert),"port":port,"local":code.local});
        let save_address = start.is_some();
        let audit = Store::text_writer(
            "agent",
            None,
            crate::language::Msg("server.node_event.agent_invite").into(),
            Value::Null,
        );
        self.db
            .run(move |c| {
                let tx = c.transaction()?;
                tx.execute(
                    "DELETE FROM kv WHERE k LIKE 'invite:%' AND json_extract(v,'$.expires')<=?",
                    [now()],
                )?;
                let n =
                    tx.query_row("SELECT count(*) FROM kv WHERE k LIKE 'invite:%'", [], |r| {
                        r.get::<_, u32>(0)
                    })?;
                ensure!(
                    n < 20,
                    crate::language::Msg("server.automation.invitations")
                );
                if fresh {
                    put(&tx, "authority", &a)?;
                }
                if save_address {
                    put(&tx, "fleet-address", &addr)?;
                }
                put(&tx, &format!("invite:{hash}"), &grant)?;
                audit(&tx)?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        if let Some(listener) = start {
            *server = Some(tokio::spawn(listener));
        }
        Ok(result)
    }

    pub async fn manage(&self, op: &str, data: Value) -> Result<Value> {
        match op {
            "invite" => {
                // Once SQLite starts the commit, an HTTP disconnect must not
                // strand a durable address without its listener.
                let fleet = self.clone();
                tokio::spawn(
                    crate::trace::Trace::current().scope(async move { fleet.invite(data).await }),
                )
                .await?
            }
            "revoke" => {
                let _guard = self.admission.lock().await;
                let id = text(&data, "id")?;
                let device = self.device(id).await?;
                let (count, probes) = self
                    .db
                    .run(move |db| {
                        let tx = db.transaction()?;
                        ensure!(
                            tx.execute(
                                "DELETE FROM kv WHERE k=?1",
                                [format!("device:{}", device.id)]
                            )? == 1,
                            crate::language::Msg("server.automation.access_revoked")
                        );
                        crate::notify::retire_node(&tx,&device.id)?;
                        let count = Self::deactivate_rules(&tx, &device.id, &device.name)?;
                        let probes = tx.execute(
                            "UPDATE kv SET v=json_set(v,'$.paused',json('true'),'$.worker',NULL,
                             '$.former_target',CASE WHEN json_extract(v,'$.node')=?1 THEN ?2 ELSE json_extract(v,'$.former_target') END,
                             '$.former_observer',CASE WHEN json_extract(v,'$.observer')=?1 THEN ?2 ELSE json_extract(v,'$.former_observer') END)
                             WHERE k GLOB 'availability:*' AND json_valid(v)
                                AND (json_extract(v,'$.node')=?1 OR json_extract(v,'$.observer')=?1)",
                            rusqlite::params![device.id, device.name],
                        )?;
                        tx.commit()?;
                        Ok((count, probes))
                    })
                    .await?;
                if let Some(l) = self.links.write().await.remove(id) {
                    l.stop.send_replace(true);
                }
                self.db
                    .record_text(
                        "agent",
                        None,
                        crate::language::Text {
                            key: "server.node_event.agent_revoke",
                            args: json!({"count":count,"probes":probes}),
                        },
                    )
                    .await?;
                Ok(json!(true))
            }
            "disable-fleet" => {
                let _guard = self.admission.lock().await;
                // Older API clients do not send a preview revision.
                if let Some(expected) = data.get("revision") {
                    let current = self.listener_status().await?;
                    ensure!(
                        expected == &current["revision"] && current["listening"] == true,
                        crate::language::Msg("server.automation.refresh")
                    );
                }
                self.db
                    .run(|c| {
                        c.execute(
                            "DELETE FROM kv WHERE k='fleet-address' OR k LIKE 'invite:%'",
                            [],
                        )?;
                        Ok(())
                    })
                    .await?;
                if let Some(task) = self.server.lock().await.take() {
                    task.abort();
                    let _ = task.await;
                }
                for (_, l) in self.links.write().await.drain() {
                    l.stop.send_replace(true);
                }
                self.db
                    .record_text(
                        "agent",
                        None,
                        crate::language::Msg("server.node_event.listener_off"),
                    )
                    .await?;
                Ok(json!(true))
            }
            _ => bail!(
                crate::problem::UNKNOWN_OPERATION
                    .localized(crate::language::Msg("server.account.operation"))
            ),
        }
    }
}

fn denied() -> Status {
    Status::permission_denied(crate::language::Msg("server.node_event.agent_denied").english())
}
fn internal<T>(_: T) -> Status {
    Status::internal(crate::language::Msg("server.node_event.agent_internal").english())
}
#[tonic::async_trait]
impl Service for Fleet {
    type SessionStream = ReceiverStream<std::result::Result<Frame, Status>>;

    async fn enroll(&self, req: Request<Frame>) -> std::result::Result<Response<Frame>, Status> {
        let code = req.into_inner();
        if code.payload.len() > 128 {
            return Err(denied());
        }
        let hash = digest(&code.payload);
        let _admit = self.admission.lock().await;
        let key = format!("invite:{hash}");
        let mut policy = self
            .db
            .load::<Pending>(&key)
            .await
            .map_err(internal)?
            .ok_or_else(denied)?;
        if policy.expires <= now() {
            return Err(denied());
        }
        policy.control &= code.id & 1 != 0;
        policy.updates &= policy.control && code.id & 2 != 0;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let authority = self.authority().await.map_err(internal)?;
        let (identity, fingerprint) =
            Authority::issue(&authority.ca, &format!("agent-{id}.internal"), false)
                .map_err(internal)?;
        let d = Device {
            id: id.clone(),
            name: policy.name,
            control: policy.control,
            updates: policy.updates,
            fingerprint,
            created: now(),
            last_seen: None,
        };
        let result = serde_json::to_vec(&(d.clone(), identity)).map_err(internal)?;
        let name = d.name.clone();
        self.db
            .run(move |c| {
                let tx = c.transaction()?;
                ensure!(
                    tx.execute("DELETE FROM kv WHERE k=?", [key])? == 1,
                    crate::language::Msg("server.automation.used")
                );
                put(&tx, &format!("device:{id}"), &d)?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(internal)?;
        let _ = self
            .db
            .record_text(
                "agent",
                None,
                crate::language::Text {
                    key: "server.node_event.agent_added",
                    args: json!({"name":name}),
                },
            )
            .await;
        Ok(Response::new(Frame {
            kind: "identity".into(),
            payload: result,
            ..Default::default()
        }))
    }

    async fn session(
        &self,
        request: Request<Streaming<Frame>>,
    ) -> std::result::Result<Response<Self::SessionStream>, Status> {
        let certs = request.peer_certs().ok_or_else(denied)?;
        let fp = digest(certs.first().ok_or_else(denied)?);
        let mut incoming = request.into_inner();
        let hello = tokio::time::timeout(Duration::from_secs(8), incoming.message())
            .await
            .map_err(internal)??
            .ok_or_else(denied)?;
        if hello.kind != "hello" || hello.payload.len() > 512 {
            return Err(denied());
        }
        let (id, version): (String, String) =
            serde_json::from_slice(&hello.payload).map_err(internal)?;
        let _admit = self.admission.lock().await;
        if self
            .db
            .load::<SocketAddr>("fleet-address")
            .await
            .map_err(internal)?
            .is_none()
        {
            return Err(denied());
        }
        let d = self.device(&id).await.map_err(|_| denied())?;
        if fp != d.fingerprint {
            return Err(denied());
        }
        let (tx, rx) = mpsc::channel(16);
        let (stop, mut stop_rx) = watch::channel(false);
        let link = Arc::new(Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop,
            logs: Default::default(),
            version,
            operation_protocol: hello.operation_protocol,
        });
        if let Some(old) = self.links.write().await.insert(id.clone(), link.clone()) {
            old.stop.send_replace(true);
        }
        let fleet = self.clone();
        tokio::spawn(async move {
            let _ = fleet
                .db
                .record_text(
                    "agent",
                    None,
                    crate::language::Text {
                        key: "server.node_event.agent_online",
                        args: json!({"name":d.name}),
                    },
                )
                .await;
            let mut heartbeat = tokio::time::interval(Duration::from_secs(8));
            let mut seen = tokio::time::Instant::now();
            loop {
                tokio::select! {
                    _=stop_rx.changed()=>break,
                    _=heartbeat.tick()=>{
                        if seen.elapsed().as_secs()>TIMEOUT{break}
                        if link.last.receiver_count()>0&&link.send(0,"live",vec![u8::from(link.services.receiver_count()>0)]).is_err(){break}
                    }
                    msg=incoming.message()=>{
                        let Ok(Some(frame))=msg else{break};
                        seen=tokio::time::Instant::now();
                        match frame.kind.as_str(){
                            "snapshot"=>{
                                if let Ok(s)=serde_json::from_slice::<Snapshot>(&frame.payload){link.last.send_replace(Arc::new(s));}
                            }
                            "docker-episodes" if frame.id==0=>{
                                let active=fleet.links.read().await.get(&id).is_some_and(|v|Arc::ptr_eq(v,&link));
                                if active && let Ok(write)=crate::docker_events::import_writer(&id,&frame.payload,stop_rx.clone()){
                                    let _=fleet.db.run(write).await;
                                }
                            }
                            "log"=>{
                                if let Ok(row)=serde_json::from_slice::<LogFrame>(&frame.payload){
                                    let mut logs=link.logs.lock().unwrap();
                                    if let Some(tx)=logs.get(&frame.id)&&tx.try_send(Arc::new(row)).is_err(){
                                        logs.remove(&frame.id);
                                        let _=link.send(frame.id,"stop-log",vec![]);
                                    }
                                }
                            }
                            "progress"=>if let Some(tx)=link.replies.lock().await.get(&frame.id){let _=tx.send(frame);},
                            _=>if let Some(tx)=link.replies.lock().await.remove(&frame.id){let _=tx.send(frame);},
                        }
                    }
                }
            }
            link.stop.send_replace(true);
            link.replies.lock().await.clear();
            link.logs.lock().unwrap().clear();
            let mut links = fleet.links.write().await;
            let closed = links.get(&id).is_some_and(|v| Arc::ptr_eq(v, &link));
            if closed {
                links.remove(&id);
            }
            drop(links);
            // Use receipt time on the hub. An agent's clock may be skewed.
            let last_seen = now().saturating_sub(seen.elapsed().as_secs() as i64);
            if closed && last_seen > 0 {
                let key = format!("device:{id}");
                let _=fleet.db.run(move|db|{
                    db.execute("UPDATE kv SET v=json_set(v,'$.last_seen',?1) WHERE k=?2 AND coalesce(json_extract(v,'$.last_seen'),0)<?1",rusqlite::params![last_seen,key])?;
                    Ok(())
                }).await;
            }
            let _ = fleet
                .db
                .record_text(
                    "agent",
                    None,
                    crate::language::Text {
                        key: "server.node_event.agent_lost",
                        args: json!({"name":d.name}),
                    },
                )
                .await;
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

fn endpoint(address: &str, ca: &str, identity: Option<&IdentityFiles>) -> Result<Endpoint> {
    let mut tls = ClientTlsConfig::new()
        .domain_name(HUB_NAME)
        .ca_certificate(Certificate::from_pem(ca));
    if let Some(client) = identity {
        tls = tls.identity(Identity::from_pem(&client.cert, &client.key))
    }
    let uri = format!("https://{address}");
    Ok(Endpoint::from_shared(uri)?
        .connect_timeout(Duration::from_secs(10))
        .http2_keep_alive_interval(Duration::from_secs(15))
        .keep_alive_timeout(Duration::from_secs(8))
        .tls_config(tls)?)
}
const JOIN_TIMEOUT: Duration = Duration::from_secs(10);

fn join_tcp_error(code: &Invitation, error: std::io::ErrorKind) -> anyhow::Error {
    use std::io::ErrorKind;
    let key = match (error, code.local) {
        (ErrorKind::TimedOut, true) => "server.join.timeout_local",
        (ErrorKind::TimedOut, false) => "server.join.timeout_remote",
        (ErrorKind::ConnectionRefused, true) => "server.join.refused_local",
        (ErrorKind::ConnectionRefused, false) => "server.join.refused_remote",
        (_, true) => "server.join.failed_local",
        (_, false) => "server.join.failed_remote",
    };
    let mut args = json!({"address":code.address});
    if error == ErrorKind::TimedOut {
        args["seconds"] = json!(JOIN_TIMEOUT.as_secs())
    }
    crate::language::Text { key, args }.into()
}

async fn join_channel(code: &Invitation) -> Result<tonic::transport::Channel> {
    use hyper_util::client::legacy::connect::{HttpConnector, dns::Name};
    use std::{error::Error as _, io::ErrorKind};
    use tower::{ServiceExt, service_fn};

    let address = &code.address;
    let endpoint = endpoint(address, &code.ca, None)
        .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.automation.invite_tls")))?;
    let addresses: Vec<_> = tokio::time::timeout(JOIN_TIMEOUT, tokio::net::lookup_host(address))
        .await
        .map_err(|_| crate::language::Text {
            key: "server.join.dns_timeout",
            args: json!({"address":address}),
        })?
        .map_err(|_| crate::language::Text {
            key: "server.join.dns",
            args: json!({"address":address}),
        })?
        .collect();
    ensure!(
        !addresses.is_empty(),
        crate::language::Text {
            key: "server.join.dns_none",
            args: json!({"address":address})
        }
    );
    // Keep the normal IPv4/IPv6 fallback. Hand the *same* TCP stream to
    // tonic's TLS connector, without a second probe or enrolment attempt.
    let mut tcp = HttpConnector::new_with_resolver(service_fn(move |_: Name| {
        std::future::ready(Ok::<_, std::io::Error>(addresses.clone().into_iter()))
    }));
    tcp.enforce_http(false);
    tcp.set_nodelay(true);
    tcp.set_connect_timeout(Some(JOIN_TIMEOUT));
    let stream = tokio::time::timeout(JOIN_TIMEOUT, tcp.oneshot(endpoint.uri().clone()))
        .await
        .map_err(|_| join_tcp_error(code, ErrorKind::TimedOut))?
        .map_err(|e| {
            join_tcp_error(
                code,
                e.source()
                    .and_then(|e| e.downcast_ref::<std::io::Error>())
                    .map_or(ErrorKind::Other, std::io::Error::kind),
            )
        })?;
    let mut once = Some(stream);
    let connector = service_fn(move |_| {
        std::future::ready(
            once.take()
                .ok_or_else(|| std::io::Error::from(ErrorKind::NotConnected)),
        )
    });
    endpoint
        .connect_with_connector(connector)
        .await
        .map_err(|_| {
            crate::language::Text {
                key: "server.join.tls",
                args: json!({"address":address}),
            }
            .into()
        })
}

async fn enroll(code: Invitation, control: bool, updates: bool) -> Result<AgentConfig> {
    ensure!(
        code.expires > now(),
        crate::language::Msg("server.automation.invite_expired")
    );
    let channel = join_channel(&code).await?;
    ensure!(
        code.expires > now(),
        crate::language::Msg("server.automation.invite_expired")
    );
    let mut client = FleetClient::new(channel);
    let response = client
        .enroll(Frame {
            id: u64::from(control) + 2 * u64::from(updates),
            kind: "enroll".into(),
            payload: code.secret.into_bytes(),
            expires_at: code.expires,
            ..Default::default()
        })
        .await
        .map_err(|status| match status.code() {
            tonic::Code::PermissionDenied | tonic::Code::Unauthenticated => {
                anyhow::anyhow!(crate::language::Msg("server.automation.invite_unavailable"))
            }
            _ => anyhow::anyhow!(crate::language::Msg("server.automation.not_confirmed")),
        })?
        .into_inner();
    let (device, identity): (Device, IdentityFiles) = serde_json::from_slice(&response.payload)
        .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.automation.registration")))?;
    Ok(AgentConfig {
        address: code.address,
        ca: code.ca,
        id: device.id,
        identity,
        control: control && device.control,
        updates: updates && device.updates,
    })
}

pub async fn join(
    home: &Path,
    control: bool,
    updates: bool,
    confirm: bool,
    replace: bool,
) -> Result<()> {
    use std::io::{BufRead, IsTerminal};
    if crate::install::root() && home == Path::new("/var/lib/arivo") {
        ensure!(
            std::fs::read_to_string("/etc/arivo/role")?.trim() == "agent",
            crate::language::Msg("server.automation.agent_node")
        );
        let mut c = std::process::Command::new("/usr/sbin/runuser");
        c.env("ARIVO_LANGUAGE", crate::language::current().tag());
        c.args(["-u", "arivo", "--", "/usr/local/bin/arivo", "join"]);
        if control {
            c.arg("--control");
        }
        if updates {
            c.arg("--updates");
        }
        if confirm {
            c.arg("--yes");
        }
        if replace {
            c.arg("--replace");
        }
        ensure!(
            c.status()?.success(),
            crate::language::Msg("server.automation.agent_connect")
        );
        ensure!(
            std::process::Command::new("/usr/bin/systemctl")
                .args(["enable", "arivo-agent.service"])
                .status()?
                .success(),
            crate::language::Msg("server.automation.agent_start")
        );
        ensure!(
            std::process::Command::new("/usr/bin/systemctl")
                .args(["restart", "arivo-agent.service"])
                .status()?
                .success(),
            crate::language::Msg("server.automation.agent_restart")
        );
        return Ok(());
    }
    let file = home.join("agent.json");
    ensure!(
        replace || !file.exists(),
        crate::language::Msg("server.automation.replace")
    );
    eprint!("{} ", crate::language::Msg("server.join.prompt"));
    let mut input = std::io::stdin().lock().lines();
    let line = input
        .next()
        .ok_or(crate::language::Msg("server.automation.invitation"))??;
    ensure!(
        line.len() < 8192,
        crate::language::Msg("server.automation.invite_size")
    );
    let invitation: Invitation = URL_SAFE_NO_PAD
        .decode(line.trim())
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or(crate::language::Msg("server.automation.invite_invalid"))?;
    Fleet::invitation_port(&invitation.address)?;
    eprintln!(
        "{}  {}\n{}  {}",
        crate::language::Msg("server.join.panel"),
        invitation.address,
        crate::language::Msg("server.join.identity"),
        digest(&invitation.ca)
    );
    if !confirm {
        ensure!(
            std::io::stdin().is_terminal(),
            crate::language::Msg("server.automation.fingerprint")
        );
        eprint!("{} ", crate::language::Msg("server.join.ask"));
        ensure!(
            matches!(
                input
                    .next()
                    .ok_or(crate::language::Msg("server.automation.confirmation"))??
                    .trim(),
                "y" | "yes" | "да"
            ),
            crate::language::Msg("server.automation.cancelled")
        );
    }
    drop(input);
    let cfg = enroll(invitation, control, updates).await?;
    write_atomic(&file, serde_json::to_vec(&cfg)?, 0o600)?;
    crate::util::print_line(if cfg.control {
        crate::language::Msg("server.join.control")
    } else {
        crate::language::Msg("server.join.observe")
    })?;
    Ok(())
}

pub async fn run_agent(node: Node) -> Result<()> {
    let cfg: AgentConfig = serde_json::from_slice(
        &std::fs::read(node.home.join("agent.json"))
            .map_err(|e| crate::language::Msg("server.automation.join").because(e))?,
    )?;
    let mut delay = 1;
    loop {
        let connected = tokio::time::Instant::now();
        if session(&node, &cfg).await.is_err() {
            eprintln!(
                "{}",
                crate::language::Text {
                    key: "server.join.retry",
                    args: json!({"delay":delay})
                }
            )
        }
        if node.home.as_path() == Path::new("/var/lib/arivo") {
            let _ = std::fs::remove_file("/run/arivo/connected");
        }
        if connected.elapsed().as_secs() > 60 {
            delay = 1
        }
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(60);
    }
}
struct ReaderTasks(HashMap<u64, tokio::task::JoinHandle<()>>);
impl Drop for ReaderTasks {
    fn drop(&mut self) {
        for (_, handle) in self.0.drain() {
            handle.abort();
        }
    }
}
async fn send_snapshot(
    node: &Node,
    tx: &mpsc::Sender<Frame>,
    reported: &mut Option<(u64, u64)>,
) -> Result<()> {
    let s = node.metrics.latest.borrow().clone();
    tx.send(Frame {
        kind: "snapshot".into(),
        payload: serde_json::to_vec(s.as_ref())?,
        ..Default::default()
    })
    .await?;
    // The hub does not acknowledge the write. Retry at the next inventory
    // and send any later episode change on the next ordinary heartbeat.
    let inventory = s.inventory_version;
    if *reported
        == Some((
            inventory,
            node.services.episode_version.load(Ordering::Acquire),
        ))
    {
        return Ok(());
    }
    // Read the revision and the saved rows together. A failed read is retried
    // on the next heartbeat. A new session always sends the saved state.
    let version = node.services.episode_version.clone();
    let Ok((revision, rows)) = node
        .db
        .run(move |db| {
            use crate::docker_events::{EPISODES, Episode};
            Ok((
                version.load(Ordering::Acquire),
                crate::store::get::<Vec<Episode>>(db, EPISODES)?,
            ))
        })
        .await
    else {
        return Ok(());
    };
    if let Some(rows) = rows {
        tx.send(Frame {
            kind: "docker-episodes".into(),
            payload: serde_json::to_vec(&rows)?,
            ..Default::default()
        })
        .await?;
    }
    *reported = Some((inventory, revision));
    Ok(())
}

async fn session(node: &Node, cfg: &AgentConfig) -> Result<()> {
    let conn = endpoint(&cfg.address, &cfg.ca, Some(&cfg.identity))?
        .connect()
        .await?;
    let mut client = FleetClient::new(conn)
        .max_decoding_message_size(LIMIT + 512)
        .max_encoding_message_size(LIMIT + 512);
    let (tx, rx) = mpsc::channel(16);
    tx.send(Frame {
        kind: "hello".into(),
        payload: serde_json::to_vec(&(&cfg.id, env!("CARGO_PKG_VERSION")))?,
        operation_protocol: OPERATION_PROTOCOL,
        ..Default::default()
    })
    .await?;
    let mut inbound = client.session(ReceiverStream::new(rx)).await?.into_inner();
    if node.home.as_path() == Path::new("/var/lib/arivo") {
        write_atomic(Path::new("/run/arivo/connected"), now().to_string(), 0o600)?;
    }
    let mut reported_episodes = None;
    let mut live: Option<crate::metrics::Feed> = None;
    let mut expires = 0;
    let mut next = tokio::time::Instant::now();
    let tunnel = Tunnel::default();
    let mut tasks = ReaderTasks(HashMap::new());
    let readers = &mut tasks.0;
    let permits = Arc::new(tokio::sync::Semaphore::new(8));
    // Keep service measurements out of the write/backup admission pool.
    // The hub schedules at most four concurrent samples per observer.
    let probe_readers = Arc::new(tokio::sync::Semaphore::new(6));
    let _ = node
        .db
        .record_text(
            "agent",
            None,
            crate::language::Msg("server.node_event.connected"),
        )
        .await;
    loop {
        tokio::select! {
            _=tokio::time::sleep_until(next)=>{
                if expires<=now(){live=None;}
                send_snapshot(node, &tx, &mut reported_episodes).await?;
                next=tokio::time::Instant::now()+Duration::from_secs(if live.is_some(){2}else{10});
            }
            msg=inbound.message()=>{
                let Some(f)=msg? else{break};
                let id=f.id;
                if f.expires_at<now()||f.expires_at>now()+45{
                    tx.send(Frame::rejection(id,&crate::language::Msg("server.join.stale").into())).await?;
                    continue;
                }
                if f.kind=="live"{
                    expires=now()+14;
                    let all = f.payload.first()==Some(&1);
                    if live.as_ref().is_none_or(|(_,interest)|interest.is_some()!=all) {
                        live=Some(node.metrics.subscribe(all));
                        next=tokio::time::Instant::now();
                    }
                    continue
                }
                if f.kind=="stop-log"{if let Some(task)=readers.remove(&id){task.abort()}continue}
                if f.kind=="start-log"{
                    let target=String::from_utf8(f.payload)?;
                    readers.retain(|_,r|!r.is_finished());
                    let source=node.clone();let channel=tx.clone();
                    if readers.len()>=12{continue}
                    let control = cfg.control;
                    readers.insert(id,tokio::spawn(async move{
                        let sub=async{
                            let reader=if target=="server:journal" {
                                ensure!(control,crate::language::Msg("server.agent.observe"));
                                target.clone()
                            } else {
                                source.log_target(&target).await?
                            };
                            source.logs.subscribe(&source.broker,&reader).await
                        }.await;
                        let mut end=LogFrame::end();
                        if let Ok(mut reader)=sub{
                            while let Some(row)=reader.next().await{
                                let packet=Frame{id,kind:"log".into(),payload:serde_json::to_vec(row.as_ref()).unwrap_or_default(),..Default::default()};
                                if channel.send(packet).await.is_err(){return}
                            }
                        } else if let Err(error)=sub {
                            end=LogFrame::failure(&error);
                        }
                        let _=channel.send(Frame{id,kind:"log".into(),payload:serde_json::to_vec(&end).unwrap(),..Default::default()}).await;
                    }));
                    continue
                }
                if !Fleet::allowed(&f.kind,cfg.control,cfg.updates){
                    tx.send(Frame::rejection(id, &crate::language::Msg("server.agent.denied").into())).await?;continue
                }
                let pool=if matches!(f.kind.as_str(),"monitor-sites"|"monitor-observe"){&probe_readers}else{&permits};
                let Ok(permit)=pool.clone().try_acquire_owned()else{
                    tx.send(Frame::rejection(id, &crate::problem::Busy::Node.into())).await?;continue
                };
                let node=node.clone();let tx=tx.clone();let tunnel=tunnel.clone();
                let control=cfg.control;
                tokio::spawn(async move{
                    let _permit=permit;
                    let result=match serde_json::from_slice::<Value>(&f.payload){
                        Ok(mut data)=>{
                            let trace=data.as_object_mut().and_then(|o|o.remove("_arivo_request"))
                              .and_then(|s|serde_json::from_value::<crate::trace::Trace>(s).ok()).unwrap_or_default();
                            if f.kind=="transfer-data"{
                                trace.scope(tunnel.dispatch(&node,data)).await
                            }else if f.kind=="transfer-source" {
                                // This frame is checked against the agent's own control grant above.
                                match crate::placement::checked_source(&node,crate::util::field(&data,"id")).await {
                                    Ok(item)=>serde_json::to_value(&item).map(|mut value| {
                                        if item.config.port == 0 { value["worker_checked"]=json!(true); }
                                        value
                                    }).map_err(Into::into),
                                    Err(e)=>Err(e)
                                }
                            }else if f.kind=="care-receipt"{
                                node.care_receipt(&data).await
                            }else{
                                let work=trace.scope(node.call(&f.kind,data));
                                tokio::pin!(work);
                                loop {
                                    tokio::select! {
                                        result=&mut work=>break result,
                                        _=tokio::time::sleep(Duration::from_secs(60)),if f.accept_progress && f.kind=="deploy"=>{
                                            let _=tx.try_send(Frame{id,kind:"progress".into(),..Default::default()});
                                        }
                                    }
                                }
                            }
                        },
                        Err(e)=>Err(e.into()),
                    };
                    let reply=match result{
                        Ok(mut v)=>{
                            if !control { omit_node_routes(&f.kind, &mut v); }
                            Frame{id,kind:"result".into(),payload:serde_json::to_vec(&v).unwrap_or_default(),..Default::default()}
                        },
                        Err(e) if e.is::<MissingMutationReply>()=>Frame{id,kind:"unknown".into(),error_code:crate::problem::code(&e).into(),..Default::default()},
                        Err(e)=>Frame::rejection(id,&e),
                    };
                    let _=tx.send(reply).await;
                });
            }
        }
    }
    drop(tasks);
    bail!(crate::language::Msg("server.automation.connection_lost"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_transfer_source_may_only_copy_settings_without_worker_verification_for_web_apps()
    -> Result<()> {
        let item = crate::deploy::Deployment {
            config: serde_json::from_value(
                json!({"method":"docker","project":"site","instance":"prod","source":"app:stable"}),
            )?,
            runtime: Default::default(),
        };
        let mut input = json!(item);
        for running in [false, true] {
            input["runtime"]["running"] = json!(running);
            assert!(Fleet::decode_transfer_source(input.clone(), "site:prod").is_err());
        }
        input["worker_checked"] = json!(true);
        Fleet::decode_transfer_source(input.clone(), "site:prod")?;
        input["worker_checked"] = Value::Null;
        input["config"]["port"] = json!(8080);
        Fleet::decode_transfer_source(input, "site:prod")?;
        Ok(())
    }

    #[test]
    fn ssh_sync_rechecks_the_current_agent_for_both_plans() -> Result<()> {
        for suffix in ["plan", "apply"] {
            for (path, data) in [
                ("ssh-config", json!({"sync_protection":true})),
                ("ssh-protection", json!({"action":"sync-port"})),
            ] {
                let op = format!("{path}-{suffix}");
                for version in ["", "0.19.0-rc.1", "0.20.0-rc.2", "0.20.0-rc.2+local"] {
                    let error = Fleet::check_ssh_version(version, &op, &data).unwrap_err();
                    assert_eq!(
                        crate::problem::presentation(&error).unwrap().key,
                        "server.automation.agent_ssh_sync"
                    );
                }
                for version in ["0.20.0-rc.3", "0.20.0-rc.10", "0.20.0", "0.21.0-rc.1"] {
                    Fleet::check_ssh_version(version, &op, &data)?;
                }
                Fleet::check_ssh_version("0.20.0-rc.2", &op, &json!({}))?;
            }
        }
        Ok(())
    }

    #[test]
    fn legacy_jail_keeps_inspection_and_unban_without_new_restrictions() -> Result<()> {
        let old = "0.18.1-rc.2";
        for op in ["ssh-protection", "ssh-protection-sample"] {
            Fleet::check_ssh_version(old, op, &json!({}))?;
        }
        for op in ["ssh-protection-plan", "ssh-protection-apply"] {
            Fleet::check_ssh_version(old, op, &json!({"action":"unban"}))?;
            for action in ["ban", "rule"] {
                let input = json!({"action":action});
                let error = Fleet::check_ssh_version(old, op, &input).unwrap_err();
                assert_eq!(
                    crate::problem::presentation(&error).unwrap().key,
                    "server.automation.agent_ssh_ports"
                );
                Fleet::check_ssh_version("0.19.0-rc.1", op, &input)?;
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn service_guards_follow_the_active_link_after_a_downgrade() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let server = "fixture";
        db.save(
            &format!("device:{server}"),
            &Device {
                id: server.into(),
                name: "Fixture".into(),
                fingerprint: "fixture".into(),
                control: true,
                updates: false,
                created: 1,
                last_seen: None,
            },
        )
        .await?;
        let fleet = Fleet::new(db);
        // Same node, same operation protocol. The older binary ignores
        // service preconditions even though it understands the action.
        for version in ["0.19.0-rc.1", "0.18.1-rc.2", "unknown"] {
            let (tx, mut requests) = mpsc::channel(2);
            let link = Arc::new(Link {
                tx,
                id: AtomicU64::new(1),
                replies: Default::default(),
                last: watch::channel(Arc::new(Snapshot::default())).0,
                services: watch::channel(()).0,
                stop: watch::channel(false).0,
                logs: Default::default(),
                version: version.into(),
                operation_protocol: OPERATION_PROTOCOL,
            });
            fleet
                .links
                .write()
                .await
                .insert(server.into(), link.clone());
            let id = "docker:worker";
            let hash = "a".repeat(64);
            for (op, data, guarded) in [
                (
                    "service-control",
                    json!({"id":id,"action":"stop","container":hash}),
                    true,
                ),
                ("service-restart", json!({"id":id,"phase":"running"}), true),
                (
                    "service-config",
                    json!({"id":id,"container":hash,"monitor":true}),
                    true,
                ),
                (
                    "service-config",
                    json!({"id":"systemd:app.service","expected_access":"view","restart":true}),
                    true,
                ),
                (
                    "service-log-export",
                    json!({"target":id,"container":hash,"lines":50}),
                    true,
                ),
                (
                    "service-log-read",
                    json!({"id":id,"container":hash,"period":60}),
                    true,
                ),
                ("service-log-read", json!({"id":id}), true),
                (
                    "service-control",
                    json!({"id":id,"action":"check","project":true}),
                    false,
                ),
                ("service-restart", json!({"id":id}), false),
                ("service-config", json!({"id":id,"monitor":true}), false),
                ("service-log-export", json!({"target":id,"lines":50}), false),
            ] {
                let call = fleet.call(server, op, &data);
                tokio::pin!(call);
                let frame = tokio::select! {
                    frame = requests.recv() => frame.unwrap().unwrap(),
                    result = &mut call => {
                        assert!(guarded && version != "0.19.0-rc.1");
                        let error = result.unwrap_err();
                        assert_eq!(crate::problem::presentation(&error).unwrap().key,
                            "server.automation.agent_service_guard");
                        assert!(requests.try_recv().is_err());
                        continue;
                    }
                };
                assert!(
                    !guarded || version == "0.19.0-rc.1",
                    "{version} received {op}"
                );
                assert_eq!(frame.kind, op);
                let sent: Value = serde_json::from_slice(&frame.payload)?;
                for (key, value) in data.as_object().unwrap() {
                    assert_eq!(&sent[key], value);
                }
                link.replies
                    .lock()
                    .await
                    .get(&frame.id)
                    .unwrap()
                    .send_replace(Frame {
                        id: frame.id,
                        kind: "result".into(),
                        payload: b"true".to_vec(),
                        ..Default::default()
                    });
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(2), call).await??,
                    true
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn image_tags_and_routes_require_the_live_operation_protocol_after_reconnect()
    -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let id = "image-agent";
        db.save(
            &format!("device:{id}"),
            &Device {
                id: id.into(),
                name: id.into(),
                fingerprint: id.into(),
                control: true,
                updates: false,
                created: 1,
                last_seen: None,
            },
        )
        .await?;
        let fleet = Fleet::new(db);
        for protocol in [TRAEFIK_PROTOCOL, IMAGE_TAG_PROTOCOL, 2, 0] {
            let (tx, mut requests) = mpsc::channel(2);
            let link = Arc::new(Link {
                tx,
                id: AtomicU64::new(1),
                replies: Default::default(),
                last: watch::channel(Arc::new(Snapshot::default())).0,
                services: watch::channel(()).0,
                stop: watch::channel(false).0,
                logs: Default::default(),
                version: env!("CARGO_PKG_VERSION").into(),
                operation_protocol: protocol,
            });
            fleet.links.write().await.insert(id.into(), link.clone());
            assert_eq!(
                fleet.supports_image_tags(id).await?,
                protocol >= IMAGE_TAG_PROTOCOL
            );
            if protocol < TRAEFIK_PROTOCOL {
                for op in [
                    "traefik-routes",
                    "traefik-plan",
                    "traefik-apply",
                    "traefik-dashboard",
                    "traefik-dashboard-set",
                    "traefik-result",
                ] {
                    let reply = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        fleet.call(id, op, &json!({})),
                    )
                    .await?;
                    let error = reply.unwrap_err();
                    assert_eq!(
                        crate::problem::presentation(&error).unwrap().key,
                        "server.automation.agent_traefik"
                    );
                    assert!(requests.try_recv().is_err(), "an older agent received {op}");
                }
            }
            for (op, data, tagged) in [
                ("preview", json!({"config":{"image_tag":"latest"}}), true),
                ("deploy", json!({"config":{"image_tag":"1.2.3"}}), true),
                (
                    "template-plan",
                    json!({"id":"shop:prod","image_tag":"1.2.4"}),
                    true,
                ),
                (
                    "template-plan",
                    json!({"id":"shop:prod","review_expires":99}),
                    true,
                ),
                (
                    "template-apply",
                    json!({"id":"shop:prod","image_tag":"1.2.4"}),
                    true,
                ),
                (
                    "template-apply",
                    json!({"approval":{"unknown_version":true}}),
                    true,
                ),
                ("preview", json!({"config":{"template":"it-tools"}}), false),
                ("template-plan", json!({"id":"shop:prod"}), false),
            ] {
                let call = fleet.call(id, op, &data);
                tokio::pin!(call);
                let frame = tokio::select! {
                    frame = requests.recv() => frame.unwrap().unwrap(),
                    result = &mut call => {
                        assert!(tagged && protocol < IMAGE_TAG_PROTOCOL);
                        let error = result.unwrap_err();
                        assert_eq!(crate::problem::presentation(&error).unwrap().key, IMAGE_TAG_UPGRADE.0);
                        assert!(requests.try_recv().is_err());
                        continue;
                    }
                };
                assert!(
                    !tagged || protocol >= IMAGE_TAG_PROTOCOL,
                    "older agent received {op}"
                );
                assert_eq!(frame.kind, op);
                let sent: Value = serde_json::from_slice(&frame.payload)?;
                for (key, value) in data.as_object().unwrap() {
                    assert_eq!(&sent[key], value);
                }
                link.replies
                    .lock()
                    .await
                    .get(&frame.id)
                    .unwrap()
                    .send_replace(Frame {
                        id: frame.id,
                        kind: "result".into(),
                        payload: b"true".to_vec(),
                        ..Default::default()
                    });
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(2), call).await??,
                    true
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn direct_binding_flags_never_reach_a_legacy_link_but_owner_ui_stays_compatible()
    -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let server = "fixture";
        db.save(
            &format!("device:{server}"),
            &Device {
                id: server.into(),
                name: "Fixture".into(),
                fingerprint: "fixture".into(),
                control: true,
                updates: false,
                created: 1,
                last_seen: None,
            },
        )
        .await?;
        let fleet = Fleet::new(db);
        for (version, protocol) in [
            ("0.17.0", 0),
            ("unknown", 0),
            ("0.18.0-rc.1", 0),
            ("0.18.0-rc.2", 0),
            ("0.18.1-rc.1", 1),
        ] {
            let (tx, mut requests) = mpsc::channel(2);
            let link = Arc::new(Link {
                tx,
                id: AtomicU64::new(1),
                replies: Default::default(),
                last: watch::channel(Arc::new(Snapshot::default())).0,
                services: watch::channel(()).0,
                stop: watch::channel(false).0,
                logs: Default::default(),
                version: version.into(),
                operation_protocol: protocol,
            });
            fleet
                .links
                .write()
                .await
                .insert(server.into(), link.clone());
            let mut query = json!({"id":"shop:prod","publish":0,"request_id":uuid::Uuid::new_v4()});
            for action in ["package-configure", "package-configure-plan"] {
                let refusal = tokio::time::timeout(
                    Duration::from_secs(2),
                    fleet.call(server, action, &json!({})),
                )
                .await?
                .unwrap_err();
                assert!(refusal.to_string().contains("dpkg-recovery"));
                assert!(
                    requests.try_recv().is_err(),
                    "legacy link received {action}"
                );
            }
            if protocol == 1 {
                continue;
            }
            for action in [
                "package-install",
                "package-upgrade",
                "cleanup-preview",
                "cleanup-run",
            ] {
                let refusal = tokio::time::timeout(
                    Duration::from_secs(2),
                    fleet.call(server, action, &json!({"cursor":"next"})),
                )
                .await?
                .unwrap_err();
                let expected = if action.starts_with("package-") {
                    "server.automation.agent_packages"
                } else {
                    "server.automation.agent_cleanup"
                };
                assert_eq!(
                    crate::problem::presentation(&refusal).unwrap().key,
                    expected
                );
                assert!(refusal.to_string().contains("Update the agent"));
                assert!(
                    requests.try_recv().is_err(),
                    "legacy link received {action}"
                );
            }
            for action in [
                "backup-create",
                "backup-verify",
                "backup-trim",
                "backup-refresh",
                "backup-save",
            ] {
                let refusal = tokio::time::timeout(
                    Duration::from_secs(2),
                    fleet.call(server, action, &query),
                )
                .await?
                .unwrap_err();
                assert_eq!(refusal.to_string(), crate::backups::UPGRADE.to_string());
                assert!(
                    requests.try_recv().is_err(),
                    "an old agent received {action}"
                );
            }
            if version == "0.18.0-rc.2" {
                // The original rc.2 already supports the checks below.
                continue;
            }
            for (action, input) in [
                ("save-cleanup", json!({"expected_revision":"","policy":{}})),
                ("save-cleanup", json!({"policy":{"server":{"journal":14}}})),
                ("cleanup-preview", json!({"policy":{"mode":"report"}})),
            ] {
                let refusal = tokio::time::timeout(
                    Duration::from_secs(2),
                    fleet.call(server, action, &input),
                )
                .await?
                .unwrap_err();
                assert_eq!(
                    crate::problem::presentation(&refusal).unwrap().key,
                    "server.automation.agent_rules"
                );
                assert!(refusal.to_string().contains("cleanup rules"));
                assert!(requests.try_recv().is_err());
            }
            for action in ["docker-logs", "preview", "deploy"] {
                let input = json!({"id":"docker:worker","config":{"log_rotation":{"size_mib":7,"files":4}}});
                let refusal = tokio::time::timeout(
                    Duration::from_secs(2),
                    fleet.call(server, action, &input),
                )
                .await?
                .unwrap_err();
                assert!(refusal.to_string().contains("0.18.0-rc.2"));
                assert!(requests.try_recv().is_err());
            }
            if version != "0.18.0-rc.1" {
                for (field, input) in [
                    ("direct_running", json!(false)),
                    ("direct_running", json!(true)),
                    ("direct_running", Value::Null),
                    ("expected_config", json!("")),
                    ("expected_config", Value::Null),
                    ("expected_config", json!("a".repeat(64))),
                ] {
                    let mut guarded = query.clone();
                    guarded[field] = input;
                    let refusal = tokio::time::timeout(
                        Duration::from_secs(2),
                        fleet.call(server, "bind-domains", &guarded),
                    )
                    .await?
                    .unwrap_err();
                    assert!(refusal.to_string().contains("0.18.0"));
                    assert!(
                        requests.try_recv().is_err(),
                        "an old agent received a state guard"
                    );
                }
            } else {
                query["expected_config"] = json!("a".repeat(64));
                query["direct_running"] = json!(false);
            }
            let call = fleet.call(server, "bind-domains", &query);
            tokio::pin!(call);
            let frame = tokio::select! {
                request=requests.recv()=>request.unwrap().unwrap(),
                reply=&mut call=>panic!("wire request was lost: {reply:?}"),
            };
            assert_eq!(frame.kind, "bind-domains");
            let sent: Value = serde_json::from_slice(&frame.payload)?;
            assert_eq!(sent.get("expected_config"), query.get("expected_config"));
            assert_eq!(sent.get("direct_running"), query.get("direct_running"));
            link.replies
                .lock()
                .await
                .get(&frame.id)
                .unwrap()
                .send_replace(Frame {
                    id: frame.id,
                    kind: "result".into(),
                    payload: b"true".to_vec(),
                    ..Default::default()
                });
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), call).await??,
                true
            );
        }
        Ok(())
    }

    #[test]
    fn observation_keeps_existing_fields_without_editor_names_or_edges() {
        let mut proxy = json!({"engine":"traefik","routes":[],"route_domains":{"vpn.test":"host"},"dashboard":true});
        omit_node_routes("proxy", &mut proxy);
        assert_eq!(proxy, json!({"engine":"traefik","routes":[]}));
        let mut graph = json!({"objects":{"app":{},"service":{}},"route_objects":{"private":{}},
            "links":[{"from":"app","to":"service"},{"from":"service","to":"private"},{"from":"private","to":"app"}]});
        omit_node_routes("monitor-infrastructure", &mut graph);
        assert_eq!(
            graph,
            json!({"objects":{"app":{},"service":{}},"links":[{"from":"app","to":"service"}]})
        );
    }

    #[tokio::test]
    async fn only_lost_mutation_replies_are_uncertain() -> Result<()> {
        let (tx, mut requests) = mpsc::channel(2);
        let link = Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop: watch::channel(false).0,
            logs: Default::default(),
            version: env!("CARGO_PKG_VERSION").into(),
            operation_protocol: OPERATION_PROTOCOL,
        };
        for (operation, kind, unknown) in [
            ("deploy", "drop", true),
            ("lifecycle", "drop", true),
            ("service-restart", "unknown", true),
            ("backup-create", "unknown", true),
            ("backup-verify", "drop", true),
            ("backup-trim", "drop", true),
            ("traefik-apply", "drop", true),
            ("traefik-apply", "result", true),
            ("traefik-apply", "null", true),
            ("traefik-dashboard-set", "drop", true),
            ("traefik-dashboard-set", "result", true),
            ("traefik-apply", "error", false),
            ("traefik-dashboard-set", "error", false),
            ("traefik-dashboard", "drop", false),
            ("traefik-plan", "drop", false),
            ("traefik-result", "drop", false),
            ("package-configure", "drop", true),
            ("package-configure", "error", false),
            ("package-configure-plan", "drop", false),
            ("ssh-config-plan", "drop", false),
            ("ssh-protection-plan", "drop", false),
            ("ssh-protection-apply", "drop", true),
            ("ssh-config-apply", "drop", true),
            ("ssh-mfa-confirm", "unknown", true),
            ("ssh-config-revert", "drop", true),
            ("ssh-config-confirm", "error", false),
            ("backup-status", "drop", false),
            ("bind-domains", "result", true),
            ("preview", "drop", false),
            ("projects", "drop", false),
            ("deploy", "error", false),
            ("service-control", "drop", false),
        ] {
            let body = json!({"action":"check"});
            let work = link.request(operation, &body);
            tokio::pin!(work);
            let accepted = tokio::select! {
                sent=requests.recv()=>sent.unwrap().unwrap(),
                result=&mut work=>panic!("completed before send: {result:?}"),
            };
            let answer = link.replies.lock().await.remove(&accepted.id).unwrap();
            if kind != "drop" {
                answer.send_replace(Frame {
                    id: accepted.id,
                    kind: if kind == "null" { "result" } else { kind }.into(),
                    payload: if kind == "null" {
                        b"null".to_vec()
                    } else {
                        b"explicit refusal".to_vec()
                    },
                    error_code: if operation == "deploy" {
                        "unknown_operation".into()
                    } else {
                        String::new()
                    },
                    ..Default::default()
                });
            }
            drop(answer);
            let result = tokio::time::timeout(Duration::from_secs(2), work)
                .await?
                .unwrap_err();
            assert_eq!(
                result.is::<MissingMutationReply>(),
                unknown,
                "{operation} {kind}"
            );
            if kind == "error" {
                assert_eq!(result.to_string(), "explicit refusal");
                assert_eq!(
                    crate::problem::code(&result),
                    if operation == "deploy" {
                        "unknown_operation"
                    } else {
                        ""
                    }
                );
            }
            assert!(requests.try_recv().is_err());
        }
        for damaged in [false, true] {
            let body = json!({});
            let work = link.request("projects", &body);
            tokio::pin!(work);
            let accepted = tokio::select! {
                sent=requests.recv()=>sent.unwrap().unwrap(),
                _=&mut work=>panic!("completed before send"),
            };
            let answer = link.replies.lock().await.remove(&accepted.id).unwrap();
            let mut frame = Frame::rejection(
                accepted.id,
                &crate::language::Msg("server.agent.denied").into(),
            );
            if damaged {
                frame.error_presentation = vec![b'x'; 4097];
            }
            let bytes = prost::Message::encode_to_vec(&frame);
            answer.send_replace(<Frame as prost::Message>::decode(bytes.as_slice())?);
            let err = work.await.unwrap_err();
            let shown = crate::language::resolve("panel", "ru")
                .scope(async { err.to_string() })
                .await;
            assert_eq!(
                shown,
                if damaged {
                    "Management is disabled on this agent"
                } else {
                    "Управление запрещено"
                }
            );
            assert!(crate::problem::code(&err).is_empty());
            assert!(requests.try_recv().is_err());
        }
        drop(requests);
        assert!(
            !link
                .request("deploy", &json!({}))
                .await
                .unwrap_err()
                .is::<MissingMutationReply>()
        );
        Ok(())
    }

    #[tokio::test]
    async fn progress_keeps_a_single_deploy_pending_until_the_terminal_frame() -> Result<()> {
        let (tx, mut requests) = mpsc::channel(2);
        let link = Link {
            tx,
            id: AtomicU64::new(1),
            replies: Default::default(),
            last: watch::channel(Arc::new(Snapshot::default())).0,
            services: watch::channel(()).0,
            stop: watch::channel(false).0,
            logs: Default::default(),
            version: String::new(),
            operation_protocol: 0,
        };
        let payload = json!({});
        let work = link.request("deploy", &payload);
        tokio::pin!(work);
        let id = tokio::select! {
            frame=requests.recv()=> {
                let frame=frame.unwrap().unwrap();
                assert!(frame.accept_progress);
                frame.id
            }
            _=&mut work=>panic!("completed before dispatch"),
        };
        let reply = link.replies.lock().await.get(&id).unwrap().clone();
        reply.send_replace(Frame {
            id,
            kind: "progress".into(),
            ..Default::default()
        });
        tokio::select! {
            biased;
            _=&mut work=>panic!("progress is not a result"),
            _=tokio::task::yield_now()=>{}
        }
        reply.send_replace(Frame {
            id,
            kind: "result".into(),
            payload: b"true".to_vec(),
            ..Default::default()
        });
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), work).await??,
            true
        );
        assert!(link.replies.lock().await.is_empty() && requests.try_recv().is_err());
        Ok(())
    }

    #[tokio::test]
    async fn failed_invitation_neither_opens_a_listener_nor_disrupts_an_existing_one() -> Result<()>
    {
        let db = Store::open(Path::new(":memory:"))?;
        let fleet = Fleet::new(db.clone());
        let busy = std::net::TcpListener::bind("127.0.0.1:0")?;
        let address = busy.local_addr()?;
        let request = json!({"address":address.to_string(),"local":true,"name":"lab"});
        let initial = fleet.status().await?;
        assert!(fleet.manage("invite", request.clone()).await.is_err());
        assert_eq!(fleet.status().await?, initial);
        drop(busy);
        for condition in [
            "kv WHEN NEW.k='fleet-address'",
            "kv WHEN NEW.k GLOB 'invite:*'",
            "events WHEN NEW.kind='agent'",
        ] {
            db.run(move |c| {
                c.execute_batch(&format!(
                    "CREATE TRIGGER reject_invitation BEFORE INSERT ON {condition}
                    BEGIN SELECT RAISE(FAIL,'invitation unavailable'); END"
                ))?;
                Ok(())
            })
            .await?;
            assert!(fleet.manage("invite", request.clone()).await.is_err());
            assert_eq!(fleet.status().await?, initial, "{condition}");
            assert!(db.load::<SocketAddr>("fleet-address").await?.is_none());
            let restarted = Fleet::new(db.clone());
            restarted.resume().await?;
            assert_eq!(restarted.status().await?, initial);
            assert!(std::net::TcpListener::bind(address).is_ok());
            db.run(|c| {
                c.execute_batch("DROP TRIGGER reject_invitation")?;
                Ok(())
            })
            .await?;
        }
        fleet.manage("invite", request.clone()).await?;
        let opened = fleet.status().await?;
        assert_eq!(opened["listening"], true);
        assert_eq!(opened["invitations"], 1);
        db.run(|c| {
            c.execute_batch(
                "CREATE TRIGGER reject_invitation BEFORE INSERT ON events
                WHEN NEW.kind='agent' BEGIN SELECT RAISE(FAIL,'audit unavailable'); END",
            )?;
            Ok(())
        })
        .await?;
        assert!(fleet.manage("invite", request.clone()).await.is_err());
        assert_eq!(fleet.status().await?, opened);
        db.run(|c| {
            c.execute_batch("DROP TRIGGER reject_invitation")?;
            Ok(())
        })
        .await?;
        for _ in 1..20 {
            fleet.manage("invite", request.clone()).await?;
        }
        assert!(fleet.manage("invite", request).await.is_err());
        assert_eq!(fleet.status().await?["invitations"], 20);
        assert_eq!(db.events(Some("agent".into()), 30).await?.len(), 20);
        fleet.manage("disable-fleet", json!({})).await?;
        fleet.resume().await?;
        assert_eq!(fleet.status().await?, initial);
        Ok(())
    }

    #[tokio::test]
    async fn real_mtls_one_use_invite_permissions_and_revoke() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("fleet.db"))?;
        let fleet = Fleet::new(db.clone());
        let addr = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
        let code = fleet
            .manage(
                "invite",
                json!({"address":addr.to_string(),"local":true,"name":"lab","control":true}),
            )
            .await?;
        let first = fleet.status().await?;
        assert_eq!(first["port"], addr.port());
        assert_eq!(first["invitations"], 1);
        assert_eq!(first["servers"], 0);
        assert_eq!(first["local_only"], true);
        let arg: Invitation =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(crate::util::field(&code, "code"))?)?;
        let cfg = enroll(arg.clone(), false, false).await?;
        assert!(enroll(arg, true, true).await.is_err());
        assert!(!cfg.control);
        assert!(
            fleet
                .manage("disable-fleet", json!({"revision":first["revision"]}))
                .await
                .is_err()
        );
        let connected = fleet.status().await?;
        assert_eq!(connected["listening"], true);
        assert_eq!(connected["invitations"], 0);
        assert_eq!(connected["servers"], 1);
        let id = cfg.id.clone();
        let node = Node::new(db, d.path().into(), None);
        node.metrics.latest.send_replace(Arc::new(Snapshot {
            ts: 77,
            ..Default::default()
        }));
        let session = tokio::spawn(async move { session(&node, &cfg).await });
        for _ in 0..50 {
            if fleet.link(&id).await.is_ok() || session.is_finished() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if session.is_finished() {
            session.await??;
            bail!("agent stopped")
        }
        assert_eq!(fleet.call(&id, "overview", &json!({})).await?["ts"], 77);
        let ports = fleet.call(&id, "ports", &json!({})).await?;
        assert_eq!(ports["active"], false);
        assert_eq!(ports["unknown"], json!([]));
        for op in [
            "remove-instance",
            "lifecycle",
            "bind-domains",
            "ports-preview",
            "ports-apply",
            "ports-confirm",
            "ports-cancel",
            "proxy-preview",
            "proxy-apply",
            "proxy-confirm",
            "proxy-cancel",
            "network-rollback-log",
        ] {
            let err = fleet
                .call(
                    &id,
                    op,
                    &json!({"request_id":uuid::Uuid::new_v4(),"acknowledged":true}),
                )
                .await
                .unwrap_err();
            assert_eq!(
                err.to_string(),
                "The agent is in observation mode",
                "{op}: {err}"
            );
        }
        assert!(fleet.call(&id, "deploy", &json!({})).await.is_err());
        assert!(fleet.log(&id, "server:journal").await.is_err());
        let (mut feed, _interest) = fleet.subscribe(&id, true).await?;
        tokio::time::timeout(Duration::from_secs(3), feed.wait_for(|snap| snap.ts == 77)).await??;
        fleet.manage("revoke", json!({"id":id})).await?;
        assert!(fleet.call(&id, "overview", &json!({})).await.is_err());
        let final_state = fleet.status().await?;
        fleet
            .manage("disable-fleet", json!({"revision":final_state["revision"]}))
            .await?;
        assert_eq!(fleet.status().await?["listening"], false);
        session.abort();
        Ok(())
    }
}
#[cfg(test)]
#[path = "../tests/cases/fleet.rs"]
mod scenarios;
