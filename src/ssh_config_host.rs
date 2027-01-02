//! Fixed OpenSSH, systemd and journal interfaces. Process output and remote
//! addresses are never returned to the caller.
use super::*;
use std::net::{IpAddr, SocketAddr};

const SSHD: &str = "/usr/sbin/sshd";
pub(super) const CTL: &str = "/usr/bin/systemctl";
pub(super) const RUN: &str = "/usr/bin/systemd-run";
pub(super) const MAIN: &str = "/etc/ssh/sshd_config";
pub(super) const PAM: &str = "/etc/pam.d/sshd";
const SCOPE: &str = "ssh.service";
pub(super) const MAX: u64 = 256 * 1024;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Document {
    pub text: String,
    pub mode: u32,
}

pub(super) fn path(absolute: &str) -> PathBuf {
    #[cfg(test)]
    {
        TEST_HOST.with(|h| h.base.join(absolute.trim_start_matches('/')))
    }
    #[cfg(not(test))]
    {
        PathBuf::from(absolute)
    }
}

pub(crate) fn trusted(path: &Path, directory: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)
        .map_err(|error| crate::language::Msg("server.ssh.config_missing").because(error))?;
    // SAFETY: geteuid takes no arguments and returns a scalar.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        m.uid() == uid
            && (cfg!(test) || m.gid() == 0)
            && m.mode() & 0o7022 == 0
            && path.canonicalize()? == path
            && if directory {
                m.is_dir()
            } else {
                m.is_file() && m.nlink() == 1
            },
        crate::language::Msg("server.ssh.config_permissions")
    );
    Ok(m)
}

pub(super) fn read(file: &Path) -> Result<Document> {
    trusted(
        file.parent()
            .ok_or(crate::language::Msg("server.ssh.config_parent"))?,
        true,
    )?;
    let meta = trusted(file, false)?;
    let text = String::from_utf8(runtime::read_limited(file, MAX)?)
        .map_err(|error| crate::language::Msg("server.ssh.config_utf").because(error))?;
    ensure!(
        !text.contains('\0'),
        crate::language::Msg("server.ssh.config_invalid")
    );
    Ok(Document {
        text,
        mode: meta.mode() & 0o777,
    })
}

pub(super) async fn run(binary: &str, args: &[&str], seconds: u64, cap: usize) -> Result<String> {
    #[cfg(test)]
    {
        let _ = (seconds, cap);
        TEST_HOST.with(|h| h.invoke(binary, args))
    }
    #[cfg(not(test))]
    {
        let bytes = if binary == SSHD && args == ["-V"] {
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(seconds),
                crate::broker::program(SSHD).arg("-V").output(),
            )
            .await??;
            ensure!(
                response.stderr.len() <= cap,
                crate::language::Msg("server.ssh.version")
            );
            response.stderr
        } else {
            crate::broker::output(crate::broker::program(binary).args(args), seconds, cap).await?
        };
        Ok(String::from_utf8(bytes)?)
    }
}

// Suggestions for a desktop SSH client only. Never resolve a display
// name through DNS, probe external services, or change the web PTY target.
pub(super) async fn addresses() -> Vec<IpAddr> {
    let raw = run(
        "/usr/sbin/ip",
        &["-j", "address", "show", "up", "scope", "global"],
        3,
        256 * 1024,
    )
    .await
    .unwrap_or_default();
    let interfaces = serde_json::from_str::<Vec<Value>>(&raw).unwrap_or_default();
    #[cfg(not(test))]
    let route = crate::install::local_ip();
    #[cfg(test)]
    let route = None;
    usable_addresses(&interfaces, route)
}
pub(super) fn usable_addresses(devices: &[Value], route: Option<IpAddr>) -> Vec<IpAddr> {
    let mut list = BTreeSet::new();
    for nic in devices {
        let interface = nic["ifname"].as_str().unwrap_or_default();
        if interface.is_empty()
            || interface == "lo"
            || ["veth", "br-", "docker", "virbr", "cni", "flannel", "podman"]
                .iter()
                .any(|p| interface.starts_with(p))
        {
            continue;
        }
        for info in nic["addr_info"].as_array().into_iter().flatten() {
            if info["scope"] != "global" || info["tentative"] == true || info["deprecated"] == true
            {
                continue;
            }
            if let Some(ip) = info["local"]
                .as_str()
                .and_then(|s| s.parse::<IpAddr>().ok())
            {
                list.insert(ip.to_canonical());
            }
        }
    }
    if list.is_empty()
        && devices.is_empty()
        && let Some(ip) = route
    {
        list.insert(ip.to_canonical());
    }
    let mut choices = list
        .into_iter()
        .filter(|ip| {
            if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
                return false;
            }
            match ip {
                IpAddr::V4(v) => !v.is_link_local() && !v.is_broadcast() && v.octets()[0] != 0,
                IpAddr::V6(v) => !v.is_unicast_link_local(),
            }
        })
        .collect::<Vec<_>>();
    choices.sort_by_key(|ip| (Some(*ip) != route, ip.is_ipv6()));
    choices.truncate(16);
    choices
}

pub(crate) fn openssh_version(raw: &str) -> Option<(u32, u32)> {
    let (major, suffix) = raw.split_once("OpenSSH_")?.1.split_once('.')?;
    let minor = suffix.split(|c: char| !c.is_ascii_digit()).next()?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

pub(super) async fn check_host() -> Result<(u32, u32)> {
    let release = read(&path("/usr/lib/os-release"))?;
    ensure!(
        release.text.lines().any(|line| matches!(
            line,
            "ID=ubuntu" | "ID=debian" | r#"ID="ubuntu""# | r#"ID="debian""#
        )),
        crate::language::Msg("server.ssh.supported")
    );
    let version = run(SSHD, &["-V"], 8, 4096)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.openssh_missing").because(error))?;
    openssh_version(&version)
        .filter(|v| *v >= (8, 9))
        .ok_or_else(|| anyhow::Error::new(crate::language::Msg("server.ssh.openssh_version")))
}

pub(super) fn machine(root: &Path) -> Result<String> {
    let instance = runtime::read_limited(&path("/etc/machine-id"), 128)?;
    let boot = runtime::read_limited(&path("/proc/sys/kernel/random/boot_id"), 128)?;
    let metadata = trusted(root, true)?;
    ensure!(
        !instance.is_empty() && !boot.is_empty(),
        crate::language::Msg("server.ssh.machine_id")
    );
    Ok(digest(serde_json::to_vec(&(
        instance,
        boot,
        metadata.dev(),
        metadata.ino(),
    ))?))
}

pub(super) fn monotonic() -> Result<u64> {
    #[cfg(test)]
    {
        Ok(TEST_HOST.with(|h| h.clock.load(std::sync::atomic::Ordering::SeqCst)))
    }
    #[cfg(not(test))]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a valid writable timespec is supplied to the kernel.
        ensure!(
            unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0,
            crate::language::Msg("server.ssh.clock")
        );
        Ok(u64::try_from(ts.tv_sec)? * 1_000_000 + u64::try_from(ts.tv_nsec)? / 1000)
    }
}

pub(super) struct Includes {
    pub files: BTreeMap<String, Document>,
    pub restriction: Option<Msg>,
}

pub(super) fn includes(base: &str, reused_group: Option<&str>) -> Result<Includes> {
    let mut restriction = None;
    let include = policy::inspect_base(base, true, &mut restriction, reused_group)?;
    let mut files = BTreeMap::new();
    if include {
        let dir = path("/etc/ssh/sshd_config.d");
        if dir.is_symlink() || dir.try_exists()? {
            trusted(&dir, true)?;
            for e in fs::read_dir(dir)? {
                let entry = e?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.ssh.filenames")))?;
                if !name.ends_with(".conf") {
                    continue;
                }
                ensure!(
                    files.len() < 64 && !name.starts_with('.'),
                    crate::language::Msg("server.ssh.fragments")
                );
                let doc = read(&entry.path())?;
                policy::inspect_base(&doc.text, false, &mut restriction, reused_group)?;
                files.insert(name, doc);
            }
        }
    }
    Ok(Includes { files, restriction })
}

pub(super) async fn syntax(file: &Path) -> Result<()> {
    run(
        SSHD,
        &[
            "-t",
            "-f",
            file.to_str()
                .ok_or(crate::language::Msg("server.ssh.path"))?,
        ],
        5,
        4096,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.syntax").because(error))?;
    Ok(())
}

pub(super) async fn options(file: &Path, account: Option<&Account>, port: u16) -> Result<String> {
    let mut args = vec![
        "-T",
        "-f",
        file.to_str()
            .ok_or(crate::language::Msg("server.ssh.path"))?,
    ];
    let details;
    if let Some(user) = account {
        details = format!(
            "user={},host=localhost,addr=127.0.0.1,laddr=127.0.0.1,lport={port}",
            user.name
        );
        args.extend_from_slice(&["-C", &details]);
    }
    run(SSHD, &args, 10, MAX as usize).await.map_err(|error| {
        anyhow::anyhow!(crate::language::Text {
            key: "server.detail.options",
            args: serde_json::json!({"error": crate::problem::detail(&error)})
        })
    })
}

pub(super) fn property<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    raw.lines()
        .filter_map(|s| s.split_once('='))
        .find_map(|(k, v)| (k == name).then_some(v))
}

#[derive(Clone, Serialize)]
pub(super) struct Service {
    pub pid: u32,
    pub socket: bool,
    pub activation: Option<port::Socket>,
    #[serde(serialize_with = "port_stamp")]
    pub port_reason: Option<Text>,
}

// The original service snapshot included this string in the trial stamp.
// Preserve the old bytes for pending confirmations after a panel upgrade.
// These compatibility values never enter the display path.
fn port_stamp<S: serde::Serializer>(
    reason: &Option<Text>,
    out: S,
) -> std::result::Result<S::Ok, S::Error> {
    let Some(text) = reason else {
        return out.serialize_str("");
    };
    let raw = match text.key {
        "server.ssh_policy.socket_unknown" => {
            "Статус ssh.socket неоднозначен. Проверьте systemctl status ssh.socket и обновите сведения о сервере."
        }
        "server.ssh_policy.socket_error" => {
            "Не удалось прочитать состояние ssh.socket через systemctl. Обновите проверку SSH. Если ошибка повторится, проверьте службу на сервере."
        }
        "server.ssh_policy.socket_relation" => {
            "Не подтверждена связь ssh.service с ssh.socket. Проверьте службы на сервере."
        }
        "server.ssh_policy.different_ports" => {
            "Порты OpenSSH и ssh.socket различаются. Сначала сверьте их на сервере."
        }
        "server.detail.original" => text.args["text"].as_str().unwrap_or_default(),
        _ => return out.serialize_str(&text.english()),
    };
    out.serialize_str(raw)
}

// systemd can be busy regenerating units. Retry only a failed read, once.
// Never repeat the command that arms the rollback or changes a listener.
pub(super) async fn system_status(query: &[&str]) -> Result<String> {
    ensure!(matches!(query, ["show" | "is-active", ..]), DRIFT);
    match run(CTL, query, 12, 16384).await {
        Ok(value) => Ok(value),
        Err(_) => run(CTL, query, 12, 16384).await,
    }
}

pub(super) async fn service() -> Result<Service> {
    let socket_info = system_status(port::SOCKET_QUERY).await;
    let mut activation = None;
    let (socket, mut port_reason) = match socket_info {
        Ok(info) if property(&info, "LoadState") == Some("not-found") => (false, None),
        Ok(info)
            if property(&info, "LoadState") == Some("loaded")
                && property(&info, "ActiveState") == Some("inactive")
                && property(&info, "UnitFileState") == Some("disabled") =>
        {
            (false, None)
        }
        Ok(info)
            if property(&info, "ActiveState") == Some("active")
                || property(&info, "UnitFileState") == Some("enabled") =>
        {
            match port::Socket::parse(&info, true) {
                Ok(binding) => {
                    activation = Some(binding);
                    (true, None)
                }
                Err(error) => (true, Some(crate::problem::detail(&error))),
            }
        }
        Ok(_) => (false, Some(Msg("server.ssh_policy.socket_unknown").into())),
        Err(_) => (false, Some(Msg("server.ssh_policy.socket_error").into())),
    };
    let query = [
        "show",
        "--no-pager",
        "--property=Id,LoadState,ActiveState,MainPID,FragmentPath,DropInPaths,CanReload,NeedDaemonReload,ExecStart,KillMode,Requires",
        "--",
        SCOPE,
    ];
    let raw = run(CTL, &query, 15, 32768).await.map_err(|error| {
        anyhow::anyhow!(crate::language::Text {
            key: "server.detail.service",
            args: serde_json::json!({"error": crate::problem::detail(&error)})
        })
    })?;
    let pid = property(&raw, "MainPID")
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or_default();
    ensure!(
        pid > 1
            && property(&raw, "Id") == Some(SCOPE)
            && property(&raw, "LoadState") == Some("loaded")
            && property(&raw, "ActiveState") == Some("active")
            && property(&raw, "CanReload") == Some("yes")
            && property(&raw, "NeedDaemonReload") == Some("no"),
        crate::language::Msg("server.ssh.reloadable")
    );
    let start = property(&raw, "ExecStart")
        .and_then(|v| v.split_once("argv[]="))
        .and_then(|(_, s)| s.split_once(" ;"))
        .map(|(s, _)| s);
    ensure!(
        matches!(
            start,
            Some("/usr/sbin/sshd -D" | "/usr/sbin/sshd -D $SSHD_OPTS")
        ) && matches!(
            property(&raw, "FragmentPath"),
            Some("/lib/systemd/system/ssh.service" | "/usr/lib/systemd/system/ssh.service")
        ) && property(&raw, "KillMode") == Some("process")
            && property(&raw, "DropInPaths").is_none_or(|v| v.split_whitespace().all(
                |p| matches!(
                    p,
                    "/etc/systemd/system/ssh.service.d/00-socket.conf"
                        | "/usr/lib/systemd/system/ssh.service.d/00-socket.conf"
                        | "/lib/systemd/system/ssh.service.d/00-socket.conf"
                )
            )),
        crate::language::Msg("server.ssh.override")
    );
    let defaults = path("/etc/default/ssh");
    if defaults.is_symlink() || defaults.try_exists()? {
        ensure!(
            read(&defaults)?
                .text
                .lines()
                .map(str::trim)
                .all(|s| s.is_empty()
                    || s.starts_with('#')
                    || matches!(s, "SSHD_OPTS=" | "SSHD_OPTS=\"\"" | "SSHD_OPTS=''")),
            crate::language::Msg("server.ssh.defaults")
        );
    }
    if activation.is_some()
        && !property(&raw, "Requires")
            .is_some_and(|s| s.split_ascii_whitespace().any(|v| v == "ssh.socket"))
    {
        port_reason = Some(Msg("server.ssh_policy.socket_relation").into());
        activation = None;
    }
    Ok(Service {
        pid,
        socket,
        activation,
        port_reason,
    })
}

/// A stopped daemon does not need reload. Distinguish an intentional stop
/// from an unavailable service manager or a daemon that is still shutting down.
pub(super) async fn live_for_restore() -> Result<bool> {
    let response = run(
        CTL,
        &[
            "show",
            "--no-pager",
            "--property=Id,LoadState,ActiveState,MainPID",
            "--",
            SCOPE,
        ],
        12,
        8192,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.restore_state").because(error))?;
    let pid = property(&response, "MainPID").and_then(|v| v.parse::<u32>().ok());
    ensure!(
        property(&response, "Id") == Some(SCOPE)
            && property(&response, "LoadState") == Some("loaded"),
        crate::language::Msg("server.ssh.restore_service")
    );
    match (property(&response, "ActiveState"), pid) {
        (Some("active"), Some(2..)) => Ok(true),
        (Some("inactive" | "failed"), Some(0)) => Ok(false),
        _ => bail!(crate::language::Msg("server.ssh.stable_service")),
    }
}

/// Ubuntu and Debian can remove the privilege-separation directory on stop.
/// sshd -t still needs it. Never alter an existing directory or start SSH.
pub(super) fn prepare_inactive_check() -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let run = path("/run");
    trusted(&run, true)?;
    let dir = run.join("sshd");
    if !dir.is_symlink() && !dir.try_exists()? {
        fs::DirBuilder::new().mode(0o755).create(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
    }
    // The next service start can also take ownership of /run/sshd. Do not
    // race it by removing the empty directory after the syntax check.
    trusted(&dir, true)
        .map_err(|error| crate::language::Msg("server.ssh.runtime_dir").because(error))?;
    Ok(())
}

pub(super) async fn reload() -> Result<()> {
    run(CTL, &["reload", SCOPE], 15, 8192)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.reload").because(error))?;
    Ok(())
}

pub(super) async fn listeners(service: &Service, port: u16, candidate: Option<u16>) -> Result<()> {
    let lines = run("/usr/bin/ss", &["-H", "-ltnp"], 5, 2 * 1024 * 1024)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.tcp").because(error))?;
    let mut seen = false;
    for line in lines.lines() {
        let actual = line
            .split_ascii_whitespace()
            .nth(3)
            .and_then(|s| s.rsplit_once(':'))
            .and_then(|(_, n)| n.parse::<u16>().ok())
            .ok_or(crate::language::Msg("server.ssh.tcp_list"))?;
        ensure!(
            Some(actual) != candidate,
            crate::language::Msg("server.ssh.occupied")
        );
        let own = line.contains(&format!("\"sshd\",pid={},", service.pid));
        if own {
            ensure!(
                actual == port,
                crate::language::Msg("server.ssh.port_config")
            );
        }
        if actual == port {
            ensure!(
                own || service.socket && line.contains("\"systemd\",pid=1,"),
                crate::language::Msg("server.ssh.port_taken")
            );
            seen = true;
        }
    }
    ensure!(seen, crate::language::Msg("server.ssh.listener"));
    // A login over one address family cannot attest the other listener.
    // A dual-stack trial must still own both sockets at confirmation.
    if let Some(socket) = &service.activation
        && (candidate.is_some() || socket.dual_stack())
    {
        socket.bound(&lines, Some(service.pid))?;
    }
    Ok(())
}

pub(super) async fn wait_ready(port: u16) -> Result<Service> {
    // A series of slow reads cannot consume the entire rollback window.
    let ready = async {
        for attempt in 0..10 {
            if let Ok(status) = service().await
                && listeners(&status, port, None).await.is_ok()
            {
                return Some(status);
            }
            if attempt < 9 {
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        }
        None
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), ready)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| anyhow::Error::new(crate::language::Msg("server.ssh.listener_after")))
}

#[derive(Clone)]
pub(super) struct Session {
    local: SocketAddr,
    peer: SocketAddr,
    process: String,
}
impl Session {
    pub fn stamp(&self) -> String {
        digest(format!("{}-{}", self.local, self.peer))
    }
}

fn socket(raw: &str) -> Option<SocketAddr> {
    let addr: SocketAddr = raw.parse().ok()?;
    Some(SocketAddr::new(addr.ip().to_canonical(), addr.port()))
}

pub(super) async fn sessions(port: u16) -> Result<Vec<Session>> {
    let raw = run("/usr/bin/ss", &["-H", "-tnp"], 5, 2 * 1024 * 1024)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.connections").because(error))?;
    Ok(raw
        .lines()
        .filter_map(|line| {
            let columns = line.split_ascii_whitespace().collect::<Vec<_>>();
            if columns.first() != Some(&"ESTAB") {
                return None;
            }
            let local = socket(columns.get(3)?)?;
            let peer = socket(columns.get(4)?)?;
            let process = columns.get(5)?.to_string();
            (local.port() == port
                && (process.contains("\"sshd\",pid=") || process.contains("\"sshd-session\",pid=")))
            .then_some(Session {
                local,
                peer,
                process,
            })
        })
        .collect())
}

pub(super) struct Login {
    stamp: u64,
    pub user: String,
    peer: SocketAddr,
    method: String,
    fingerprint: String,
    hardware: bool,
    pid: u32,
}

fn login(row: &Value) -> Option<Login> {
    let get = |key: &str| row.get(key)?.as_str();
    if get("_UID")? != "0"
        || get("_SYSTEMD_UNIT")? != SCOPE
        || !matches!(
            get("_EXE")?,
            "/usr/sbin/sshd" | "/usr/lib/openssh/sshd-session" | "/usr/lib/openssh/sshd-auth"
        )
    {
        return None;
    }
    let stamp = get("__MONOTONIC_TIMESTAMP")?.parse().ok()?;
    let pid = get("_PID")?.parse().ok()?;
    let words = get("MESSAGE")?.split_ascii_whitespace().collect::<Vec<_>>();
    let [
        "Accepted",
        method,
        "for",
        name,
        "from",
        address,
        "port",
        number,
        rest @ ..,
    ] = words.as_slice()
    else {
        return None;
    };
    let peer = SocketAddr::new(
        address.parse::<IpAddr>().ok()?.to_canonical(),
        number.parse().ok()?,
    );
    if !matches!(
        *method,
        "publickey" | "password" | "keyboard-interactive/pam"
    ) {
        return None;
    }
    let fingerprint = rest
        .iter()
        .find(|s| s.starts_with("SHA256:"))
        .copied()
        .unwrap_or_default()
        .into();
    let hardware = rest.iter().any(|s| {
        matches!(
            *s,
            "ED25519-SK"
                | "ECDSA-SK"
                | "sk-ssh-ed25519@openssh.com"
                | "sk-ecdsa-sha2-nistp256@openssh.com"
        )
    });
    Some(Login {
        stamp,
        user: (*name).into(),
        peer,
        method: (*method).into(),
        fingerprint,
        hardware,
        pid,
    })
}

pub(super) async fn logins() -> Result<Vec<Login>> {
    let raw = run(
        "/usr/bin/journalctl",
        &[
            "--boot",
            "--no-pager",
            "--output=json",
            "--lines=512",
            "--output-fields=MESSAGE,_EXE,_UID,_PID,_SYSTEMD_UNIT",
            "--unit=ssh.service",
            "--grep=^Accepted (publickey|password|keyboard-interactive/pam) for ",
        ],
        6,
        2 * 1024 * 1024,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.login_log").because(error))?;
    Ok(raw
        .lines()
        .filter_map(|s| serde_json::from_str(s).ok())
        .filter_map(|v| login(&v))
        .collect())
}

pub(super) fn login_reason(user: &Account, live: &[Session], history: &[Login]) -> Msg {
    let own = history.iter().filter(|l| l.user == user.name);
    if own.clone().next().is_none() {
        Msg("server.ssh_policy.open_session")
    } else if !user.key {
        Msg("server.ssh_policy.no_key")
    } else if user.mfa != Some(Factor::Totp)
        && !own
            .clone()
            .any(|l| user.fingerprints.contains(&l.fingerprint))
    {
        Msg("server.ssh_policy.other_method")
    } else if !own.clone().any(|l| live.iter().any(|s| s.peer == l.peer)) {
        Msg("server.ssh_policy.missing_session")
    } else {
        Msg("server.ssh_policy.missing_process")
    }
}

fn active_session<'a>(
    login: &Login,
    live: &'a [Session],
    prior: &BTreeSet<String>,
) -> Option<&'a Session> {
    live.iter().find(|session| {
        session.peer == login.peer
            && !prior.contains(&session.stamp())
            && session.process.contains(&format!("pid={},", login.pid))
    })
}

pub(super) fn verified<'a>(
    user: &Account,
    live: &'a [Session],
    history: &[Login],
    after: u64,
    prior: &BTreeSet<String>,
) -> Option<(&'a Session, bool)> {
    history
        .iter()
        .rev()
        .filter(|l| l.user == user.name && l.stamp > after)
        .find_map(|l| {
            let good = match user.mfa {
                Some(Factor::Totp) => l.method == "keyboard-interactive/pam",
                mode => {
                    l.method == "publickey"
                        && user.fingerprints.contains(&l.fingerprint)
                        && (mode != Some(Factor::SecurityKey) || l.hardware)
                }
            };
            if !good {
                return None;
            }
            let connection = active_session(l, live, prior)?;
            Some((connection, l.hardware))
        })
}

// Only a real password login to a local non-root sudo account counts.
// Never treat a keyboard-interactive challenge or an open key session as
// evidence that the password-only route works.
pub(super) fn password_session<'a>(
    user: &Account,
    live: &'a [Session],
    history: &[Login],
    after: u64,
    prior: &BTreeSet<String>,
) -> Option<&'a Session> {
    if user.uid == 0 || !user.admin || user.mfa.is_some() || !user.allowed || !user.password {
        return None;
    }
    history
        .iter()
        .rev()
        .filter(|l| l.user == user.name && l.method == "password" && l.stamp > after)
        .find_map(|l| active_session(l, live, prior))
}

pub(super) async fn keys(user: &Account, paths: &[String]) -> Result<Vec<String>> {
    #[cfg(test)]
    {
        let _ = paths;
        TEST_HOST.with(|h| Ok(h.key(&user.name)))
    }
    #[cfg(not(test))]
    {
        crate::ssh_access::permanent_keys(&user.name, user.uid, paths).await
    }
}

pub(super) fn check_managed() -> Result<()> {
    let dir = path("/etc/ssh/arivo-keys");
    #[cfg(not(test))]
    crate::ssh_access::check_managed_source(&dir)?;
    if dir.try_exists()? {
        trusted(&dir, true)?;
        ensure!(
            fs::read_dir(&dir)?.next().is_none(),
            crate::language::Msg("server.ssh.old_entries")
        );
    }
    Ok(())
}

pub(super) async fn firewall(root: &Path, session: &Session, port: u16) -> Result<(String, bool)> {
    let (http, https) = crate::routes::listener_ports()?;
    ensure!(
        port != http && port != https,
        crate::language::Msg("server.ssh.proxy_port")
    );
    ensure!(
        !runtime::reservations(root)?.iter().any(|r| r.host == port
            || r.published == port
            || r.ports
                .iter()
                .any(|p| p.host == port && p.protocol == crate::deploy::Protocol::Tcp)),
        crate::language::Msg("server.ssh.instance_port")
    );
    #[cfg(test)]
    let rule = {
        let decision = TEST_HOST.with(|h| h.firewall());
        if decision.is_null() {
            None
        } else {
            ensure!(
                decision["decision"] == "allow",
                crate::language::Msg("server.ssh.ufw")
            );
            Some(text(&decision, "rule")?.to_owned())
        }
    };
    #[cfg(not(test))]
    let rule = crate::ports::ssh_port_rule(session.peer.ip(), session.local.ip(), port).await?;
    Ok((
        digest(serde_json::to_vec(&(session.stamp(), port, &rule))?),
        rule.is_none(),
    ))
}
