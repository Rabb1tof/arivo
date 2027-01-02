//! Move just the port of a recognised, idle sshd jail. A normal, scoped
//! reload retains tickets but can leave an already started action attached
//! to the previous port. Never restart, flush, set a command or edit a user's
//! jail. Both the independent repair and the SSH trial use the same checks.
use super::*;
use crate::{
    runtime,
    ssh_config::{self, trusted},
    util::write_atomic,
};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

#[path = "ssh_protection_filter.rs"]
mod filter;

#[cfg(test)]
#[path = "ssh_protection_port_tests.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::Fixture;

const FILE: &str = "/etc/fail2ban/jail.d/zz-arivo-sshd.local";
const PENDING: &str = "pending-ssh-config";
const REVIEWS: &str = "ssh-jail-reviews";
const DRIFT: Msg = Msg("server.ssh_jail.sync_drift");
const FILE_ERROR: Msg = Msg("server.ssh_jail.sync_file");
const UNSUPPORTED: Msg = Msg("server.ssh_jail.sync_action");
const ACTIVE: Msg = Msg("server.ssh_jail.sync_chain");
const BLOCKED: Msg = Msg("server.ssh_jail.sync_bans");
const CONFIG: Msg = Msg("server.ssh_jail.sync_config");
const FILTER: Msg = Msg("server.ssh_jail.sync_filter");
const RECOVERY: Msg = Msg("server.ssh_jail.sync_recovery");
const REVIEW: Msg = Msg("server.ssh.review");
const STALE: Msg = Msg("server.ssh.stale");

fn authorize(coordinated: bool) -> Result<()> {
    #[cfg(test)]
    if let Ok(allowed) = tests::HOST.try_with(Fixture::authorized) {
        ensure!(allowed, Msg("server.ssh_jail.sync_permission"));
        return Ok(());
    }
    let (action, data) = if coordinated {
        ("ssh-config-plan", json!({"sync_protection":true}))
    } else {
        ("ssh-protection-plan", json!({"action":"sync-port"}))
    };
    crate::local_policy::authorize(&broker::Task::SshAccess {
        action: action.into(),
        data,
    })
    .map_err(|_| Msg("server.ssh_jail.sync_permission").into())
}

fn managed() -> PathBuf {
    #[cfg(test)]
    if let Ok(file) = tests::HOST.try_with(Fixture::file) {
        return file;
    }
    PathBuf::from(FILE)
}

fn document(port: u16) -> String {
    format!("# Managed by Arivo. SSH protection.\n[sshd]\nport = {port}\n")
}

// Only a previous Arivo document can be replaced. The recovery journal
// stores its numeric value, never arbitrary file contents or a file path.
fn existing() -> Result<Option<u16>> {
    let file = managed();
    let dir = file.parent().ok_or(FILE_ERROR)?;
    trusted(dir.parent().ok_or(FILE_ERROR)?, true)?;
    trusted(dir, true)?;
    if fs::symlink_metadata(&file).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Ok(None);
    }
    ensure!(trusted(&file, false)?.mode() & 0o777 == 0o600, FILE_ERROR);
    let bytes = runtime::read_limited(&file, 128)?;
    let port = std::str::from_utf8(&bytes)?
        .lines()
        .last()
        .and_then(|s| s.strip_prefix("port = "))
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&p| p > 0 && bytes == document(p).as_bytes())
        .ok_or(FILE_ERROR)?;
    Ok(Some(port))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Method {
    Nftables,
    IptablesMultiport,
    IptablesMultiportV1,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Self::Nftables => "nftables",
            Self::IptablesMultiport | Self::IptablesMultiportV1 => "iptables-multiport",
        }
    }

    // SHA-256 of exactly the one "multi-set, sshd, action" record from
    // fail2ban-client -d, with the port values normalised to "ssh".
    // This also pins stop, flush, IPv6 and the *absence* of reload hooks.
    // Unknown package variants stay read-only. Verify in the guest lab.
    fn standard(self, line: &str, port: &str) -> bool {
        let (source, original, count, stamp) = match self {
            // Debian 13, Ubuntu 24.04 and 26.x, fail2ban 1.0.2 and 1.1.0
            Self::Nftables => (
                format!("echo '{port}'"),
                "echo 'ssh'",
                2,
                "eb6d32ba1debc3e43197874fff7bf7f8762805b0890cdcff91d96a919971818d",
            ),
            // Ubuntu 22.04, fail2ban 0.11.2-6
            Self::IptablesMultiport => (
                format!("--dports {port} "),
                "--dports ssh ",
                2,
                "f38d93c3b1af010272b3d2b911a424671624064f091e26980cf6eba74be861c4",
            ),
            // Debian 12, fail2ban 1.0.2-2 also checks INPUT in start and check.
            Self::IptablesMultiportV1 => (
                format!("--dports {port} "),
                "--dports ssh ",
                4,
                "d99982325ba3124c3138da7c41114e8d0083d6123e3c8a89a0c1f500199143e7",
            ),
        };
        let field = format!("['port', '{port}']");
        line.matches(&source).count() == count
            && line.matches(&field).count() == 1
            && digest(
                line.replace(&source, original)
                    .replace(&field, "['port', 'ssh']"),
            ) == stamp
    }

    async fn idle(self, run: &impl AsyncFn(&str, &[&str]) -> Result<String>) -> Result<()> {
        // These are the only names in the pinned stock actions above. Check
        // both families. Failure to query the kernel never means "no chain".
        let clean = match self {
            Self::Nftables => {
                let tables = run("/usr/sbin/nft", &["list", "tables"]).await?;
                let mut present = false;
                for row in tables.lines() {
                    let mut fields = row.split_ascii_whitespace();
                    ensure!(fields.next() == Some("table"), ACTIVE);
                    let family = fields.next().ok_or(ACTIVE)?;
                    let name = fields.next().ok_or(ACTIVE)?;
                    ensure!(fields.next().is_none() && !name.contains('"'), ACTIVE);
                    present |= family == "inet" && name == "f2b-table";
                }
                if present {
                    let table =
                        run("/usr/sbin/nft", &["list", "table", "inet", "f2b-table"]).await?;
                    table.starts_with("table inet f2b-table {")
                        && table.ends_with('}')
                        && !table.contains("addr-set-sshd")
                        && !table.contains("addr6-set-sshd")
                } else {
                    true
                }
            }
            Self::IptablesMultiport | Self::IptablesMultiportV1 => {
                for cmd in ["/usr/sbin/iptables-save", "/usr/sbin/ip6tables-save"] {
                    let rules = run(cmd, &["-t", "filter"]).await?;
                    ensure!(
                        rules.lines().any(|l| l == "*filter")
                            && rules.lines().any(|l| l == "COMMIT")
                            && !rules.contains("f2b-sshd"),
                        ACTIVE
                    );
                }
                true
            }
        };
        ensure!(clean, ACTIVE);
        Ok(())
    }
}

fn seconds(value: &str) -> Option<i64> {
    let v = value
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .unwrap_or(value);
    let (number, factor) = match v.as_bytes().last()? {
        b's' => (&v[..v.len() - 1], 1),
        b'm' => (&v[..v.len() - 1], 60),
        b'h' => (&v[..v.len() - 1], 3600),
        b'd' => (&v[..v.len() - 1], 86400),
        _ => (v, 1),
    };
    number.parse::<i64>().ok()?.checked_mul(factor)
}

// Even "reload sshd" replaces the jail when switching backends. Confirm
// the same stock log source on disk and in the daemon, and check the ban
// count again after reading the compiled configuration.
fn source_matches(dump: &str, status: &str) -> Result<()> {
    let read = |key: &str| {
        let mut values = status
            .lines()
            .filter_map(|s| s.split_once(key).map(|(_, v)| v.trim()));
        let value = values.next()?;
        values.next().is_none().then_some(value)
    };
    ensure!(read("Currently banned:") == Some("0"), BLOCKED);
    let mut backends = dump.lines().filter(|l| l.starts_with("['add', 'sshd', "));
    let files = read("File list:");
    let journal = read("Journal matches:");
    ensure!(files.is_some() != journal.is_some(), CONFIG);
    let source = match backends.next() {
        Some("['add', 'sshd', 'auto']") if files == Some("/var/log/auth.log") => (
            "['set', 'sshd', 'addlogpath', ",
            "['set', 'sshd', 'addlogpath', '/var/log/auth.log', 'head']",
        ),
        Some("['add', 'sshd', 'systemd']") => {
            // Ubuntu 26.04 now names ssh.service in the package filter.
            // Both names are supported, but a reload may never switch them.
            let record = match journal {
                Some("_SYSTEMD_UNIT=sshd.service + _COMM=sshd") => {
                    "['set', 'sshd', 'addjournalmatch', '_SYSTEMD_UNIT=sshd.service', '+', '_COMM=sshd']"
                }
                Some("_SYSTEMD_UNIT=ssh.service + _COMM=sshd") => {
                    "['set', 'sshd', 'addjournalmatch', '_SYSTEMD_UNIT=ssh.service', '+', '_COMM=sshd']"
                }
                _ => bail!(CONFIG),
            };
            ("['set', 'sshd', 'addjournalmatch', ", record)
        }
        _ => bail!(CONFIG),
    };
    ensure!(
        backends.next().is_none()
            && dump
                .lines()
                .filter(|l| l.starts_with(source.0))
                .eq([source.1])
            && dump
                .lines()
                .any(|l| l == "['set', 'sshd', 'ignorecommand', '']"),
        CONFIG
    );
    Ok(())
}

// Parse a bounded subset of the client's plain dump. Never evaluate Python,
// extract a shell command for execution, or return the dump to the caller.
// A reload must not silently revert stricter live settings from the panel.
fn compiled(dump: &str, method: Method, rules: &Rules, raw: &str) -> Result<String> {
    let one = |prefix: &str| -> Result<&str> {
        let mut lines = dump.lines().filter(|l| l.starts_with(prefix));
        let row = lines.next().ok_or(CONFIG)?;
        ensure!(lines.next().is_none(), CONFIG);
        Ok(row)
    };
    ensure!(one("['start', 'sshd'")? == "['start', 'sshd']", CONFIG);
    ensure!(
        one("['set', 'sshd', 'addaction'")?
            == format!("['set', 'sshd', 'addaction', '{}']", rules.action),
        UNSUPPORTED
    );
    let action = one("['multi-set', 'sshd', 'action'")?;
    ensure!(
        !dump
            .lines()
            .any(|l| l.starts_with("['set', 'sshd', 'action'"))
            && method.standard(action, raw),
        UNSUPPORTED
    );
    for (name, value) in [
        ("maxretry", rules.maxretry),
        ("findtime", rules.findtime),
        ("bantime", rules.bantime),
    ] {
        let prefix = format!("['set', 'sshd', '{name}', ");
        let v = one(&prefix)?
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(']'))
            .and_then(seconds);
        ensure!(value > 0 && v == Some(value), CONFIG);
    }
    let mut ignored = BTreeSet::new();
    for line in dump.lines() {
        ensure!(
            !line.starts_with("['set', 'sshd', 'bantime.")
                && !line.starts_with("['multi-set', 'sshd', 'addignoreip'"),
            CONFIG
        );
        if let Some(items) = line.strip_prefix("['set', 'sshd', 'addignoreip', '") {
            for item in items.strip_suffix("']").ok_or(CONFIG)?.split("', '") {
                ignored.insert(network(item).map_err(|_| CONFIG)?);
            }
        }
    }
    ensure!(
        ignored
            == rules
                .ignored
                .iter()
                .map(|s| network(s))
                .collect::<Result<BTreeSet<_>>>()?,
        CONFIG
    );
    // Compare the entire compiled configuration excluding only the validated
    // action record. That record is checked again for the exact expected port.
    Ok(digest(dump.replace(action, "sshd:stock-action")))
}

fn listener(ports: &SshPorts) -> Result<u16> {
    ensure!(!ports.incomplete, Msg("server.ssh_jail.unavailable"));
    let port = ports.listening.first().copied().unwrap_or_default();
    ensure!(
        port != 0 && ports.comparison(port) == "match",
        ports.reason(port.max(1))
    );
    Ok(port)
}

fn supported(status: &Status) -> Result<(&Rules, Method)> {
    ensure!(
        status.installed
            && status.running
            && status.jails_known
            && status.jails.iter().any(|j| j == "sshd"),
        status.reason()
    );
    ensure!(status.blocked_known && status.blocked.is_empty(), BLOCKED);
    let rules = status.rules.as_ref().ok_or(UNSUPPORTED)?;
    let method = match rules.action.as_str() {
        "nftables" if status.writable => Method::Nftables,
        "iptables-multiport" if status.legacy => Method::IptablesMultiport,
        "iptables-multiport" if status.writable => Method::IptablesMultiportV1,
        _ => bail!(UNSUPPORTED),
    };
    ensure!(rules.port > 0, UNSUPPORTED);
    Ok((rules, method))
}

async fn check_files(method: Method, rules: &Rules, raw: &str) -> Result<String> {
    #[cfg(test)]
    if let Ok(result) = tests::HOST.try_with(|h| h.check_files(raw)) {
        return result;
    }
    ensure!(service().await?, CONFIG);
    trusted(Path::new(CLIENT), false).map_err(|_| CONFIG)?;
    run_command(CLIENT, &["-t"]).await.map_err(|_| CONFIG)?;
    let active = filter::read(program(CLIENT).arg("-i")).await?;
    let status = run_command(CLIENT, &["status", "sshd"])
        .await
        .map_err(|_| CONFIG)?;
    // Read the compiled files last so that no subsequent child process
    // separates their validation from a possible scoped reload.
    let dump = run_command(CLIENT, &["-d"]).await.map_err(|_| CONFIG)?;
    source_matches(&dump, &status)?;
    filter::validate(&dump, &active)?;
    compiled(&dump, method, rules, raw)
}

async fn idle(method: Method) -> Result<()> {
    #[cfg(test)]
    if let Ok(result) = tests::HOST.try_with(Fixture::idle) {
        return result;
    }
    method.idle(&run_command).await.map_err(|_| ACTIVE.into())
}

async fn daemon() -> Result<Status> {
    #[cfg(test)]
    if let Ok(result) = tests::HOST.try_with(Fixture::status) {
        return Ok(result);
    }
    trusted(Path::new(CLIENT), false).map_err(|_| CONFIG)?;
    tokio::time::timeout(
        Duration::from_secs(22),
        inspect(true, &async |args: &[&str]| run_command(CLIENT, args).await),
    )
    .await
    .map_err(|_| CONFIG.into())
}

// Boot recovery runs before the jail. A stopped service is different from
// an unresponsive daemon or a service still changing state.
fn service_state(raw: &str) -> Result<bool> {
    let value = |key: &str| raw.lines().find_map(|line| line.strip_prefix(key));
    ensure!(
        value("Id=") == Some("fail2ban.service") && value("LoadState=") == Some("loaded"),
        CONFIG
    );
    match (
        value("ActiveState="),
        value("MainPID=").and_then(|v| v.parse::<u32>().ok()),
    ) {
        (Some("active"), Some(pid)) if pid > 1 => Ok(true),
        (Some("inactive"), Some(0)) => Ok(false),
        _ => bail!(CONFIG),
    }
}

async fn service() -> Result<bool> {
    #[cfg(test)]
    if let Ok(inactive) = tests::HOST.try_with(Fixture::inactive) {
        return Ok(!inactive);
    }
    let raw = run_command(
        "/usr/bin/systemctl",
        &[
            "show",
            "--no-pager",
            "--property=Id,LoadState,ActiveState,MainPID",
            "--",
            "fail2ban.service",
        ],
    )
    .await
    .map_err(|_| CONFIG)?;
    service_state(&raw)
}

async fn live_port() -> Result<u16> {
    #[cfg(test)]
    if let Ok(result) = tests::HOST.try_with(Fixture::listener) {
        return Ok(result);
    }
    listener(&ssh_ports(&run_command).await)
}

async fn reload() -> Result<()> {
    #[cfg(test)]
    if let Ok(result) = tests::HOST.try_with(Fixture::reload) {
        return result;
    }
    run_command(CLIENT, &["reload", "sshd"])
        .await
        .map_err(|_| CONFIG)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    from: u16,
    before: u16,
    service: bool,
    previous: Option<u16>,
    port: u16,
    action: Method,
    stamp: String,
}

fn raw(port: u16, service: bool) -> String {
    if service {
        "ssh".to_owned()
    } else {
        port.to_string()
    }
}

async fn preliminary(status: &Status) -> Result<(&Rules, Method, Option<u16>)> {
    let (rules, action) = supported(status)?;
    let previous = existing().map_err(|_| FILE_ERROR)?;
    ensure!(
        previous.is_none_or(|p| p == rules.port && !rules.service_name),
        CONFIG
    );
    idle(action).await?;
    Ok((rules, action, previous))
}

async fn assess(status: &Status, from: u16, port: u16) -> Result<Change> {
    let (rules, action, previous) = preliminary(status).await?;
    let stamp = check_files(action, rules, &raw(rules.port, rules.service_name)).await?;
    Ok(Change {
        from,
        before: rules.port,
        service: rules.service_name,
        previous,
        port,
        action,
        stamp,
    })
}

pub(super) async fn annotate(
    root: &Path,
    status: &Status,
    ports: &SshPorts,
    protection: &mut Value,
) {
    let target = listener(ports).ok();
    let current = status.rules.as_ref().map(|r| r.port).filter(|p| *p > 0);
    let mut view = json!({"supported":true,"available":false,"can_follow":false,
        "current":current,"target":target,"source":FILE,"action":status.rules.as_ref().map(|r|&r.action)});
    let check = async {
        if ssh_config::guard(root).is_err() {
            let reason = match ssh_config::protection_notice(root) {
                Ok(Some((kind, reason))) => {
                    protection["protection_recovery"] = json!(true);
                    protection["protection_recovery_kind"] = json!(kind);
                    reason
                }
                Ok(None) => Msg("server.ssh.pending"),
                Err(_) => Msg("server.ssh.recovery_record"),
            };
            protection["writable"] = json!(false);
            protection["can_unban"] = json!(false);
            protection["reason"] = json!(reason.english());
            protection["labels"]["reason"] = json!(reason.presentation());
            bail!(reason);
        }
        authorize(false)?;
        let port = listener(ports)?;
        let (rules, _, _) = preliminary(status).await?;
        Ok(rules.port != port)
    }
    .await;
    match check {
        Ok(available) => {
            view["preliminary"] = json!(true);
            view["available"] = json!(available);
            view["can_follow"] = json!(authorize(true).is_ok());
        }
        Err(error) => {
            let reason = crate::problem::detail(&error);
            view["reason"] = json!(reason.english());
            view["labels"]["reason"] = json!(reason);
        }
    }
    protection["port_sync"] = view;
}

pub(crate) async fn prepare(old_port: u16, new_port: u16) -> Result<Change> {
    authorize(true)?;
    ensure!(
        old_port != 0 && new_port != 0 && new_port != old_port && live_port().await? == old_port,
        DRIFT
    );
    assess(&daemon().await?, old_port, new_port).await
}

impl Change {
    pub(crate) fn summary(&self) -> Value {
        json!({"before":self.before,"port":self.port,"source":FILE,"action":self.action.name()})
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.from > 0
                && self.port > 0
                && self.before > 0
                && self
                    .previous
                    .is_none_or(|p| p == self.before && !self.service)
                && self.stamp.len() == 64
                && self.stamp.bytes().all(|c| c.is_ascii_hexdigit()),
            RECOVERY
        );
        Ok(())
    }

    async fn ready(&self) -> Result<()> {
        self.validate()?;
        authorize(self.from != self.port)?;
        ensure!(
            assess(&daemon().await?, self.from, self.port).await? == *self
                && live_port().await? == self.port
                && existing()? == self.previous,
            DRIFT
        );
        Ok(())
    }

    pub(crate) async fn apply(&self) -> Result<()> {
        self.ready().await?;
        if self.port == self.before {
            return Ok(());
        }
        self.install().await
    }

    async fn install(&self) -> Result<()> {
        authorize(self.from != self.port)?;
        // Arming the independent timer can take several seconds after the
        // initial standalone review. Refuse a changed listener before writing.
        if self.from == self.port {
            ensure!(live_port().await? == self.port, DRIFT);
        }
        ensure!(existing()? == self.previous, DRIFT);
        write_atomic(&managed(), document(self.port), 0o600)?;
        let status = daemon().await?;
        let (rules, action) = supported(&status)?;
        ensure!(
            rules.port == self.before
                && rules.service_name == self.service
                && action == self.action,
            DRIFT
        );
        idle(action).await?;
        ensure!(
            check_files(action, rules, &self.port.to_string()).await? == self.stamp,
            DRIFT
        );
        authorize(self.from != self.port)?;
        ensure!(existing()? == Some(self.port), DRIFT);
        reload().await?;
        self.verify().await
    }

    pub(crate) fn verify_file(&self) -> Result<()> {
        let expected = if self.port == self.before {
            self.previous
        } else {
            Some(self.port)
        };
        ensure!(existing()? == expected, DRIFT);
        Ok(())
    }

    pub(crate) async fn verify(&self) -> Result<()> {
        if self.port == self.before {
            return self.ready().await;
        }
        self.validate()?;
        authorize(self.from != self.port)?;
        let status = daemon().await?;
        let current = assess(&status, self.from, self.port).await?;
        ensure!(
            current.action == self.action
                && current.stamp == self.stamp
                && current.previous == Some(self.port)
                && current.before == self.port
                && !current.service
                && live_port().await? == self.port,
            DRIFT
        );
        self.verify_file()
    }

    // Rollback is independent of panel availability and of permissions that
    // may since have been revoked. Do not start a service that is stopped at
    // boot, overwrite an outside edit or remove a ban to make rollback fit.
    pub(crate) async fn restore(&self) -> Result<()> {
        self.validate()?;
        if self.port == self.before {
            return Ok(());
        }
        let current = existing()?;
        if current != self.previous {
            ensure!(current == Some(self.port), FILE_ERROR);
            match self.previous {
                Some(port) => write_atomic(&managed(), document(port), 0o600)?,
                None => {
                    let file = managed();
                    fs::remove_file(&file)?;
                    fs::File::open(file.parent().ok_or(FILE_ERROR)?)?.sync_all()?;
                }
            }
        }
        ensure!(existing()? == self.previous, FILE_ERROR);
        if !service().await? {
            return Ok(());
        }
        let status = daemon().await?;
        // The timer may run before the first write or after a successful
        // reload back to the original port. A new ban on that original rule
        // is not grounds to reload the jail or to hold the SSH journal.
        if status.rules.as_ref().is_some_and(|r| {
            r.port == self.before
                && r.service_name == self.service
                && r.action == self.action.name()
                && status.legacy == (self.action == Method::IptablesMultiport)
        }) {
            return Ok(());
        }
        let (rules, action) = supported(&status)?;
        idle(action).await?;
        ensure!(
            action == self.action
                && check_files(action, rules, &raw(self.before, self.service)).await? == self.stamp,
            DRIFT
        );
        ensure!(rules.port == self.port && !rules.service_name, DRIFT);
        reload().await?;
        ensure!(
            assess(&daemon().await?, self.from, self.port).await? == *self,
            RECOVERY
        );
        Ok(())
    }
}

// Standalone fixes use an executor-issued, single-use, short-lived review.
// Never derive authority from a caller's proposed port or action name.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    ticket: String,
    prepared: i64,
    actor: String,
    change: Change,
}

fn private(path: &Path) -> Result<Vec<u8>> {
    ensure!(trusted(path, false)?.mode() & 0o777 == 0o600, RECOVERY);
    runtime::read_limited(path, 2048)
}

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Review {
    fn valid(&self) -> bool {
        let t = now();
        self.prepared <= t && self.prepared > t - 120
    }

    fn result(&self, plan: &str) -> Value {
        let impact = Msg("server.ssh_jail.sync_impact").presentation();
        json!({"action":"sync-port","prepared":self.prepared,"plan":plan,"jail":"sshd",
            "before":self.change.before,"port":self.change.port,"source":FILE,"method":self.change.action.name(),
            "impact":impact.english(),"labels":{"impact":impact}})
    }

    fn save(&self, root: &Path) -> Result<String> {
        let dir = root.join(REVIEWS);
        if absent(&dir) {
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
        }
        trusted(&dir, true)?;
        let mut active = 0;
        for (index, entry) in fs::read_dir(&dir)?.enumerate() {
            ensure!(index < 64, Msg("server.ssh_jail.sync_limit"));
            let file = entry?;
            ensure!(hex(&file.file_name().to_string_lossy(), 64), DRIFT);
            let review: Self = serde_json::from_slice(&private(&file.path())?)?;
            if !review.valid() {
                fs::remove_file(file.path())?;
            } else {
                active += 1;
                ensure!(active < 32, Msg("server.ssh_jail.sync_limit"));
            }
        }
        let bytes = serde_json::to_vec(self)?;
        let plan = digest(&bytes);
        write_atomic(&dir.join(&plan), bytes, 0o600)?;
        Ok(plan)
    }

    fn load(root: &Path, plan: &str, actor: &str, prepared: &Value) -> Result<Self> {
        ensure!(hex(plan, 64), STALE);
        let dir = root.join(REVIEWS);
        trusted(&dir, true).map_err(|_| STALE)?;
        let path = dir.join(plan);
        let bytes = private(&path).map_err(|_| STALE)?;
        ensure!(digest(&bytes) == plan, STALE);
        let review: Self = serde_json::from_slice(&bytes)?;
        ensure!(
            review.valid() && *prepared == review.prepared && actor == review.actor,
            STALE
        );
        fs::remove_file(&path)?;
        fs::File::open(dir)?.sync_all()?;
        Ok(review)
    }

    async fn journal(&self, root: &Path) -> Result<()> {
        let dir = root.join(PENDING);
        ensure!(absent(&dir), Msg("server.ssh.pending"));
        let stage = tempfile::Builder::new()
            .prefix("staging-ssh-jail-")
            .tempdir_in(root)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o700))?;
        write_atomic(
            &stage.path().join("state.json"),
            serde_json::to_vec(self)?,
            0o600,
        )?;
        write_atomic(&stage.path().join("jail-only"), &self.ticket, 0o600)?;
        #[cfg(test)]
        let armed = tests::HOST.try_with(Fixture::timer).is_ok();
        #[cfg(not(test))]
        let armed = false;
        if !armed {
            ssh_config::arm_protection(&self.ticket).await?;
        }
        ensure!(self.valid() && absent(&dir), STALE);
        fs::rename(stage.path(), dir)?;
        fs::File::open(root)?.sync_all()?;
        Ok(())
    }
}

fn close(root: &Path) -> Result<()> {
    let closed = root.join(format!("closed-ssh-jail-{}", Uuid::new_v4().simple()));
    fs::rename(root.join(PENDING), &closed)?;
    fs::File::open(root)?.sync_all()?;
    // The durable rename already completed the decision. Never retry a write
    // because of a housekeeping failure or remove an unrelated entry.
    let _ = fs::remove_file(closed.join("jail-only"));
    let _ = fs::remove_file(closed.join("state.json"));
    let _ = fs::remove_dir(closed);
    Ok(())
}

pub(crate) async fn recover(root: &Path, ticket: Option<&str>, boot: bool) -> Result<bool> {
    let dir = root.join(PENDING);
    if absent(&dir) {
        return Ok(false);
    }
    trusted(&dir, true)?;
    let marker = dir.join("jail-only");
    if absent(&marker) {
        return Ok(false);
    }
    ensure!(trusted(&dir, true)?.mode() & 0o777 == 0o700, RECOVERY);
    let id = String::from_utf8(private(&marker)?)?;
    let review: Review = serde_json::from_slice(&private(&dir.join("state.json"))?)?;
    ensure!(
        hex(&id, 32) && id == review.ticket && review.change.from == review.change.port,
        RECOVERY
    );
    if boot || ticket == Some(id.as_str()) {
        review.change.restore().await.map_err(|_| RECOVERY)?;
        close(root)?;
    }
    Ok(true)
}

pub(super) async fn execute(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let apply = op == "ssh-protection-apply";
    ensure!(
        (apply || op == "ssh-protection-plan")
            && data["action"] == "sync-port"
            && data
                .as_object()
                .is_some_and(|obj| obj.keys().all(|key| matches!(
                    key.as_str(),
                    "action" | "caller_ip" | "request_id"
                ) || apply
                    && matches!(
                        key.as_str(),
                        "plan" | "prepared" | "verified_access" | "confirm"
                    ))),
        Msg("server.api.ssh_rule")
    );
    authorize(false)?;
    let caller: Option<IpAddr> =
        serde_json::from_value(data["caller_ip"].clone()).map_err(|_| REVIEW)?;
    let actor = digest(serde_json::to_vec(&caller)?);
    if !apply {
        let _hold = runtime::lock(root)?;
        let port = live_port().await?;
        let change = assess(&daemon().await?, port, port).await?;
        ensure!(change.before != change.port, DRIFT);
        let review = Review {
            ticket: Uuid::new_v4().simple().to_string(),
            prepared: now(),
            actor,
            change,
        };
        let plan = review.save(root)?;
        return Ok(review.result(&plan));
    }
    // ssh_access::executor already holds the deployment lock on apply.
    ensure!(
        data["confirm"] == true && data["verified_access"] == true,
        REVIEW
    );
    let plan = text(data, "plan")?;
    let review = Review::load(root, plan, &actor, &data["prepared"])?;
    ensure!(
        review.change.from == review.change.port && review.change.before != review.change.port,
        DRIFT
    );
    review.change.ready().await?;
    let outcome = async {
        review.journal(root).await?;
        let applied = review.change.install().await;
        if applied.is_err() {
            review.change.restore().await.map_err(|_| RECOVERY)?;
        }
        close(root)?;
        ssh_config::disarm_protection(&review.ticket).await;
        applied
    }
    .await;
    ssh_config::finish_protection(root).await;
    outcome?;
    let mut result = review.result(plan);
    result["applied"] = json!(true);
    Ok(result)
}
