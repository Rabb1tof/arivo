//! Root-owned one-use reviews and an independent 180s rollback. A transient
//! timer covers loss of the UI, panel or agent. A boot unit handles reboot.
use super::*;
use std::os::unix::fs::DirBuilderExt;

const REVIEWS: &str = "ssh-config-reviews";
const LAST: &str = "ssh-config-outcome.json";
const CAPTION: &str = "ssh-config-caption.json";
const JOURNAL_LIMIT: u64 = 4 * 1024 * 1024;
const RECOVERY: &str = "arivo-ssh-config-recover.service";
const UNIT: &str = "[Unit]
Description=Arivo SSH configuration rollback on startup
ConditionPathExists=/var/lib/arivo-executor/pending-ssh-config/state.json
After=local-fs.target
Before=ssh.service arivo.service arivo-agent.service
StartLimitIntervalSec=0
[Service]
Type=oneshot
UMask=0077
RuntimeDirectory=sshd
RuntimeDirectoryMode=0755
RuntimeDirectoryPreserve=yes
TimeoutStartSec=90
Restart=on-failure
RestartSec=10s
ExecStart=/usr/local/bin/arivo ssh-config-recover --boot
[Install]
WantedBy=multi-user.target
";

// Keep the exact legacy unit when no jail change is pending. A crash
// between updating this unit and publishing (or retiring) the journal
// still runs cleanup on the next boot. Never pull in a stopped Fail2ban.
fn protection_unit() -> String {
    UNIT.replace("/pending-ssh-config/state.json", "")
        .replace("Before=", "Before=fail2ban.service\nBefore=")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    nonce: uuid::Uuid,
    wall: i64,
    tick: u64,
    stamp: String,
}
impl Review {
    fn valid(&self) -> Result<bool> {
        let now = crate::now();
        let mono = host::monotonic()?;
        Ok(self.wall <= now
            && now - self.wall < PLAN_LIFE
            && self.tick <= mono
            && mono - self.tick < PLAN_LIFE as u64 * 1_000_000)
    }
}

fn proof_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn review(root: &Path, current: &Snapshot, proposal: &Draft) -> Result<Value> {
    let dir = root.join(REVIEWS);
    if !dir.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    host::trusted(&dir, true)?;
    let mut count = 0;
    for file in fs::read_dir(&dir)? {
        let file = file?;
        ensure!(
            file.file_type()?.is_file() && proof_id(&file.file_name().to_string_lossy()),
            crate::language::Msg("server.ssh.plan_dir")
        );
        let prior: Review = serde_json::from_slice(&runtime::read_limited(&file.path(), 2048)?)?;
        if prior.valid()? {
            count += 1
        } else {
            fs::remove_file(file.path())?;
        }
    }
    ensure!(count < 32, crate::language::Msg("server.ssh.plan_limit"));
    let review = Review {
        nonce: uuid::Uuid::new_v4(),
        wall: crate::now(),
        tick: host::monotonic()?,
        stamp: proposal.fingerprint.clone(),
    };
    let raw = serde_json::to_vec(&review)?;
    let plan = digest(&raw);
    write_atomic(&dir.join(&plan), raw, 0o600)?;
    let mut result = json!({"plan":plan,"prepared":review.wall,"expires":review.wall+PLAN_LIFE,"seconds":WINDOW,
        "kind":proposal.kind(),"before":current.effective.settings,"after":proposal.desired.settings,
        "port_change":proposal.port.as_ref().map(|p|json!({"source":current.origin.label(),"socket":p.socket.is_some(),"manual_firewall":p.manual,"port":proposal.desired.settings.port})),
        "verify_user":proposal.verify_user,"verify_password":proposal.verify_password,"user":proposal.user,"method":proposal.method,
        "summary":proposal.summary.english(),"labels":{"summary":proposal.summary}});
    if let Some(port) = &proposal.port {
        if let Some(source) = port.socket.as_ref().and_then(port::Socket::source) {
            result["port_change"]["socket_source"] = json!(source);
        }
        if let Some(change) = &port.protection {
            result["port_change"]["protection"] = change.summary();
        }
    }
    explain_lines(&mut result, "changes", &proposal.changes);
    explain_lines(&mut result, "warnings", &proposal.warnings);
    Ok(result)
}

fn authorize(root: &Path, proposal: &Draft, plan: &str) -> Result<PathBuf> {
    ensure!(proof_id(plan), DRIFT);
    let path = root.join(REVIEWS).join(plan);
    host::trusted(&path, false).map_err(|error| DRIFT.because(error))?;
    let bytes = runtime::read_limited(&path, 2048)?;
    ensure!(digest(&bytes) == plan, DRIFT);
    let review: Review = serde_json::from_slice(&bytes)?;
    ensure!(
        review.valid()?,
        crate::language::Msg("server.ssh.plan_expired")
    );
    ensure!(
        review.stamp == proposal.fingerprint,
        crate::language::Msg("server.ssh.new_plan")
    );
    Ok(path)
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Change {
    before: host::Document,
    candidate: String,
}

impl Change {
    fn new(before: &host::Document, after: &host::Document) -> Self {
        Self {
            before: before.clone(),
            candidate: digest(&after.text),
        }
    }
    fn check(&self, file: &Path) -> Result<bool> {
        let actual = host::read(file)?;
        if actual == self.before {
            return Ok(false);
        }
        ensure!(
            actual.mode == self.before.mode && digest(&actual.text) == self.candidate,
            crate::language::Msg("server.ssh.config_external")
        );
        Ok(true)
    }
    fn install(&self, file: &Path, next: &host::Document) -> Result<()> {
        ensure!(
            host::read(file)? == self.before
                && next.mode == self.before.mode
                && digest(&next.text) == self.candidate,
            DRIFT
        );
        if next == &self.before {
            return Ok(());
        }
        write_atomic(file, &next.text, next.mode)
    }
    fn restore(&self, file: &Path) -> Result<()> {
        if self.check(file)? {
            write_atomic(file, &self.before.text, self.before.mode)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fragment {
    name: String,
    change: Change,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProtectionRollback {
    Started,
    ListenerChecked,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Trial {
    ticket: String,
    machine: String,
    expires: i64,
    deadline: u64,
    summary: String,
    verify_user: String,
    #[serde(default)]
    verify_password: bool,
    user: String,
    method: String,
    keys: String,
    port: u16,
    ssh: Change,
    #[serde(default)]
    fragment: Option<Fragment>,
    #[serde(default)]
    socket: Option<port::Socket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    socket_target: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protection: Option<port_sync::Change>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protection_rollback: Option<ProtectionRollback>,
    pam: Option<Change>,
    prior: BTreeSet<String>,
    ready: u64,
    stamp: String,
}

fn timer(id: &str) -> String {
    format!("arivo-ssh-check-{id}")
}

fn key_stamp(state: &Snapshot, backup: &str, target: &str) -> Result<String> {
    let a = state.account(backup)?;
    let b = if target.is_empty() {
        None
    } else {
        Some(state.account(target)?)
    };
    Ok(digest(serde_json::to_vec(&(
        a.uid,
        &a.fingerprints,
        b.map(|u| (u.uid, &u.fingerprints)),
    ))?))
}

impl Trial {
    pub(super) fn recovery_reason(&self) -> Option<Msg> {
        self.protection_rollback.map(|phase| match phase {
            ProtectionRollback::Started => Msg("server.ssh_jail.sync_rollback"),
            ProtectionRollback::ListenerChecked => Msg("server.ssh_jail.sync_listener_checked"),
        })
    }

    fn rolling_back(&mut self, root: &Path, phase: ProtectionRollback) {
        if self.protection.is_none() || self.protection_rollback == Some(phase) {
            return;
        }
        // A failed progress write must not prevent the original rollback.
        // Atomic replacement retains a complete journal on either side.
        self.protection_rollback = Some(phase);
        if self.save(&journal(root)).is_err() {
            eprintln!("Arivo: {}", Msg("server.ssh_policy.save_failure"));
        }
    }

    fn save(&self, file: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() as u64 <= JOURNAL_LIMIT,
            Msg("server.ssh.recovery_record")
        );
        write_atomic(file, bytes, 0o600)
    }

    // Keep the original file only once. Derive the exact candidate again
    // during recovery, including after a crash between the two file writes.
    fn socket_edit(&self) -> Result<Option<port::Edit>> {
        let Some(socket) = &self.socket else {
            ensure!(self.socket_target.is_none(), DRIFT);
            return Ok(None);
        };
        ensure!(
            socket.port == self.port && self.socket_target != Some(self.port),
            DRIFT
        );
        let edit = socket.edit(self.socket_target.unwrap_or(self.port))?;
        ensure!(edit.is_some() == self.socket_target.is_some(), DRIFT);
        Ok(edit)
    }

    fn restored_files(&self) -> Result<()> {
        ensure!(
            host::read(&host::path(host::MAIN))? == self.ssh.before,
            Msg("server.ssh.restore_failed")
        );
        if let Some(part) = &self.fragment {
            ensure!(
                host::read(&port::path(&part.name)?)? == part.change.before,
                Msg("server.ssh.restore_port")
            );
        }
        if let Some(change) = &self.pam {
            ensure!(
                host::read(&host::path(host::PAM))? == change.before,
                Msg("server.ssh.restore_pam")
            );
        }
        if let Some(edit) = self.socket_edit()? {
            ensure!(
                host::read(&port::socket_path(&edit.name)?)? == edit.before,
                Msg("server.ssh.restore_port")
            );
        }
        Ok(())
    }

    fn kind(&self) -> &'static str {
        if self.user.is_empty() {
            "config"
        } else {
            "mfa"
        }
    }
    fn remaining(&self) -> i64 {
        let Ok(current) = host::monotonic() else {
            return 0;
        };
        (self.expires - crate::now())
            .min((self.deadline.saturating_sub(current) / 1_000_000) as i64)
            .clamp(0, WINDOW)
    }
    fn verify(&self, current: Option<&Snapshot>) -> (bool, bool, Option<Text>) {
        let Some(snapshot) = current else {
            return (
                false,
                false,
                if self.remaining() == 0 {
                    Some(Msg("server.ssh_policy.unconfirmed").into())
                } else {
                    Some(Msg("server.ssh_policy.unverified").into())
                },
            );
        };
        if self.ready == 0 {
            return (
                false,
                false,
                Some(Msg("server.ssh_policy.not_ready").into()),
            );
        }
        if self.remaining() == 0 {
            return (false, false, Some(Msg("server.ssh_policy.expired").into()));
        }
        if snapshot.stamp != self.stamp
            || key_stamp(snapshot, &self.verify_user, &self.user)
                .ok()
                .as_ref()
                != Some(&self.keys)
        {
            return (false, false, Some(Msg("server.ssh_policy.changed").into()));
        }
        let fresh = |name: &str| {
            snapshot.account(name).is_ok_and(|user| {
                snapshot.effective.settings.publickey
                    && user.key
                    && user.allowed
                    && host::verified(
                        user,
                        &snapshot.sessions,
                        &snapshot.history,
                        self.ready,
                        &self.prior,
                    )
                    .is_some()
            })
        };
        let admin = if self.verify_password {
            snapshot.account(&self.verify_user).is_ok_and(|user| {
                host::password_session(
                    user,
                    &snapshot.sessions,
                    &snapshot.history,
                    self.ready,
                    &self.prior,
                )
                .is_some()
            })
        } else {
            fresh(&self.verify_user)
        };
        let factor = self.user.is_empty() || fresh(&self.user);
        let reason = if !admin {
            let key = if self.verify_password {
                "server.ssh_policy.admin_password"
            } else {
                "server.ssh_policy.admin_key"
            };
            Some(Text {
                key,
                args: json!({"user":self.verify_user}),
            })
        } else if !factor {
            Some(Text {
                key: "server.ssh_policy.target_login",
                args: json!({"user":self.user}),
            })
        } else {
            None
        };
        (admin, factor, reason)
    }

    pub fn public(&self, root: &Path, snapshot: Option<&Snapshot>) -> Value {
        let (admin, extra, reason) = self.verify(snapshot);
        let mut row = json!({"ticket":self.ticket,"kind":self.kind(),"expires":self.expires,"seconds_left":self.remaining(),
            "summary":self.summary,"verify_user":self.verify_user,"verify_password":self.verify_password,"user":self.user,"method":self.method,
            "verified":admin&&extra,"backup_verified":admin,"factor_verified":extra});
        explain(&mut row, "reason", reason.as_ref());
        if let Some(change) = &self.protection {
            row["protection"] = change.summary();
        }
        if let Some(text) = caption(root, self) {
            row["labels"]["summary"] = json!(text);
        }
        row
    }
}

// Older executors reject extra fields in the recovery journal. Keep the
// optional caption separate, bounded and bound to its own trial. Missing
// or invalid presentation data never participates in recovery decisions.
fn caption(root: &Path, trial: &Trial) -> Option<Text> {
    let path = root.join(CAPTION);
    host::trusted(&path, false).ok()?;
    let data: Value = serde_json::from_slice(&runtime::read_limited(&path, 8192).ok()?).ok()?;
    if data["ticket"] != trial.ticket {
        return None;
    }
    Text::from_server(&data["summary"]).filter(|text| text.key.starts_with("server.ssh_policy."))
}

fn journal(root: &Path) -> PathBuf {
    root.join(PENDING).join("state.json")
}
pub(super) fn pending(root: &Path) -> Result<Option<Trial>> {
    let dir = root.join(PENDING);
    if !dir.try_exists()? {
        return Ok(None);
    }
    host::trusted(&dir, true)?;
    let jail = dir.join("jail-only");
    if jail.try_exists()? {
        ensure!(host::trusted(&jail, false)?.mode() & 0o777 == 0o600, DRIFT);
        let ticket = runtime::read_limited(&jail, 32)?;
        ensure!(valid_ticket(&ticket), DRIFT);
        return Ok(None);
    }
    let file = journal(root);
    host::trusted(&file, false)?;
    let value: Trial = serde_json::from_slice(&runtime::read_limited(&file, JOURNAL_LIMIT)?)?;
    ensure!(
        value.ticket.len() == 32 && value.ticket.bytes().all(|c| c.is_ascii_hexdigit()),
        crate::language::Msg("server.ssh.recovery_record")
    );
    Ok(Some(value))
}

pub(super) fn last(root: &Path) -> Value {
    runtime::read_limited(&root.join(LAST), 16384)
        .ok()
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
        .filter(Value::is_object)
        .map_or(
            Value::Null,
            |v| {
                let mut view=json!({"state":v["state"],"at":v["at"],"summary":v["summary"],"kind":v["kind"],"service":v["service"],"notice":v["notice"]});
                for key in ["summary","notice"] {
                    if let Some(text)=Text::from_server(&v["labels"][key]).filter(|text|text.key.starts_with("server.ssh_policy.")) {
                        view["labels"][key]=json!(text);
                    }
                }
                view
            },
        )
}

async fn prepare_recovery_unit(protection: bool) -> Result<()> {
    let unit = host::path(&format!("/etc/systemd/system/{RECOVERY}"));
    host::trusted(unit.parent().unwrap(), true)?;
    let ordered = protection_unit();
    let expected = if protection { ordered.as_str() } else { UNIT };
    if unit.is_symlink() || unit.try_exists()? {
        let current = host::read(&unit)?;
        ensure!(
            current.text == UNIT || current.text == ordered,
            crate::language::Msg("server.ssh.recovery_unit")
        );
        if current.text != expected {
            write_atomic(&unit, expected, current.mode)?;
        }
    } else {
        write_atomic(&unit, expected, 0o644)?;
    }
    // Enable updates the boot symlink. Refresh systemd exactly once and
    // verify its loaded unit before starting the user's rollback window.
    host::run(host::CTL, &["--no-reload", "enable", RECOVERY], 15, 8192)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.recovery_enable").because(error))?;
    host::run(host::CTL, &["daemon-reload"], 30, 8192)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.recovery_reload").because(error))?;
    let actual = host::run(
        host::CTL,
        &[
            "show",
            "--no-pager",
            "--property=LoadState,UnitFileState,FragmentPath,DropInPaths,NeedDaemonReload,Before",
            "--",
            RECOVERY,
        ],
        12,
        16384,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.recovery_verify").because(error))?;
    ensure!(
        [
            "LoadState=loaded",
            "UnitFileState=enabled",
            "NeedDaemonReload=no",
            "FragmentPath=/etc/systemd/system/arivo-ssh-config-recover.service"
        ]
        .iter()
        .all(|v| actual.lines().any(|line| line == *v))
            && host::read(&unit)?.text == expected
            && (!protection
                || host::property(&actual, "Before").is_some_and(|units| units
                    .split_ascii_whitespace()
                    .any(|u| u == "fail2ban.service")))
            && !actual
                .lines()
                .any(|line| line.starts_with("DropInPaths=") && line != "DropInPaths="),
        crate::language::Msg("server.ssh.recovery_boot")
    );
    Ok(())
}

async fn arm(ticket: &str) -> Result<()> {
    let name = timer(ticket);
    host::run(
        host::RUN,
        &[
            "--quiet",
            "--collect",
            "--no-ask-password",
            "--on-active=180s",
            "--timer-property=AccuracySec=1s",
            "--property=Restart=on-failure",
            "--property=RestartSec=10s",
            "--unit",
            &name,
            "--",
            "/usr/local/bin/arivo",
            "ssh-config-recover",
            "--ticket",
            ticket,
        ],
        15,
        8192,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.schedule").because(error))?;
    let status = host::system_status(&["is-active", &format!("{name}.timer")])
        .await
        .map_err(|error| crate::language::Msg("server.ssh.timer").because(error))?;
    ensure!(
        status.trim() == "active",
        crate::language::Msg("server.ssh.timer_failed")
    );
    Ok(())
}

fn valid_ticket(ticket: &[u8]) -> bool {
    ticket.len() == 32
        && ticket
            .iter()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(crate) async fn arm_protection(ticket: &str) -> Result<()> {
    ensure!(
        valid_ticket(ticket.as_bytes()),
        Msg("server.ssh.recovery_record")
    );
    prepare_recovery_unit(true).await?;
    arm(ticket).await
}

// Called only under the deployment lock. A cleanup error after committing
// a decision must never be treated as permission to repeat the operation.
pub(crate) async fn finish_protection(root: &Path) {
    #[cfg(test)]
    if TEST_HOST.try_with(|_| ()).is_err() {
        return;
    }
    if !matches!(root.join(PENDING).try_exists(), Ok(false)) {
        return;
    }
    let unit = host::path(&format!("/etc/systemd/system/{RECOVERY}"));
    if let Ok(doc) = host::read(&unit)
        && doc.text == protection_unit()
        && (write_atomic(&unit, UNIT, doc.mode).is_err()
            || host::run(host::CTL, &["daemon-reload"], 30, 8192)
                .await
                .is_err())
    {
        eprintln!("Arivo: {}", Msg("server.ssh.recovery_reload"));
    }
}

pub(crate) async fn disarm_protection(ticket: &str) {
    #[cfg(test)]
    if TEST_HOST.try_with(|_| ()).is_err() {
        return;
    }
    if valid_ticket(ticket.as_bytes()) {
        let _ = host::run(
            host::CTL,
            &["stop", "--no-block", &format!("{}.timer", timer(ticket))],
            5,
            1024,
        )
        .await;
    }
}

async fn clear(root: &Path, trial: &Trial, state: &str, live: bool) -> Result<()> {
    let mut record =
        json!({"at":crate::now(),"kind":trial.kind(),"state":state,"summary":trial.summary});
    record["service"] = json!(if live { "active" } else { "inactive" });
    if !live {
        explain(
            &mut record,
            "notice",
            Some(&Msg("server.ssh_policy.inactive").presentation()),
        );
    }
    let closed = root.join(format!("closed-ssh-{}", uuid::Uuid::new_v4().simple()));
    fs::rename(root.join(PENDING), &closed)?;
    fs::File::open(root)?.sync_all()?;
    // A disconnected reply or maintenance failure after the rename must
    // never turn a completed decision into another configuration write.
    if let Some(text) = caption(root, trial) {
        record["labels"]["summary"] = json!(text);
    }
    if write_atomic(&root.join(LAST), serde_json::to_vec(&record)?, 0o600).is_err() {
        eprintln!("Arivo: {}", Msg("server.ssh_policy.save_failure"));
    }
    let _ = fs::remove_file(root.join(CAPTION));
    let _ = fs::remove_file(closed.join("state.json"));
    let _ = fs::remove_dir(&closed);
    disarm_protection(&trial.ticket).await;
    if trial.protection.is_some() {
        finish_protection(root).await;
    }
    Ok(())
}

// If the jail needs another recovery attempt, avoid switching SSH again
// once its original files, systemd state and actual listeners all match.
async fn listening(trial: &Trial, live: bool) -> Result<()> {
    let pid = if live {
        let service = host::service().await?;
        ensure!(
            service.port_reason.is_none() && service.activation == trial.socket,
            DRIFT
        );
        host::listeners(&service, trial.port, None).await?;
        Some(service.pid)
    } else {
        if let Some(socket) = &trial.socket {
            let report = host::system_status(port::SOCKET_QUERY).await?;
            ensure!(&port::Socket::parse(&report, true)? == socket, DRIFT);
        }
        None
    };
    if let Some(socket) = &trial.socket {
        let lines = host::run("/usr/bin/ss", &["-H", "-ltnp"], 8, 2 * 1024 * 1024).await?;
        socket.bound(&lines, pid)?;
    }
    Ok(())
}

async fn restore(root: &Path, mut trial: Trial, reason: &str) -> Result<()> {
    if trial.protection_rollback.is_none() {
        trial.rolling_back(root, ProtectionRollback::Started);
    }
    let main = host::path(host::MAIN);
    let pam = host::path(host::PAM);
    let mut changed = trial.ssh.check(&main)?;
    if let Some(part) = &trial.fragment {
        changed |= part.change.check(&port::path(&part.name)?)?;
    }
    if let Some(change) = &trial.pam {
        changed |= change.check(&pam)?;
    }
    let socket_edit = trial.socket_edit()?;
    if let Some(edit) = &socket_edit {
        changed |= Change::new(&edit.before, &edit.after).check(&port::socket_path(&edit.name)?)?;
    }
    if !host::live_for_restore().await? {
        host::prepare_inactive_check()?;
    }
    let scratch = tempfile::Builder::new()
        .prefix("verify-ssh-")
        .tempdir_in(root)?;
    let baseline = port::validation_file(
        scratch.path(),
        &trial.ssh.before.text,
        trial
            .fragment
            .as_ref()
            .map(|part| (part.name.as_str(), &part.change.before)),
    )?;
    host::syntax(&baseline).await?;
    // Preserve the second factor throughout transitions between two files.
    // Strengthen PAM before re-enabling a requirement in sshd, weaken it
    // only after the requirement has been removed by a verified reload.
    if trial.method == "off"
        && let Some(change) = &trial.pam
    {
        change.restore(&pam)?;
    }
    if let Some(part) = &trial.fragment {
        part.change.restore(&port::path(&part.name)?)?;
    }
    trial.ssh.restore(&main)?;
    if let Some(edit) = &socket_edit {
        Change::new(&edit.before, &edit.after).restore(&port::socket_path(&edit.name)?)?;
    }
    host::syntax(&main).await?;
    let service_live = host::live_for_restore().await?;
    let needs_switch =
        changed || trial.protection.is_none() || listening(&trial, service_live).await.is_err();
    let active_socket = if let Some(socket) = &trial.socket {
        !needs_switch
            || socket
                .activate(
                    trial.port,
                    service_live,
                    trial.ready == 0 || trial.machine != host::machine(root)?,
                )
                .await?
    } else {
        if needs_switch && service_live {
            host::reload().await?;
            host::wait_ready(trial.port).await?;
        }
        false
    };
    if trial.method != "off"
        && let Some(change) = &trial.pam
    {
        change.restore(&pam)?;
    }
    trial.restored_files()?;
    let listener = if trial.protection.is_some() && service_live {
        // A retry that needed no switch already checked the listener above.
        let verified = if needs_switch {
            listening(&trial, true).await
        } else {
            Ok(())
        };
        if verified.is_ok() {
            trial.rolling_back(root, ProtectionRollback::ListenerChecked);
        }
        verified
    } else {
        Ok(())
    };
    if let Some(change) = &trial.protection {
        change.restore().await?;
        // The jail reload can outlast the first check. Keep recovery armed
        // if the listener or files drifted. Never start a stopped daemon.
        let verified = async {
            listener?;
            ensure!(host::live_for_restore().await? == service_live, DRIFT);
            if service_live || active_socket {
                listening(&trial, service_live).await?;
            } else if let Some(socket) = &trial.socket {
                let report = host::system_status(port::SOCKET_QUERY).await?;
                ensure!(
                    host::property(&report, "ActiveState") == Some("inactive")
                        && &port::Socket::parse(&report, false)? == socket,
                    DRIFT
                );
            }
            trial.restored_files()
        }
        .await;
        if verified.is_err() {
            trial.rolling_back(root, ProtectionRollback::Started);
        }
        verified?;
    }
    clear(root, &trial, reason, service_live).await
}

async fn rollback<T>(root: &Path, trial: Trial, failure: anyhow::Error) -> Result<T> {
    restore(root, trial, "reverted")
        .await
        .map_err(|error| Msg("server.ssh.rollback_failed").because(error))?;
    bail!(Text {
        key: "server.detail.ssh",
        args: json!({"failure": crate::problem::detail(&failure)})
    })
}

pub(super) async fn apply(
    root: &Path,
    current: Snapshot,
    proposal: Draft,
    token: &str,
) -> Result<Snapshot> {
    let review = authorize(root, &proposal, token)?;
    let protection = proposal
        .port
        .as_ref()
        .is_some_and(|p| p.protection.is_some());
    let result = apply_review(root, current, proposal, review, protection).await;
    if protection && result.is_err() {
        finish_protection(root).await;
    }
    result
}

async fn apply_review(
    root: &Path,
    current: Snapshot,
    proposal: Draft,
    review: PathBuf,
    protection: bool,
) -> Result<Snapshot> {
    let pam = match (&current.pam.data, &proposal.pam) {
        (Some(old), Some(new)) if old != new => Some(Change::new(old, new)),
        _ => None,
    };
    prepare_recovery_unit(protection).await?;
    // Enabling recovery refreshes systemd. A changed listener, generated
    // address, or session must fail before arming or publishing a trial.
    if let Some(port) = &proposal.port {
        let service = host::service().await?;
        ensure!(
            service.pid == current.service.pid
                && service.port_reason.is_none()
                && service.socket == current.service.socket
                && service.activation == port.socket,
            DRIFT
        );
        ensure!(
            host::read(&host::path(host::MAIN))? == current.main
                && host::includes(&current.base, None)?.files == current.includes.files,
            DRIFT
        );
        host::listeners(
            &service,
            current.effective.settings.port,
            Some(proposal.desired.settings.port),
        )
        .await?;
        ensure!(
            host::sessions(current.effective.settings.port)
                .await?
                .iter()
                .any(|s| s.stamp() == port.control),
            crate::language::Msg("server.ssh.session_closed")
        );
    }
    let mut trial = Trial {
        ticket: uuid::Uuid::new_v4().simple().to_string(),
        machine: host::machine(root)?,
        expires: crate::now() + WINDOW,
        deadline: host::monotonic()? + WINDOW as u64 * 1_000_000,
        summary: proposal.summary.english(),
        verify_user: proposal.verify_user.clone(),
        verify_password: proposal.verify_password,
        user: proposal.user.clone(),
        method: proposal.method.clone(),
        keys: key_stamp(&current, &proposal.verify_user, &proposal.user)?,
        port: current.effective.settings.port,
        ssh: Change::new(&current.main, &proposal.next),
        fragment: proposal
            .port
            .as_ref()
            .and_then(|p| p.edit.as_ref())
            .map(|e| Fragment {
                name: e.name.clone(),
                change: Change::new(&e.before, &e.after),
            }),
        socket: proposal.port.as_ref().and_then(|p| p.socket.clone()),
        socket_target: proposal
            .port
            .as_ref()
            .and_then(|p| p.socket.as_ref())
            .and_then(port::Socket::source)
            .map(|_| proposal.desired.settings.port),
        protection: proposal.port.as_ref().and_then(|p| p.protection.clone()),
        protection_rollback: None,
        pam,
        prior: current.sessions.iter().map(host::Session::stamp).collect(),
        ready: 0,
        stamp: String::new(),
    };
    let scratch = tempfile::Builder::new()
        .prefix("arm-ssh-")
        .tempdir_in(root)?;
    fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
    trial.save(&scratch.path().join("state.json"))?;
    arm(&trial.ticket).await?;
    fs::remove_file(review)?;
    fs::rename(scratch.path(), root.join(PENDING))?;
    fs::File::open(root)?.sync_all()?;
    if let Ok(bytes) =
        serde_json::to_vec(&json!({"ticket":trial.ticket,"summary":proposal.summary}))
        && bytes.len() <= 8192
    {
        let _ = write_atomic(&root.join(CAPTION), bytes, 0o600);
    }
    let main = host::path(host::MAIN);
    let pam = host::path(host::PAM);
    let result = async {
        ensure!(trial.remaining() > 60, DRIFT);
        let socket_edit = trial.socket_edit()?;
        if let Some(edit) = &socket_edit {
            ensure!(
                host::read(&port::socket_path(&edit.name)?)? == edit.before,
                DRIFT
            );
        }
        if trial.method == "totp"
            && let (Some(change), Some(next)) = (&trial.pam, &proposal.pam)
        {
            change.install(&pam, next)?;
        }
        trial.ssh.install(&main, &proposal.next)?;
        if let Some(part) = &trial.fragment {
            let edit = proposal
                .port
                .as_ref()
                .and_then(|p| p.edit.as_ref())
                .ok_or(DRIFT)?;
            part.change.install(&port::path(&part.name)?, &edit.after)?;
        }
        if let Some(edit) = &socket_edit {
            Change::new(&edit.before, &edit.after)
                .install(&port::socket_path(&edit.name)?, &edit.after)?;
        }
        host::syntax(&main).await?;
        validate_effective(&main, &proposal.desired, &proposal.users, true).await?;
        if let Some(socket) = &trial.socket {
            socket
                .activate(proposal.desired.settings.port, true, false)
                .await?;
        } else {
            host::reload().await?;
            host::wait_ready(proposal.desired.settings.port).await?;
        }
        if let Some(change) = &trial.protection {
            // Includes verification of the effective action and SSH port.
            change.apply().await?;
        }
        if let Some(port) = &proposal.port {
            ensure!(
                host::sessions(trial.port)
                    .await?
                    .iter()
                    .any(|s| s.stamp() == port.control),
                crate::language::Msg("server.ssh.session_interrupted")
            );
        }
        if trial.method == "off"
            && let (Some(change), Some(next)) = (&trial.pam, &proposal.pam)
        {
            change.install(&pam, next)?;
        }
        let after = inspect(root, false).await?;
        let mut expected = current.includes.files;
        if let Some(edit) = proposal.port.as_ref().and_then(|p| p.edit.as_ref()) {
            expected.insert(edit.name.clone(), edit.after.clone());
        }
        ensure!(after.includes.files == expected, DRIFT);
        if let Some(socket) = &trial.socket {
            ensure!(after.service.port_reason.is_none(), DRIFT);
            socket.expect(
                after.service.activation.as_ref().ok_or(DRIFT)?,
                proposal.desired.settings.port,
            )?;
        }
        ensure!(
            after.main == proposal.next
                && after.pam.data == proposal.pam
                && after.effective.settings == proposal.desired.settings
                && key_stamp(&after, &trial.verify_user, &trial.user)? == trial.keys,
            crate::language::Msg("server.ssh.apply_drift")
        );
        trial
            .prior
            .extend(after.sessions.iter().map(host::Session::stamp));
        trial.stamp.clone_from(&after.stamp);
        trial.ready = host::monotonic()?;
        ensure!(
            trial.remaining() > 15,
            crate::language::Msg("server.ssh.almost_expired")
        );
        trial.save(&journal(root))?;
        Ok::<_, anyhow::Error>(after)
    }
    .await;
    if let Err(failure) = result {
        return rollback(root, trial, failure).await;
    }
    result
}

pub(super) async fn finish(root: &Path, ticket: &str, mfa: bool, commit: bool) -> Result<()> {
    let trial = pending(root)?.ok_or(crate::language::Msg("server.ssh.completed"))?;
    ensure!(
        ticket == trial.ticket && mfa == !trial.user.is_empty(),
        crate::language::Msg("server.ssh.other_plan")
    );
    if !commit {
        return restore(root, trial, "reverted").await;
    }
    if let Some(reason) = trial.recovery_reason() {
        bail!(reason);
    }
    ensure!(
        trial.remaining() > 0 && trial.machine == host::machine(root)?,
        DRIFT
    );
    let check_login = async || -> Result<()> {
        let snapshot = inspect(root, false).await?;
        let (admin, target, reason) = trial.verify(Some(&snapshot));
        ensure!(admin && target, reason.unwrap_or_else(|| DRIFT.into()));
        if trial.verify_user != "root" {
            sudo_stamp(&trial.verify_user).await?;
        }
        Ok(())
    };
    check_login().await?;
    // The journal, never a caller-provided flag, decides whether the
    // protection grant and the effective Fail2ban action need rechecking.
    if let Some(change) = &trial.protection {
        if let Err(failure) = change.verify().await {
            return rollback(root, trial, failure).await;
        }
        // The jail check runs several commands. The listener alone cannot
        // prove an unchanged socket drop-in or a still-live control session.
        check_login().await?;
        change.verify_file()?;
    }
    ensure!(trial.remaining() > 0, DRIFT);
    clear(root, &trial, "confirmed", true).await
}

pub(super) async fn expire(root: &Path, ticket: Option<&str>, boot: bool) -> Result<()> {
    let Some(trial) = pending(root)? else {
        return Ok(());
    };
    if !boot && ticket != Some(&trial.ticket) {
        return Ok(());
    }
    restore(root, trial, "expired").await
}
