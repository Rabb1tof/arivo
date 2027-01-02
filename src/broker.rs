//! The HTTP process can submit typed operations, never a shell or a filepath
//! to execute as root. systemd starts one helper per connected Unix socket.
use crate::language::Msg;
use crate::util::{digest, docker_name, ident, write_atomic};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    os::fd::FromRawFd,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    process::Command,
};

#[path = "download.rs"]
pub(crate) mod download;
pub const MAX_PACKET: usize = 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Task {
    Permissions,
    ComposeReview {
        selection: Box<crate::compose_link::Selection>,
    },
    // Internal hub/agent stream. No transfer payload ever enters Node's
    // idempotency table or a JSON response to an API client.
    Migration {
        operation: String,
        data: Value,
    },
    Disks {
        action: String,
        data: Value,
    },
    SelectedCleanup {
        rules: crate::cleanup::Policy,
        confirm: Option<String>,
        only: Vec<String>,
    },
    Systemd {
        action: String,
        data: Value,
    },
    ClientAccess {
        action: String,
        release: String,
        data: Value,
    },
    Diagnosis {
        id: String,
    },
    DnsOptions {
        id: String,
    },
    MonitorSites,
    Infrastructure,
    LinuxAccounts {
        action: String,
        data: Value,
    },
    SshTerminal(crate::ssh_terminal::Start),
    SshAccess {
        action: String,
        data: Value,
    },
    Advisories {
        remote: bool,
    },
    PersonalPreview {
        id: String,
        release: String,
    },
    DependencyEdit {
        publish: bool,
        data: Value,
    },
    Dependencies {
        id: String,
        release: String,
        links: bool,
    },
    DependencyUpdate {
        request: Box<crate::dependency_update::Request>,
    },
    ApplicationUpdate {
        id: String,
        refresh: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        planned_copy: bool,
    },
    Packages {
        action: String,
        data: Value,
    },
    RecipeUpdate {
        request: Box<crate::template_update::Request>,
    },
    Backup {
        action: String,
        data: Value,
        // A pre-upgrade broker rejects this field instead of performing
        // destructive maintenance with an incomplete snapshot index.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        protect_index: bool,
    },
    Observe {
        settings: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<crate::requests::ProxyFilter>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        user_agent: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        user_agent_raw: bool,
    },
    Software,
    DockerEvents {
        since: i64,
    },
    Inventory {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        priority: Vec<String>,
    },
    DeploymentIndex,
    DeployTools {
        method: crate::deploy::Method,
        git: bool,
        ssh: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runtime: Option<crate::deploy_tools::RuntimeTools>,
    },
    ReadDeployment {
        id: String,
        fingerprint: String,
    },
    InstalledRecipe {
        id: String,
        fingerprint: String,
    },
    SystemUnits,
    // Available only after a full SystemUnits reply advertised support.
    // A client cannot supply arbitrary unit names or systemctl arguments.
    SystemStates {
        apps: Vec<String>,
    },
    BootSources {
        names: Vec<String>,
    },
    Routes,
    HasCustomRoutes,
    RefreshRoutes,
    Network {
        action: String,
        data: Value,
    },
    RetryHttps {
        domain: String,
    },
    GatewayPeer {
        source: u16,
        destination: u16,
    },
    PrivateAccess {
        enabled: bool,
        host: Option<std::net::Ipv4Addr>,
    },
    PanelDomain {
        active: Vec<String>,
        pending: String,
        redirect_aliases: bool,
    },
    CheckLocalDomain {
        domain: String,
    },
    Update {
        action: crate::update::Op,
        #[serde(default, skip_serializing_if = "crate::update::Track::initial")]
        track: crate::update::Track,
        expected: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<uuid::Uuid>,
    },
    AutoCleanup {
        rules: crate::cleanup::Policy,
        confirm: String,
        deadline: i64,
    },
    AutoRestart {
        target: String,
    },
    HostSpace,
    Cleanup {
        rules: crate::cleanup::Policy,
        confirm: Option<String>,
    },
    Bind {
        id: String,
        #[serde(default)]
        expected_config: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct_running: Option<bool>,
        domains: Vec<String>,
        #[serde(default)]
        redirect_aliases: bool,
        publish: u16,
        #[serde(default)]
        direct_public: bool,
    },
    Deploy {
        config: Box<crate::deploy::Config>,
        #[serde(default)]
        accept_progress: bool,
        preview: Option<String>,
        check: Option<String>,
        #[serde(default)]
        create: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        manual_create: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        automatic_from: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        guard_launch: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewed_builds: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reviewed_state: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_config: Option<String>,
    },
    PortStatus {
        id: String,
        port: u16,
        preferred: u16,
        reserved: Vec<u16>,
    },
    ProjectVersion {
        id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        review: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        skip_template_tags: bool,
    },
    DockerLogs {
        target: String,
        instance: Option<String>,
    },
    ServiceControl {
        target: String,
        operation: crate::external::Operation,
        expected: Option<crate::docker_inventory::Expected>,
        project: bool,
        check: Option<String>,
    },
    Preview {
        config: Box<crate::deploy::Config>,
        #[serde(default)]
        create: bool,
    },
    CheckInstance {
        id: String,
        release: String,
        expected_config: String,
    },
    CheckWorkerSource {
        id: String,
        identity: String,
    },
    Lifecycle {
        id: String,
        action: crate::deploy::Change,
    },
    RemoveInstance {
        id: String,
        expected: String,
        delete_data: bool,
    },
    PendingRemovals,
    FinishRemoval {
        id: String,
        expected: String,
        delete_data: bool,
    },
    SourceFiles {
        directory: String,
        method: crate::deploy::Method,
    },
    SourceAccess {
        action: String,
        data: Value,
    },
    Detect {
        repo: String,
        branch: String,
        directory: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        project: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        access: String,
    },
    AllowRestart {
        target: String,
        allowed: bool,
        expected: Option<crate::docker_inventory::Expected>,
    },
    Restart {
        target: String,
        expected: Option<crate::docker_inventory::Expected>,
    },
    RouteFirewall {
        target: String,
        confirmation: Option<String>,
    },
    LogHistory {
        target: String,
        from: i64,
        to: i64,
    },
    ExportLogs {
        target: String,
        lines: u32,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        language: String,
    },
    Logs {
        target: String,
    },
    CheckLog {
        target: String,
    },
    Security,
}
/// A command went out, but the reply channel did not confirm its outcome.
/// An explicit refusal from the executor is deliberately not this error.
#[derive(Debug)]
pub(crate) struct MissingMutationReply;

impl std::fmt::Display for MissingMutationReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Msg("server.operation.no_reply").fmt(f)
    }
}
impl std::error::Error for MissingMutationReply {}

impl Task {
    fn needs_outcome(&self) -> bool {
        match self {
            Task::Deploy { .. }
            | Task::Lifecycle { .. }
            | Task::Bind { .. }
            | Task::RemoveInstance { .. }
            | Task::FinishRemoval { .. }
            | Task::Restart { .. }
            | Task::AllowRestart { .. }
            | Task::AutoRestart { .. }
            | Task::AutoCleanup { .. }
            | Task::PrivateAccess { .. }
            | Task::PanelDomain { .. }
            | Task::RetryHttps { .. } => true,
            Task::ServiceControl { operation, .. } => {
                *operation != crate::external::Operation::Check
            }
            Task::Cleanup { confirm, .. } | Task::SelectedCleanup { confirm, .. } => {
                confirm.is_some()
            }
            Task::Observe { settings, .. } => settings.is_some(),
            Task::DependencyEdit { publish, .. } => *publish,
            Task::DependencyUpdate { request } => request.confirm,
            Task::RouteFirewall { confirmation, .. } => confirmation.is_some(),
            Task::SourceAccess { action, .. } => matches!(
                action.as_str(),
                "save"
                    | "revoke"
                    | "confirm-host"
                    | "expire"
                    | "prepare-replacement"
                    | "verify-replacement"
                    | "switch-replacement"
                    | "cancel-replacement"
            ),
            Task::RecipeUpdate { request } => request.approval.is_some(),
            Task::Update { action, .. } => {
                !matches!(action, crate::update::Op::Status | crate::update::Op::Check)
            }
            // Owner-only backup-trim is intentionally absent from the API registry.
            Task::Backup { action, .. } => action != "backup-status",
            // Internal writes and owner-only recovery aren't delegated API operations.
            Task::Packages { action, .. } => crate::packages::mutation(action),
            Task::SshAccess { action, .. } if crate::ssh_admin::policy_write(action) => true,
            Task::Network { action, .. }
                if matches!(action.as_str(), "traefik-apply" | "traefik-dashboard-set") =>
            {
                true
            }
            Task::Network { action, .. }
            | Task::Disks { action, .. }
            | Task::Systemd { action, .. }
            | Task::ClientAccess { action, .. }
            | Task::SshAccess { action, .. }
            | Task::LinuxAccounts { action, .. } => {
                crate::permission::lookup("node", action).is_some_and(|op| op.right != "read")
            }
            _ => false,
        }
    }
}
// Scoped to a single node operation. Mark before the first byte goes on
// the wire, so even a partial write counts as an uncertain delivery.
tokio::task_local! {pub(crate) static SENT: std::cell::Cell<bool>;}
#[derive(Clone, Default)]
pub struct Client(pub Option<PathBuf>);
impl Client {
    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }
    async fn response(&self, task: Task) -> Result<(Value, UnixStream)> {
        let path = self.0.as_ref().ok_or(Msg("server.broker.install"))?;
        let mut sock = UnixStream::connect(path)
            .await
            .map_err(|error| Msg("server.broker.connect").because(error))?;
        let data = serde_json::to_vec(&task)?;
        ensure!(data.len() <= MAX_PACKET, Msg("server.broker.packet"));
        let _ = SENT.try_with(|sent| sent.set(true));
        write_packet(&mut sock, &data).await?;
        // A complete, length-prefixed command was sent. Connection or
        // validation failures before this point remain ordinary errors.
        let mutation = task.needs_outcome();
        let idle = if matches!(task, Task::Migration { .. }) {
            7500
        } else {
            900
        };
        let received = read_reply(&mut sock, Duration::from_secs(idle)).await;
        let reply = if mutation {
            received.context(MissingMutationReply)?
        } else {
            received?
        };
        ensure!(!mutation || reply["unknown"] != true, MissingMutationReply);
        if let Some(error) = crate::problem::from_executor(&reply) {
            use crate::cleanup::Failure;
            // Older executors already report the typed failure. Only automatic
            // runs can report a schedule denial or a rejected time window.
            if let Some(raw) = reply.get("cleanup_failure")
                && let Ok(failure) = serde_json::from_value::<Failure>(raw.clone())
            {
                let applicable = match task {
                    Task::AutoCleanup { .. } => true,
                    Task::Cleanup { confirm, .. } | Task::SelectedCleanup { confirm, .. } => {
                        match failure {
                            Failure::Changed => true,
                            Failure::AptBusy | Failure::Partial => confirm.is_some(),
                            Failure::Denied | Failure::Rejected => false,
                        }
                    }
                    _ => false,
                };
                if applicable {
                    bail!(failure);
                }
            }
            return Err(error);
        }
        ensure!(
            !mutation || reply.get("data").is_some(),
            MissingMutationReply
        );
        Ok((reply, sock))
    }
    pub async fn open(&self, task: Task) -> Result<(Value, UnixStream)> {
        let (mut reply, sock) = self.response(task).await?;
        Ok((reply["data"].take(), sock))
    }
    pub(crate) async fn system_units(&self) -> Result<(Value, bool, Value, bool)> {
        let (mut reply, _) = self.response(Task::SystemUnits).await?;
        Ok((
            reply["data"].take(),
            reply["system_states"] == true,
            reply["systemd_routes"].take(),
            reply["reconcile_routes"] == true,
        ))
    }
    pub async fn run(&self, task: Task) -> Result<Value> {
        Ok(self.open(task).await?.0)
    }
}
pub(crate) async fn read_reply(sock: &mut UnixStream, idle: Duration) -> Result<Value> {
    loop {
        let packet = tokio::time::timeout(idle, read_packet(sock))
            .await
            .map_err(|_| crate::problem::NoReply(Msg("server.broker.reply")))??;
        let reply: Value = serde_json::from_slice(&packet)?;
        if reply["progress"] != true {
            return Ok(reply);
        }
    }
}
pub(crate) async fn read_packet(stream: &mut UnixStream) -> Result<Vec<u8>> {
    let size = stream.read_u32().await? as usize;
    ensure!(size <= MAX_PACKET, Msg("server.broker.message"));
    let mut buffer = vec![0; size];
    stream.read_exact(&mut buffer).await?;
    Ok(buffer)
}
pub(crate) async fn write_packet(stream: &mut UnixStream, data: &[u8]) -> Result<()> {
    ensure!(data.len() <= MAX_PACKET, Msg("server.broker.packet"));
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(data).await?;
    Ok(())
}
pub async fn serve(uid: u32, root: &Path) -> Result<()> {
    ensure!(uid != 0, "Web UID must not be root");
    // SAFETY: fd 0 is the socket provided by systemd. We own only the new fd.
    let fd = unsafe { libc::dup(0) };
    ensure!(fd >= 0, "No broker socket");
    let socket = unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) };
    socket.set_nonblocking(true)?;
    let mut socket = UnixStream::from_std(socket)?;
    serve_connection(&mut socket, uid, root).await
}
async fn serve_connection(socket: &mut UnixStream, uid: u32, root: &Path) -> Result<()> {
    ensure!(
        socket.peer_cred()?.uid() == uid,
        crate::language::Msg("server.ops.socket_user")
    );
    let buf = tokio::time::timeout(Duration::from_secs(8), read_packet(socket)).await??;
    let task: Task = serde_json::from_slice(&buf)?;
    if let Err(e) = crate::local_policy::authorize_broker(root, &task).await {
        let mut reply = crate::problem::executor_reply(&e);
        if matches!(task, Task::AutoCleanup { .. }) {
            reply["cleanup_failure"] = json!(crate::cleanup::Failure::Denied);
        }
        return write_packet(socket, &serde_json::to_vec(&reply)?).await;
    }
    if let Task::SshTerminal(start) = task {
        return crate::ssh_terminal::serve(socket, root, start).await;
    }
    if let Task::Migration { operation, data } = task {
        let result = crate::backups::migration::serve(root, socket, &operation, data).await;
        return match result {
            Ok(data) => write_packet(socket, &serde_json::to_vec(&json!({"data":data}))?).await,
            Err(e) => {
                write_packet(
                    socket,
                    &serde_json::to_vec(&crate::problem::executor_reply(&e))?,
                )
                .await
            }
        };
    }
    if let Task::Logs { target } = task {
        match log_source(&target, None) {
            Ok(mut command) => {
                let mut child = spawn_capture(&mut command)?;
                write_packet(socket, b"{\"data\":true}").await?;
                return pipe_logs(&mut child, socket).await;
            }
            Err(e) => {
                write_packet(
                    socket,
                    &serde_json::to_vec(&crate::problem::executor_reply(&e))?,
                )
                .await?;
                return Ok(());
            }
        }
    }
    let progress = matches!(
        task,
        Task::Deploy {
            accept_progress: true,
            ..
        } | Task::DependencyEdit { .. }
            | Task::Backup { .. }
            | Task::RecipeUpdate { .. }
            | Task::DependencyUpdate { .. }
            | Task::Packages { .. }
    );
    let system_units = matches!(task, Task::SystemUnits);
    let work = execute(task, root);
    tokio::pin!(work);
    // Each subprocess has its own deadline. Several valid sequential builds
    // may outlive the IPC idle timeout. Finish even if the panel disconnects.
    let result = loop {
        tokio::select! {
            result=&mut work=>break result,
            _=tokio::time::sleep(Duration::from_secs(60)),if progress=>{
                if write_packet(socket,br#"{"progress":true}"#).await.is_err(){
                    break work.await;
                }
            }
        }
    };
    let reply = match result {
        // Older clients read only data. Older executors never receive an
        // unfamiliar operation unless replaced between these two reads.
        Ok(data) if system_units => {
            let (units, refresh) = crate::services::route_hints(root, crate::local_policy::public);
            json!({"data":data, "system_states":true,
                "systemd_routes":units, "reconcile_routes":refresh})
        }
        Ok(data) => json!({"data":data}),
        Err(e) if e.is::<MissingMutationReply>() => {
            json!({"unknown":true,"error":MissingMutationReply.to_string()})
        }
        Err(e) if e.is::<crate::cleanup::Failure>() => {
            json!({"error":e.to_string(),"cleanup_failure":e.downcast_ref::<crate::cleanup::Failure>()})
        }
        Err(e) => crate::problem::executor_reply(&e),
    };
    write_packet(socket, &serde_json::to_vec(&reply)?).await
}
pub fn program(file: &str) -> Command {
    let mut cmd = Command::new(file);
    cmd.env_clear()
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("LC_ALL", "C.UTF-8")
        .env("HOME", "/nonexistent")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    cmd
}
pub async fn output(cmd: &mut Command, secs: u64, cap: usize) -> Result<Vec<u8>> {
    let mut proc = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| crate::language::Msg("server.ops.command_missing").because(error))?;
    let stdout = proc
        .stdout
        .take()
        .ok_or(crate::language::Msg("server.ops.output"))?;
    tokio::time::timeout(Duration::from_secs(secs), async {
        let mut buf = Vec::new();
        stdout.take(cap as u64 + 1).read_to_end(&mut buf).await?;
        ensure!(
            buf.len() <= cap,
            crate::language::Msg("server.ops.response_size")
        );
        ensure!(
            proc.wait().await?.success(),
            crate::language::Msg("server.ops.system_error")
        );
        Ok(buf)
    })
    .await
    .map_err(|error| crate::language::Msg("server.ops.timeout").because(error))?
}
pub(crate) fn unit(target: &str) -> Result<(&str, &str)> {
    let (kind, id) = target
        .split_once(':')
        .ok_or(crate::language::Msg("server.ops.target_type"))?;
    match kind {
        "systemd" => ensure!(
            id.ends_with(".service")
                && id.len() <= 205
                && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.@:-".contains(&c))
                && !id.contains(".."),
            crate::language::Msg("server.ops.service_name")
        ),
        "docker" => {
            docker_name(id)?;
        }
        _ => bail!(crate::language::Msg("server.ops.object_type")),
    }
    Ok((kind, id))
}
pub(crate) fn restart_target(target: &str) -> Result<(&str, &str)> {
    let (kind, id) = unit(target)?;
    if kind == "systemd" {
        ensure!(
            !crate::systemd::protected(id) && !id.ends_with("@.service"),
            crate::language::Msg("server.ops.no_restart")
        );
    } else {
        ensure!(
            !id.starts_with("arivo-"),
            crate::language::Msg("server.ops.project")
        );
    }
    Ok((kind, id))
}
pub(crate) fn log_window(target: &str) -> Result<(&str, Option<i64>)> {
    let Some((id, time)) = target.split_once('~') else {
        return Ok((target, None));
    };
    let at = time
        .parse::<i64>()
        .map_err(|error| crate::language::Msg("server.ops.log_time").because(error))?;
    ensure!(
        id.starts_with("docker:") && (1..=crate::now() + 3600).contains(&at),
        crate::language::Msg("server.ops.log_time")
    );
    Ok((id, Some(at)))
}

fn log_source(target: &str, snapshot: Option<u32>) -> Result<Command> {
    let (target, at) = log_window(target)?;
    // Older installations can have hundreds of lifecycle lines for
    // short-lived broker units. Keep useful context after UI filtering.
    let lines = snapshot
        .unwrap_or(if target == "server:journal" { 500 } else { 100 })
        .to_string();
    let mut cmd = if matches!(target, "server:journal" | "panel:arivo") {
        let mut c = program("/usr/bin/journalctl");
        c.args(["--no-pager", "--output=short-iso", "--lines", &lines]);
        if target == "server:journal" {
            c.arg("--boot");
        } else {
            // The Docker unit runs attached, so systemd also owns the panel's
            // stdout/stderr across container restarts. Include certificate errors.
            c.args(["-u", "arivo.service", "-u", "arivo-cert.service"]);
        }
        c
    } else {
        let (kind, id) = unit(target)?;
        if kind == "docker" {
            let mut c = program("/usr/bin/docker");
            c.args(["logs", "--tail", &lines, "--timestamps"]);
            if let Some(at) = at {
                c.args([
                    "--since",
                    &at.saturating_sub(300).max(0).to_string(),
                    "--until",
                    &(at + 300).to_string(),
                ]);
            } else if snapshot.is_none() {
                c.arg("--follow");
            }
            c.arg(id);
            return Ok(c);
        }
        ensure!(
            !id.starts_with("arivo-broker@"),
            crate::language::Msg("server.ops.source")
        );
        let mut c = program("/usr/bin/journalctl");
        c.args([
            "--no-pager",
            "--output=short-iso",
            "--lines",
            &lines,
            "--unit",
            id,
        ]);
        c
    };
    if snapshot.is_none() {
        cmd.arg("--follow");
    }
    Ok(cmd)
}
fn spawn_capture(cmd: &mut Command) -> Result<tokio::process::Child> {
    Ok(cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?)
}
async fn pipe_logs(child: &mut tokio::process::Child, sock: &mut UnixStream) -> Result<()> {
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (mut a, mut b) = ([0u8; 8192], [0u8; 8192]);
    let (mut out, mut err) = (true, true);
    let mut stop = [0u8; 1];
    while out || err {
        tokio::select! {
            _=sock.read(&mut stop)=>break,
            result=stdout.read(&mut a),if out=>{let n=result?;out=n!=0;sock.write_all(&a[..n]).await?;}
            result=stderr.read(&mut b),if err=>{let n=result?;err=n!=0;sock.write_all(&b[..n]).await?;}
        }
    }
    let _ = child.kill().await;
    Ok(())
}

async fn inventory(root: &Path, priority: &[String]) -> Result<Value> {
    ensure!(
        priority.len() <= 1024,
        crate::language::Msg("server.ops.docker_count")
    );
    let mut names = std::collections::BTreeSet::new();
    for name in priority {
        names.insert(docker_name(name)?);
    }
    if !Path::new("/var/run/docker.sock").exists() {
        anyhow::bail!(crate::language::Msg("server.ops.docker"));
    }
    let mut cmd = program("/usr/bin/docker");
    cmd.args(["ps","--all","--no-trunc","--format","{{.ID}}|{{.Names}}|{{.State}}|{{.Image}}|{{.Label \"com.docker.compose.project\"}}|{{.Label \"com.docker.compose.service\"}}"]);
    let raw = output(&mut cmd, 8, 512 * 1024).await?;
    let listing = docker_inventory(root, std::str::from_utf8(&raw)?, &names)?;
    crate::docker_inventory::inspect(listing).await
}

fn docker_inventory(
    root: &Path,
    raw: &str,
    names: &std::collections::BTreeSet<&str>,
) -> Result<Value> {
    let mut rows = vec![];
    let mut partial = false;
    // Inspect the entire bounded listing. Reserve space first for monitored
    // and deployed targets, even if they occur beyond the display limit.
    let mut priority = Vec::new();
    let mut rest = Vec::new();
    for line in raw.lines() {
        let mut cols = line.split('|');
        let Some(name) = cols.nth(1) else {
            partial = true;
            continue;
        };
        if names.contains(name) {
            priority.push(line);
        } else if rest.len() < 1024 {
            rest.push(line);
        } else {
            partial = true;
        }
    }
    let mut domains = std::collections::BTreeMap::<String, Vec<Value>>::new();
    for (key, route) in crate::routes::list(root).unwrap_or_default() {
        if route.enabled
            && key == route.host
            && crate::bindings::custom(&route)
            && let Some((_, target)) = route.instance.split_once(':')
        {
            domains
                .entry(target.to_owned())
                .or_default()
                .push(json!({"host":route.host,"protocol":if route.tcp{"TCP/SNI"}else{"HTTPS"},"port":route.binding_port}));
        }
    }
    let mut remaining = MAX_PACKET - 8192;
    for line in priority.into_iter().chain(rest) {
        if rows.len() == 1024 {
            partial = true;
            break;
        }
        let cols: Vec<_> = line.split('|').collect();
        if cols.len() != 6
            || docker_name(cols[1]).is_err()
            || !crate::docker_inventory::valid_id(cols[0])
            || cols[2].is_empty()
        {
            partial = true;
            continue;
        }
        let target = format!("docker:{}", cols[1]);
        let manage = crate::external::granted(root, &target, cols[0]);
        let restart = std::fs::read_to_string(root.join("grants").join(digest(&target)))
            .is_ok_and(|v| v == cols[0]);
        let row = json!({
            "container":cols[0],"name":cols[1],"state":cols[2],"image":cols[3],
            "stack":cols[4],"service":cols[5],"manage":manage,"restart":restart,
            "routes":domains.get(&target).filter(|_|manage)
        });
        let size = serde_json::to_vec(&row)?.len() + 1;
        if size > remaining {
            partial = true;
            continue;
        }
        remaining -= size;
        rows.push(row);
    }
    Ok(if partial {
        json!({"items":rows,"partial":true})
    } else {
        Value::Array(rows)
    })
}
async fn execute(task: Task, root: &Path) -> Result<Value> {
    match task {
        Task::Permissions => Ok(crate::local_policy::public()),
        Task::ComposeReview { selection } => crate::compose_link::review(root, *selection).await,
        Task::SshTerminal(_) => bail!(crate::language::Msg("server.ops.separate")),
        Task::RouteFirewall {
            target,
            confirmation,
        } => crate::routes::firewall::review(root, &target, confirmation.as_deref()).await,
        Task::CheckLog { .. } => Ok(json!(true)),
        Task::LogHistory { target, from, to } => download::history(&target, from, to).await,
        Task::ExportLogs {
            target,
            lines,
            language,
        } => {
            crate::language::resolve("panel", &language)
                .scope(download::export(root, &target, lines))
                .await
        }
        Task::Inventory { priority } => inventory(root, &priority).await,
        Task::DockerEvents { since } => crate::docker_events::collect(since).await,
        Task::DockerLogs { target, instance } => {
            crate::containers::logs::inspect(root, &target, instance.as_deref()).await
        }
        Task::Observe {
            settings,
            user_agent,
            user_agent_raw,
            filter,
        } => {
            crate::requests::proxy::handle(root, settings, user_agent, user_agent_raw, filter).await
        }
        Task::ApplicationUpdate {
            id,
            refresh,
            planned_copy,
        } => crate::versions::batch(root, &id, refresh, planned_copy).await,
        Task::ClientAccess {
            action,
            release,
            data,
        } => crate::client_access::executor(root, &action, &release, &data).await,
        Task::Diagnosis { id } => crate::diagnosis::executor(root, &id).await,
        Task::Systemd { action, data } => {
            crate::systemd::executor(Some(root), &action, &data).await
        }
        Task::Disks { action, data } => crate::disks::executor(root, &action, &data).await,
        Task::DnsOptions { id } => crate::network_templates::options(root, &id).await,
        Task::MonitorSites => crate::observation::sites(root),
        Task::LinuxAccounts { action, data } => {
            crate::linux_accounts::executor(root, &action, &data).await
        }
        Task::SshAccess { action, data } => crate::ssh_admin::execute(root, &action, &data).await,
        Task::Infrastructure => {
            crate::topology::executor(root, &inventory(root, &[]).await.unwrap_or_default())
        }
        Task::Advisories { remote } => crate::advisories::host(remote).await,
        Task::PersonalPreview { id, release } => crate::personal::executor(root, &id, &release),
        Task::DependencyEdit { publish, data } => {
            crate::dependency_edit::executor(root, publish, data).await
        }
        Task::Dependencies { id, release, links } => {
            crate::dependencies::executor(root, &id, &release, links).await
        }
        Task::Packages { action, data } => crate::packages::execute(root, &action, &data).await,
        Task::RecipeUpdate { request } => crate::template_update::execute(root, *request).await,
        Task::DependencyUpdate { request } => {
            crate::dependency_update::execute(root, *request).await
        }
        Task::Backup { action, data, .. } => crate::backups::execute(root, &action, &data).await,
        Task::Software => Ok(json!(crate::software::scan(true).await?)),
        Task::DeploymentIndex => {
            crate::runtime::native_activation::recover(root).await?;
            Ok(json!(crate::runtime::deployment_index(root)?))
        }
        Task::DeployTools {
            method,
            git,
            ssh,
            runtime,
        } => crate::deploy_tools::inspect(method, git, ssh, runtime).await,
        Task::ReadDeployment { id, fingerprint } => {
            let _guard = crate::runtime::lock_raw(root)?;
            let item = crate::runtime::active(root, &id)?;
            ensure!(
                item.fingerprint()? == fingerprint,
                crate::language::Msg("server.ops.release")
            );
            Ok(json!(item))
        }
        Task::InstalledRecipe { id, fingerprint } => {
            let _guard = crate::runtime::lock_raw(root)?;
            let item = crate::runtime::active(root, &id)?;
            ensure!(
                item.fingerprint()? == fingerprint && !item.config.template.is_empty(),
                Msg("server.ops.release")
            );
            let source = crate::runtime::frozen_compose(root, &item)?;
            ensure!(
                item.config.recipe.is_none()
                    && crate::util::digest(&source) == item.config.template_hash,
                Msg("server.deploy.installed_revision")
            );
            // Only the derived fields in recipes::applied may leave the node.
            Ok(json!({"source":std::str::from_utf8(&source)?,
                "app_digest":crate::template_update::saved_images(root,&item)?.get("app")}))
        }
        Task::Network { action, data } => crate::netchange::dispatch(root, &action, data).await,
        Task::GatewayPeer {
            source,
            destination,
        } => Ok(json!(crate::peer::gateway_peer(source, destination))),
        Task::SystemUnits => crate::services::host_units().await,
        Task::SystemStates { apps } => crate::services::host_states(apps).await,
        Task::BootSources { names } => crate::startup::mechanisms(names).await,
        Task::SelectedCleanup {
            rules,
            confirm,
            only,
        } => crate::cleanup::selected(root, rules, confirm, Some(only)).await,
        Task::AutoCleanup {
            rules,
            confirm,
            deadline,
        } => {
            ensure!(rules.automatic(), crate::cleanup::Failure::Rejected);
            ensure!(
                deadline <= crate::now().saturating_add(60),
                crate::cleanup::Failure::Rejected
            );
            crate::cleanup::before_deadline(root, rules, Some(confirm), None, Some(deadline)).await
        }
        Task::AutoRestart { target } => crate::services::automatic_restart(root, &target).await,
        Task::HostSpace => {
            let docker = output(
                program("/usr/bin/docker").args(["info", "--format", "{{.DockerRootDir}}"]),
                2,
                4096,
            )
            .await
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
            let mut reply = crate::metrics::host_space(docker.as_deref().map(str::trim))?;
            reply["privileges"] = crate::local_policy::public();
            Ok(reply)
        }
        Task::Cleanup { rules, confirm } => crate::cleanup::execute(root, rules, confirm).await,
        Task::Update {
            action,
            expected,
            request_id,
            track,
        } => crate::update::broker(action, expected, request_id, track).await,
        Task::PrivateAccess { enabled, host } => crate::lan::persist(root, enabled, host),
        Task::PanelDomain {
            active,
            pending,
            redirect_aliases,
        } => crate::routes::panel(root, &active, &pending, redirect_aliases).await,
        Task::CheckLocalDomain { domain } => crate::routes::diagnose_local(root, &domain).await,
        Task::Routes => crate::routes::routes(root),
        Task::HasCustomRoutes => Ok(json!(
            root.join(crate::routes::REFRESH).try_exists()?
                || crate::services::has_retained_routes(&crate::routes::list(root)?)
        )),
        Task::RetryHttps { domain } => crate::routes::retry_https(root, &domain).await,
        Task::RefreshRoutes => crate::routes::refresh(root).await,
        Task::Bind {
            id,
            expected_config,
            direct_running,
            domains,
            publish,
            redirect_aliases,
            direct_public,
        } => {
            crate::runtime::bind_addresses(
                root,
                &id,
                crate::runtime::BindingReview {
                    config: &expected_config,
                    direct_running,
                },
                domains,
                publish,
                redirect_aliases,
                direct_public,
            )
            .await
        }
        Task::PortStatus {
            id,
            port,
            preferred,
            reserved,
        } => crate::routes::port_status(root, &id, port, preferred, &reserved),
        Task::ProjectVersion {
            id,
            review,
            skip_template_tags,
        } => {
            let mut result = crate::versions::project_lookup(root, &id, skip_template_tags).await?;
            if review
                && (result["available"] == true
                    || result["kind"] == "settings"
                    || result["kind"] == "git")
            {
                crate::runtime::launch_state::attach(root, &id, &mut result).await?;
            }
            Ok(result)
        }
        Task::ServiceControl {
            target,
            operation,
            project,
            check,
            expected,
        } => {
            crate::external::execute(
                root,
                &target,
                operation,
                project,
                check.as_deref(),
                expected.as_ref(),
            )
            .await
        }
        Task::Deploy {
            config,
            preview,
            check,
            create,
            manual_create,
            automatic_from,
            guard_launch,
            reviewed_builds,
            reviewed_state,
            expected_config,
            ..
        } => {
            crate::runtime::deploy(
                root,
                *config,
                preview.as_deref(),
                check.as_deref(),
                create.as_deref(),
                crate::runtime::Launch {
                    manual_create,
                    automatic_from: automatic_from.as_deref(),
                    guard_launch,
                    reviewed_builds: reviewed_builds.as_deref(),
                    reviewed_state: reviewed_state.as_deref(),
                    expected_config: expected_config.as_deref(),
                },
            )
            .await
        }
        Task::CheckInstance {
            id,
            release,
            expected_config,
        } => crate::runtime::verify_release(root, &id, &release, &expected_config).await,
        Task::CheckWorkerSource { id, identity } => {
            crate::runtime::check_worker_source(root, &id, &identity).await
        }
        Task::Preview { mut config, create } => {
            crate::runtime::configure_access(root, &mut config)?;
            if create {
                crate::runtime::check_destination(root, &config)?;
            } else {
                crate::routes::check_addresses(root, &config)?;
            }
            let mut result = crate::runtime::preview_on(root, &config, create).await?;
            if !create && result.get("launch_plan").is_some() {
                crate::runtime::launch_state::attach(root, &config.id(), &mut result).await?;
            }
            Ok(result)
        }
        Task::Lifecycle { id, action } => crate::runtime::lifecycle(root, &id, action).await,
        Task::RemoveInstance {
            id,
            expected,
            delete_data,
        } => crate::runtime::remove_instance(root, &id, &expected, delete_data).await,
        Task::PendingRemovals => crate::uninstall::recovery::list(root),
        Task::FinishRemoval {
            id,
            expected,
            delete_data,
        } => crate::uninstall::recovery::finish(root, &id, &expected, delete_data).await,
        Task::SourceFiles { directory, method } => crate::sources::list(&directory, method),
        Task::SourceAccess { action, data } => {
            crate::connections::manage(root, &action, &data).await
        }
        Task::Detect {
            repo,
            branch,
            directory,
            project,
            access,
        } => crate::runtime::detect(root, &repo, &branch, &directory, &project, &access).await,
        Task::AllowRestart {
            target,
            allowed,
            expected,
        } => {
            let _guard = crate::runtime::lock(root)?;
            let mut identity = target.clone();
            if let Some(name) = target.strip_prefix("docker:") {
                let item = crate::external::find(name).await?;
                expected
                    .ok_or(crate::language::Msg("server.ops.docker_refresh"))?
                    .verify(&item)?;
                identity = crate::util::text(&item, "Id")?.to_owned();
            }
            let (kind, id) = unit(&target)?;
            if allowed {
                restart_target(&target)?;
                if kind == "systemd" {
                    crate::systemd::check_target(id).await?;
                }
            }
            let dir = root.join("grants");
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(digest(&target));
            if allowed {
                write_atomic(&path, &identity, 0o600)?
            } else if path.exists() {
                std::fs::remove_file(path)?;
            }
            Ok(json!(true))
        }
        Task::Restart { target, expected } => {
            let _guard = crate::runtime::lock(root)?;
            let (kind, id) = restart_target(&target)?;
            let grant = std::fs::read_to_string(root.join("grants").join(digest(&target)))
                .unwrap_or_default();
            if kind == "systemd" {
                ensure!(
                    grant == target,
                    crate::language::Msg("server.ops.restart_right")
                );
                crate::systemd::check_target(id).await?;
                output(
                    program("/usr/bin/systemctl").args(["restart", "--", id]),
                    90,
                    4096,
                )
                .await?;
            } else {
                let item = crate::external::find(id).await?;
                expected
                    .ok_or(crate::language::Msg("server.ops.docker_refresh"))?
                    .verify(&item)?;
                ensure!(
                    grant == crate::util::text(&item, "Id")?
                        && item["State"]["Status"] == "running"
                        && item["HostConfig"]["AutoRemove"] == false,
                    crate::language::Msg("server.ops.container_changed")
                );
                output(
                    program("/usr/bin/docker").args(["restart", &grant]),
                    90,
                    4096,
                )
                .await?;
            }
            Ok(json!(true))
        }
        Task::Logs { .. } | Task::Migration { .. } => unreachable!(),
        Task::Security => security().await,
    }
}
// A rejected username may itself contain " from " or " port ". Only the
// final connection description is supplied by OpenSSH.
pub(crate) fn ssh_peer(message: &str) -> Option<(std::net::IpAddr, u16)> {
    let mut fields = message.rsplit_once(" from ")?.1.split_ascii_whitespace();
    let ip = fields.next()?.parse::<std::net::IpAddr>().ok()?;
    if fields.next()? != "port" {
        return None;
    }
    let port = fields.next()?.parse::<u16>().ok()?;
    match (message.starts_with("Invalid user "), fields.next()) {
        (true, None | Some("[preauth]")) | (false, Some("ssh2" | "ssh2:")) if port > 0 => {
            Some((ip, port))
        }
        _ => None,
    }
}

// A process name is useful for finding socket-activated sshd instances,
// but only journald's unit attribution establishes the source of a row.
pub(crate) fn ssh_source(row: &Value) -> bool {
    let Some(unit) = row["_SYSTEMD_UNIT"].as_str() else {
        return false;
    };
    matches!(unit, "ssh.service" | "sshd.service")
        || unit
            .strip_prefix("ssh@")
            .and_then(|v| v.strip_suffix(".service"))
            .is_some_and(|instance| !instance.is_empty() && !instance.contains('/'))
}

pub(crate) fn security_event(kind: &str, line: &[u8]) -> Option<Value> {
    let v: Value = serde_json::from_slice(line).ok()?;
    if kind == "ssh" && !ssh_source(&v) {
        return None;
    }
    let msg = v["MESSAGE"].as_str()?;
    let result = match kind {
        "ssh" if msg.starts_with("Accepted ") => "accepted",
        "ssh"
            if (msg.starts_with("Failed ") && msg.contains(" for "))
                || msg.starts_with("Invalid user ")
                || msg.contains("authentication failure") =>
        {
            "denied"
        }
        "firewall" if msg.contains("IN=") && (msg.contains("SRC=") || msg.contains("DPT=")) => {
            "packet"
        }
        _ => return None,
    };
    let ts = v["__REALTIME_TIMESTAMP"].as_str()?.parse::<i64>().ok()? / 1_000_000;
    let value = |prefix: &str| {
        msg.split_ascii_whitespace()
            .find_map(|s| s.strip_prefix(prefix))
            .filter(|v| !v.is_empty())
    };
    let after = |mark: &str| {
        msg.split_once(mark)
            .and_then(|(_, part)| part.split_ascii_whitespace().next())
    };
    let peer = ssh_peer(msg);
    let ip = if kind != "ssh" {
        value("SRC=").and_then(|v| v.parse().ok())
    } else if msg.starts_with("pam_") && msg.contains("authentication failure") {
        value("rhost=").and_then(|v| v.parse().ok())
    } else {
        // Some older OpenSSH diagnostics omit the client port. Retain the
        // address for display, but never correlate a connection by IP alone.
        peer.map(|(ip, _)| ip)
            .or_else(|| msg.rsplit_once(" from ")?.1.parse().ok())
    };
    let login = if kind == "ssh" {
        after("invalid user ")
            .or_else(|| after("Invalid user "))
            .or_else(|| after(" for "))
            .or_else(|| value("user="))
            .filter(|s| s.len() <= 64)
    } else {
        None
    };
    use crate::language::Msg;
    let method_key = if kind == "ssh" && msg.contains(" publickey ") {
        Some(Msg("server.trace.ssh_key"))
    } else if kind == "ssh" && msg.contains(" password ") {
        Some(Msg("server.trace.ssh_password"))
    } else {
        None
    };
    let method = if kind == "firewall" {
        value("PROTO=").map(str::to_owned)
    } else {
        Some(method_key.map_or_else(|| "SSH".to_owned(), Msg::english))
    };
    let port = if kind == "firewall" {
        value("DPT=").and_then(|v| v.parse::<u16>().ok())
    } else {
        peer.map(|(_, port)| port)
    };
    let (result, reason) = if kind == "firewall" {
        if msg.contains("BLOCK") || msg.contains("DROP") || msg.contains("REJECT") {
            ("blocked", Msg("server.trace.firewall_blocked"))
        } else {
            (result, Msg("server.trace.firewall_logged"))
        }
    } else if result == "accepted" {
        (result, Msg("server.trace.ssh_accepted"))
    } else if msg.contains("invalid user") || msg.starts_with("Invalid user") {
        (result, Msg("server.trace.ssh_user"))
    } else if msg.starts_with("Failed password") {
        (result, Msg("server.trace.ssh_rejected"))
    } else {
        (result, Msg("server.trace.ssh_denied"))
    };
    Some(json!({
        "ts":ts,"kind":kind,"outcome":result,"ip":ip,"login":login,"port":port,"reason":reason.english(),"method":method,
        "labels":{"reason":reason.0,"method":method_key.map(|key|key.0)},
        "message":msg.chars().take(512).collect::<String>()
    }))
}

pub(crate) fn ssh_query(since: &str, fields: &str) -> Command {
    let mut command = program("/usr/bin/journalctl");
    // On systemd 249, --since and --lines alone can return the oldest
    // part of the interval. Always select the newest records at the source.
    command.args([
        "--no-pager",
        "--quiet",
        "--reverse",
        "--output=json",
        "--since",
        since,
        &format!("--output-fields={fields},_SYSTEMD_UNIT"),
        // A --unit glob enumerates historical unit names before --since
        // takes effect. Use exact indexed matches, including the default
        // slice of ssh@ instances and sshd workers in custom slices.
        "_SYSTEMD_UNIT=ssh.service",
        "_SYSTEMD_UNIT=sshd.service",
        "+",
        "_SYSTEMD_SLICE=system-ssh.slice",
        "+",
        "_COMM=sshd",
        "_COMM=sshd-session",
        "_COMM=sshd-auth",
    ]);
    command
}

// A process outside the SSH units can have the same name. Read newest first
// and count only trusted rows, including the alert collector's sentinel.
// The byte and time budgets cover every candidate, even discarded ones.
async fn ssh_rows(
    input: impl tokio::io::AsyncRead + Unpin,
    mut remaining: usize,
    result_limit: usize,
    scan_limit: usize,
) -> Result<(Vec<u8>, bool)> {
    let mut reader = BufReader::new(input.take(scan_limit as u64 + 1));
    let mut result = Vec::new();
    let mut line = Vec::new();
    let mut read = 0;
    while remaining > 0 {
        line.clear();
        let n = reader.read_until(b'\n', &mut line).await?;
        if n == 0 {
            return Ok((result, false));
        }
        read += n;
        ensure!(read <= scan_limit, Msg("server.ops.response_size"));
        let row: Value =
            serde_json::from_slice(&line).map_err(|e| Msg("server.ssh.journal").because(e))?;
        if ssh_source(&row) {
            ensure!(
                result.len() + n <= result_limit,
                Msg("server.ops.response_size")
            );
            result.extend_from_slice(&line);
            remaining -= 1;
        }
    }
    Ok((result, true))
}

pub(crate) async fn ssh_journal(
    limit: usize,
    since: &str,
    fields: &str,
    secs: u64,
    cap: usize,
) -> Result<Vec<u8>> {
    let mut child = ssh_query(since, fields)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Msg("server.ops.command_missing").because(e))?;
    let input = child.stdout.take().ok_or(Msg("server.ops.output"))?;
    tokio::time::timeout(Duration::from_secs(secs), async {
        // Even a small history can follow a busy interval from other
        // units. Keep the existing per-screen result limits and use the
        // alert collector's maximum input budget for the stream.
        let (rows, full) = ssh_rows(input, limit, cap, 4 * 1024 * 1024).await?;
        if full {
            // Stop the reader as soon as the requested history is complete.
            let _ = child.kill().await;
        } else {
            ensure!(
                child.wait().await?.success(),
                Msg("server.ops.system_error")
            );
        }
        Ok(rows)
    })
    .await
    .map_err(|e| Msg("server.ops.timeout").because(e))?
}

async fn security() -> Result<Value> {
    let mut rows = vec![];
    let mut firewall = program("/usr/bin/journalctl");
    firewall.args([
        "--no-pager",
        "--reverse",
        "--output=json",
        "--lines=120",
        "--since=-24h",
        "--output-fields=MESSAGE",
        "-k",
        "--grep=IN=.*(SRC=|DPT=)",
    ]);
    let ssh = ssh_journal(120, "-24h", "MESSAGE", 5, 512 * 1024).await;
    let ssh_unavailable = ssh.is_err();
    for (kind, result) in [
        ("ssh", ssh),
        ("firewall", output(&mut firewall, 5, 512 * 1024).await),
    ] {
        let Ok(raw) = result else {
            continue;
        };
        rows.extend(
            raw.split(|b| *b == b'\n')
                .filter_map(|line| security_event(kind, line)),
        );
    }
    // Keep the original array on success, including a genuinely empty
    // journal. A failed SSH read must not discard the firewall rows.
    if ssh_unavailable {
        return Ok(json!({"ssh_unavailable":true,"items":rows}));
    }
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn journal_limits_count_only_trusted_rows_but_charge_all_bytes() -> Result<()> {
        let other = "{\"_COMM\":\"sshd\",\"_SYSTEMD_UNIT\":\"unrelated.service\"}\n".repeat(1100);
        let first = "{\"_COMM\":\"sshd\",\"_SYSTEMD_UNIT\":\"ssh.service\"}\n";
        let second = "{\"_COMM\":\"sshd-session\",\"_SYSTEMD_UNIT\":\"ssh@42.service\"}\n";
        let input = format!("{other}{first}{other}{second}{first}");
        let size = first.len() + second.len();
        let (rows, full) = ssh_rows(input.as_bytes(), 2, size, input.len()).await?;
        assert!(full);
        assert_eq!(rows, format!("{first}{second}").as_bytes());
        let (rows, full) = ssh_rows(input.as_bytes(), 4, input.len(), input.len()).await?;
        assert!(!full);
        assert_eq!(rows, format!("{first}{second}{first}").as_bytes());
        assert!(
            ssh_rows(input.as_bytes(), 2, size, other.len())
                .await
                .is_err()
        );
        assert!(
            ssh_rows(input.as_bytes(), 2, size - 1, input.len())
                .await
                .is_err()
        );
        assert!(
            ssh_rows(b"truncated".as_slice(), 1, 100, 100)
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn retained_route_check_counts_offline_rules_but_skips_parked_ones() -> Result<()> {
        use crate::node_routes::{Kind, tests::example};

        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let file = root.join("routes.json");
        let check = || execute(Task::HasCustomRoutes, root);
        assert_eq!(check().await?, false);
        let mut rule = example(Kind::Reality, "site.test", "", 9443, 0);
        rule.enabled = false;
        let save = |key: &str, route: &crate::routes::Route| {
            std::fs::write(&file, json!({ (key):route }).to_string())
        };
        save(&rule.instance, &rule)?;
        assert_eq!(check().await?, true);
        rule.editor.as_mut().unwrap().spec.enabled = false;
        save(&rule.instance, &rule)?;
        assert_eq!(check().await?, false);
        rule.editor = None;
        rule.instance = "@tcp:shop:prod".into();
        save("~site.test", &rule)?;
        assert_eq!(check().await?, false);
        save(&rule.host, &rule)?;
        assert_eq!(check().await?, true);
        rule.instance = "shop:prod".into();
        save(&rule.host, &rule)?;
        assert_eq!(check().await?, false);
        std::fs::write(root.join(crate::routes::REFRESH), b"1")?;
        assert_eq!(check().await?, true);
        Ok(())
    }

    #[test]
    fn ssh_changes_require_a_reply_but_status_and_plans_do_not() {
        for operation in [
            "ssh-config",
            "ssh-config-plan",
            "ssh-mfa-plan",
            "ssh-config-apply",
            "ssh-config-confirm",
            "ssh-config-revert",
            "ssh-mfa-apply",
            "ssh-mfa-confirm",
            "ssh-mfa-revert",
        ] {
            let task = Task::SshAccess {
                action: operation.into(),
                data: Value::Null,
            };
            assert_eq!(
                task.needs_outcome(),
                operation != "ssh-config" && !operation.ends_with("-plan"),
                "{operation}"
            );
        }
    }

    #[test]
    fn bound_routes_follow_grants_and_journal_windows_are_read_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let id = "d".repeat(64);
        std::fs::create_dir(root.join("management"))?;
        std::fs::write(root.join("management").join(digest("docker:front")), &id)?;
        std::fs::write(root.join("routes.json"),json!({
            "shop.test":{"host":"shop.test","instance":"@http:docker:front","target":"127.0.0.1:8000","enabled":true,"external":false,"binding_port":8000},
            "old.test":{"host":"old.test","instance":"@http:docker:front","target":"127.0.0.1:8000","enabled":false,"external":false}
        }).to_string())?;
        let listing = |hash: &str| {
            docker_inventory(
                root,
                &format!("{hash}|front|running|app|shop|front\n"),
                &Default::default(),
            )
        };
        let current = listing(&id)?;
        assert_eq!(
            current[0]["routes"],
            json!([{"host":"shop.test","protocol":"HTTPS","port":8000}])
        );
        assert!(listing(&"e".repeat(64))?[0]["routes"].is_null());
        let command = log_source(&format!("docker:{id}~1700000000"), None)?;
        let args = command
            .as_std()
            .get_args()
            .filter_map(|s| s.to_str())
            .collect::<Vec<_>>();
        assert_eq!(
            &args[4..],
            ["--since", "1699999700", "--until", "1700000300", &id]
        );
        assert!(log_window("docker:a~-1").is_err());
        assert!(log_window("systemd:demo.service~100").is_err());
        Ok(())
    }

    #[test]
    fn bounded_inventory_keeps_deployed_targets_and_marks_gaps() -> Result<()> {
        let d = tempfile::tempdir()?;
        let hash = "a".repeat(64);
        let mut lines = (1..=1024)
            .map(|i| format!("{hash}|svc{i}|running|example||\n"))
            .collect::<String>();
        let priority = std::collections::BTreeSet::from(["svc1024", "svc1025"]);
        let full = docker_inventory(d.path(), &lines, &priority)?;
        assert_eq!(full.as_array().unwrap().len(), 1024);
        lines.push_str(&format!("{hash}|svc1025|running|example||\n"));
        let reduced = docker_inventory(d.path(), &lines, &priority)?;
        assert_eq!(reduced["partial"], true);
        assert_eq!(reduced["items"][0]["name"], "svc1024");
        assert_eq!(reduced["items"][1]["name"], "svc1025");
        assert_eq!(reduced["items"][1]["state"], "running");
        assert_eq!(reduced["items"].as_array().unwrap().len(), 1024);
        let generated = format!("arivo-{}-{}-1", "f".repeat(16), "s".repeat(64));
        let raw = format!("{hash}|{generated}|running|example||\n");
        let listed = docker_inventory(d.path(), &raw, &priority)?;
        assert_eq!(listed[0]["name"], generated);
        assert!(crate::util::ident(&generated).is_err());
        assert!(docker_name(&"a".repeat(129)).is_err());
        assert!(docker_name(&format!("{generated}/invalid")).is_err());
        let malformed = docker_inventory(d.path(), "partial\n", &priority)?;
        assert_eq!(malformed["partial"], true);
        assert!(crate::services::unknown(
            "docker:missing",
            None,
            &crate::services::Sources::default()
        ));
        Ok(())
    }
    #[tokio::test]
    async fn deploy_progress_is_not_a_terminal_broker_reply() -> Result<()> {
        let (mut client, mut broker) = UnixStream::pair()?;
        write_packet(&mut broker, br#"{"progress":true}"#).await?;
        write_packet(&mut broker, br#"{"progress":true}"#).await?;
        write_packet(&mut broker, br#"{"data":{"version":"ready"}}"#).await?;
        let reply = read_reply(&mut client, Duration::from_secs(1)).await?;
        assert_eq!(reply["data"]["version"], "ready");
        write_packet(&mut broker, br#"{"progress":true}"#).await?;
        drop(broker);
        assert!(
            read_reply(&mut client, Duration::from_secs(1))
                .await
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn journal_separates_successful_ssh_failed_auth_and_firewall_packets() {
        let row = |msg: &str| {
            serde_json::to_vec(&json!({
                "MESSAGE": msg, "__REALTIME_TIMESTAMP": "1700000000123456", "_SYSTEMD_UNIT":"ssh.service"
            }))
            .unwrap()
        };
        for (msg, outcome) in [
            (
                "Accepted publickey for test from 192.0.2.1 port 50000 ssh2",
                "accepted",
            ),
            (
                "Failed password for demo from 192.0.2.1 port 50001 ssh2",
                "denied",
            ),
            ("Invalid user demo from 192.0.2.1", "denied"),
            ("pam_unix(sshd:auth): authentication failure", "denied"),
        ] {
            let item = security_event("ssh", &row(msg)).unwrap();
            assert_eq!(item["outcome"], outcome);
            assert_eq!(item["ts"], 1700000000);
            assert_eq!(item["message"], msg);
        }
        let fw = row("[UFW BLOCK] IN=ens3 SRC=192.0.2.5 DPT=443");
        assert_eq!(
            security_event("firewall", &fw).unwrap()["outcome"],
            "blocked"
        );
        let access = security_event(
            "ssh",
            &row("Failed password for invalid user demo from 2001:db8::8 port 54123 ssh2"),
        )
        .unwrap();
        assert_eq!(access["ip"], "2001:db8::8");
        assert_eq!(access["login"], "demo");
        assert_eq!(access["port"], 54123);
        assert_eq!(access["labels"]["reason"], "server.trace.ssh_user");
        assert_eq!(access["labels"]["method"], "server.trace.ssh_password");
        assert_eq!(
            security_event("firewall", &fw).unwrap()["labels"]["reason"],
            "server.trace.firewall_blocked"
        );
        let logged =
            security_event("firewall", &row("IN=ens3 SRC=192.0.2.5 PROTO=TCP DPT=443")).unwrap();
        assert_eq!(logged["labels"]["reason"], "server.trace.firewall_logged");
        assert_eq!(logged["method"], "TCP");
        assert_eq!(security_event("firewall", &fw).unwrap()["port"], 443);
        assert!(security_event("ssh", &fw).is_none());
        assert!(security_event("firewall", &row("no network fields")).is_none());
        assert!(security_event("ssh", &row("Failed to start OpenSSH")).is_none());
        assert!(security_event("ssh", b"malformed").is_none());
        let long = row(&format!("Accepted publickey for {}", "ю".repeat(900)));
        let v = security_event("ssh", &long).unwrap();
        assert_eq!(v["message"].as_str().unwrap().chars().count(), 512);
    }
    #[test]
    fn broker_accepts_only_named_targets() {
        for value in [
            "systemd:nginx.service",
            "docker:my_api-1",
            "systemd:worker@prod.service",
        ] {
            assert!(restart_target(value).is_ok())
        }
        for value in [
            "systemd:../../a.service",
            "systemd:arivo.service",
            "systemd:ssh.service",
            "docker:-v",
            "docker:/bin/sh",
            "invalid",
        ] {
            assert!(restart_target(value).is_err())
        }
        assert!(
            serde_json::from_str::<Task>(r#"{"op":"restart","target":"docker:a","cmd":"extra"}"#)
                .is_err()
        );
    }
    #[tokio::test]
    async fn broker_verifies_peer_before_reading() {
        let (mut a, _) = UnixStream::pair().unwrap();
        let other = a.peer_cred().unwrap().uid().wrapping_add(1);
        assert!(
            serve_connection(&mut a, other, Path::new("/"))
                .await
                .is_err()
        );
    }
}
