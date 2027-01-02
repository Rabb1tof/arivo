//! Interactive SSH on the selected node. The broker connects only to its
//! own sshd, pins a local host key and starts a stock *unprivileged* SSH
//! client. Neither the panel nor its broker executes user-entered commands.
use crate::{
    broker::{Task, output, program, read_packet, write_packet},
    node::Node,
    util::{digest, text},
};
use anyhow::{Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
    process::Stdio,
    sync::Arc,
};
use tokio::{
    io::{Interest, unix::AsyncFd},
    net::UnixStream,
    sync::{Mutex, mpsc, oneshot},
    time::{Duration, Instant, timeout},
};

const CLOSED: crate::language::Msg = crate::language::Msg("server.ssh.closed");
const LIMIT: usize = 8192;
pub(crate) const LIFETIME: Duration = Duration::from_secs(20 * 60);
const CLIENT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    user: String,
    uid: u32,
    cols: u16,
    rows: u16,
    confirm: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    seq: u64,
    input: String,
    cols: u16,
    rows: u16,
}

fn size(cols: u16, rows: u16) -> Result<libc::winsize> {
    ensure!(
        (20..=360).contains(&cols) && (4..=120).contains(&rows),
        crate::language::Msg("server.ssh.terminal_size")
    );
    Ok(libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    })
}

fn host_key() -> Result<String> {
    let file = Path::new("/etc/ssh/ssh_host_ed25519_key.pub");
    let status = fs::symlink_metadata(file)
        .map_err(|error| crate::language::Msg("server.ssh.host_key").because(error))?;
    ensure!(
        status.is_file() && status.uid() == 0 && status.mode() & 0o022 == 0,
        crate::language::Msg("server.ssh.host_owner")
    );
    let raw = String::from_utf8(crate::runtime::read_limited(file, 16384)?)?;
    let (key, _) = crate::ssh_access::normalized_public(&raw)?;
    ensure!(
        key.starts_with("ssh-ed25519 "),
        crate::language::Msg("server.ssh.host_key_type")
    );
    Ok(key)
}

fn port(raw: &str) -> Result<u16> {
    let mut list = raw
        .lines()
        .filter_map(|s| crate::ssh_config::directive(s, "port"));
    let port = list
        .next()
        .ok_or(crate::language::Msg("server.ssh.no_port"))?
        .parse::<u16>()?;
    ensure!(
        port > 0 && list.next().is_none(),
        crate::language::Msg("server.ssh.one_local")
    );
    Ok(port)
}

fn password_login(raw: &str) -> bool {
    let includes = |key: &str, value: &str| {
        raw.lines()
            .any(|line| crate::ssh_config::directive(line, key) == Some(value))
    };
    includes("passwordauthentication", "yes")
        && (includes("authenticationmethods", "any")
            || includes("authenticationmethods", "password"))
        && includes("permitemptypasswords", "no")
}

async fn destination(start: &Start) -> Result<u16> {
    ensure!(
        start.confirm,
        crate::language::Msg("server.ssh.open_terminal")
    );
    size(start.cols, start.rows)?;
    crate::linux_accounts::password::terminal_account(&start.user, start.uid).await?;
    // Resolve only the configured global port here. A Match LocalPort rule
    // needs a nonzero connection context even for this initial query.
    let probe = format!(
        "user={},host=localhost,addr=127.0.0.1,laddr=127.0.0.1,lport=1",
        start.user
    );
    let raw = output(
        program("/usr/sbin/sshd").args(["-T", "-C", &probe]),
        8,
        256 * 1024,
    )
    .await?;
    let p = port(std::str::from_utf8(&raw)?)?;
    let criteria = format!(
        "user={},host=localhost,addr=127.0.0.1,laddr=127.0.0.1,lport={p}",
        start.user
    );
    let effective = output(
        program("/usr/sbin/sshd").args(["-T", "-C", &criteria]),
        8,
        256 * 1024,
    )
    .await?;
    let policy = std::str::from_utf8(&effective)?;
    ensure!(
        port(policy)? == p && password_login(policy),
        crate::language::Msg("server.ssh.terminal_rules")
    );
    Ok(p)
}

struct Pty {
    master: AsyncFd<fs::File>,
    child: tokio::process::Child,
    _known: tempfile::TempDir,
}
impl Pty {
    async fn start(start: &Start) -> Result<Self> {
        let port = destination(start).await?;
        let key = host_key()?;
        let known = tempfile::Builder::new()
            .prefix("arivo-terminal-")
            .tempdir_in("/run")?;
        let file = known.path().join("known_hosts");
        crate::util::write_atomic(&file, format!("arivo-local {key}\n"), 0o644)?;
        fs::set_permissions(known.path(), fs::Permissions::from_mode(0o711))?;
        let win = size(start.cols, start.rows)?;
        let mut m = -1;
        let mut s = -1;
        // SAFETY: valid output pointers, an initialized size and no pathname
        // or termios buffers. This single-use broker owns both descriptors.
        let rc =
            unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), &win) };
        ensure!(rc == 0, crate::language::Msg("server.ssh.terminal_open"));
        // SAFETY: successful openpty returns two distinct, owned descriptors.
        let (master, slave) = unsafe { (fs::File::from_raw_fd(m), fs::File::from_raw_fd(s)) };
        // SAFETY: both descriptors remain open here. Do not inherit the master.
        if unsafe {
            libc::fcntl(m, libc::F_SETFD, libc::FD_CLOEXEC) < 0
                || libc::fcntl(s, libc::F_SETFD, libc::FD_CLOEXEC) < 0
                || libc::fcntl(m, libc::F_SETFL, libc::O_NONBLOCK) < 0
        } {
            return Err(io::Error::last_os_error().into());
        }
        let mut cmd = program("/usr/bin/ssh");
        cmd.env("TERM", "xterm-256color")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .current_dir("/")
            .args([
                "-F",
                "/dev/null",
                "-tt",
                "-e",
                "none",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "HostKeyAlias=arivo-local",
                "-o",
                "HostKeyAlgorithms=ssh-ed25519",
                "-o",
                "GlobalKnownHostsFile=/dev/null",
                "-o",
                &format!("UserKnownHostsFile={}", file.display()),
                "-o",
                "ConnectTimeout=8",
                "-o",
                "NumberOfPasswordPrompts=1",
                "-o",
                "PreferredAuthentications=password",
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "IdentityAgent=none",
                "-o",
                "ClearAllForwardings=yes",
                "-o",
                "PermitLocalCommand=no",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ForwardX11=no",
                "-o",
                "UpdateHostKeys=no",
                "-p",
                &port.to_string(),
                "-l",
                &start.user,
                "--",
                "127.0.0.1",
            ])
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: after fork, use only direct process/terminal syscalls. Fail
        // before exec if the client cannot become the unprivileged nobody UID.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0
                    || libc::ioctl(0, libc::TIOCSCTTY, 0) < 0
                    || libc::setgroups(0, std::ptr::null()) != 0
                    || libc::setgid(65534) != 0
                    || libc::setuid(65534) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd
            .spawn()
            .map_err(|error| crate::language::Msg("server.ssh.terminal_client").because(error))?;
        // SAFETY: this File exclusively owns the nonblocking PTY master.
        // No other owner closes it or changes the descriptor registration.
        let master = unsafe { AsyncFd::register(master) }?;
        Ok(Self {
            master,
            child,
            _known: known,
        })
    }

    async fn exchange(&mut self, frame: Frame) -> Result<Value> {
        let win = size(frame.cols, frame.rows)?;
        // SAFETY: the live PTY master accepts a pointer to a winsize.
        ensure!(
            unsafe { libc::ioctl(self.master.get_ref().as_raw_fd(), libc::TIOCSWINSZ, &win) } == 0,
            CLOSED
        );
        let input = STANDARD
            .decode(frame.input.as_bytes())
            .map_err(|error| crate::language::Msg("server.ssh.terminal_data").because(error))?;
        ensure!(
            input.len() <= LIMIT,
            crate::language::Msg("server.ssh.terminal_input")
        );
        let mut remaining = &input[..];
        while !remaining.is_empty() {
            let written = self
                .master
                .async_io(Interest::WRITABLE, |fd| (&*fd).write(remaining))
                .await?;
            ensure!(written != 0, CLOSED);
            remaining = &remaining[written..];
        }
        let mut buffer = [0; 16384];
        let read = self
            .master
            .async_io(Interest::READABLE, |fd| (&*fd).read(&mut buffer));
        match timeout(
            Duration::from_millis(if input.is_empty() { 200 } else { 70 }),
            read,
        )
        .await
        {
            Err(_) => Ok(json!({"output":"","closed":self.child.try_wait()?.is_some()})),
            Ok(Ok(n)) => Ok(json!({"output":STANDARD.encode(&buffer[..n]),"closed":n==0})),
            Ok(Err(e)) if e.raw_os_error() == Some(libc::EIO) => {
                Ok(json!({"closed":true,"output":""}))
            }
            Ok(Err(_)) => bail!(CLOSED),
        }
    }
}

pub async fn serve(socket: &mut UnixStream, root: &Path, start: Start) -> Result<()> {
    let opened = async {
        crate::ssh_config::guard(root)?;
        Pty::start(&start).await
    }
    .await;
    let mut pty = match opened {
        Ok(pty) => pty,
        Err(e) => {
            return write_packet(
                socket,
                &serde_json::to_vec(&json!({"error":e.to_string()}))?,
            )
            .await;
        }
    };
    write_packet(socket, br#"{"data":{"opened":true}}"#).await?;
    let beginning = Instant::now();
    let mut input = beginning;
    let mut seq = 0_u64;
    let _ = async {
        loop {
            let packet = timeout(CLIENT_TIMEOUT, read_packet(socket)).await??;
            ensure!(
                packet.len() <= 16384
                    && beginning.elapsed() < LIFETIME
                    && input.elapsed() < Duration::from_secs(300),
                CLOSED
            );
            crate::local_policy::authorize(&Task::SshTerminal(start.clone()))?;
            let frame: Frame = serde_json::from_slice(&packet)
                .map_err(|error| crate::language::Msg("server.ssh.terminal_io").because(error))?;
            ensure!(frame.seq == seq, CLOSED);
            seq += 1;
            if !frame.input.is_empty() {
                input = Instant::now();
            }
            let result = timeout(Duration::from_secs(5), pty.exchange(frame)).await??;
            write_packet(socket, &serde_json::to_vec(&result)?).await?;
            if result["closed"] == true {
                return Ok::<(), anyhow::Error>(());
            }
        }
    }
    .await;
    let _ = pty.child.kill().await;
    Ok(())
}

pub fn bind(key: &str, node: &str, data: &mut Value) -> Result<String> {
    let session =
        uuid::Uuid::try_parse(text(data, "session")?).map_err(|error| CLOSED.because(error))?;
    let id = digest(format!("terminal/{key}/{node}/{session}"));
    data["session"] = json!(id);
    Ok(data["session"].as_str().unwrap_or_default().into())
}

struct Exchange {
    frame: Frame,
    tx: oneshot::Sender<Value>,
}
#[derive(Clone, Default)]
pub(crate) struct Pool {
    live: Arc<Mutex<HashMap<String, mpsc::Sender<Exchange>>>>,
    watchers: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>,
}

async fn forward(
    local: &Node,
    fleet: &crate::fleet::Fleet,
    node: &str,
    action: &str,
    data: Value,
) -> Result<Value> {
    if node == "local" {
        local.call(action, data).await
    } else {
        fleet.call(node, action, &data).await
    }
}

// One cancellation task per active terminal, not per input packet. Closing
// the tab releases the grant and the fleet handle without waiting for logout.
pub(crate) async fn request(
    local: &Node,
    fleet: &crate::fleet::Fleet,
    grant: &crate::auth::Grant,
    node: &str,
    action: &str,
    mut data: Value,
) -> Result<Value> {
    let id = bind(&grant.key, node, &mut data)?;
    let watches = local.terminals.watchers.clone();
    let result = forward(local, fleet, node, action, data).await;
    if action == "ssh-terminal-open" && result.is_ok() {
        let (stop, closed) = oneshot::channel();
        watches.lock().await.insert(id.clone(), stop);
        let grant = grant.clone();
        let local = local.clone();
        let fleet = fleet.clone();
        let node = node.to_owned();
        tokio::spawn(async move {
            tokio::select! {
                _=closed=>return,
                _=grant.ended()=>{},
                _=tokio::time::sleep(LIFETIME)=>{},
            }
            if watches.lock().await.remove(&id).is_some() {
                let _ = forward(
                    &local,
                    &fleet,
                    &node,
                    "ssh-terminal-close",
                    json!({"session":id}),
                )
                .await;
            }
        });
    } else if result.as_ref().is_ok_and(|v| v["closed"] == true) {
        watches.lock().await.remove(&id);
    }
    result
}

impl Pool {
    pub async fn call(&self, node: &Node, op: &str, mut data: Value) -> Result<Value> {
        let session = text(&data, "session")?.to_owned();
        ensure!(
            session.len() == 64 && session.bytes().all(|b| b.is_ascii_hexdigit()),
            CLOSED
        );
        data.as_object_mut().ok_or(CLOSED)?.remove("session");
        match op {
            "ssh-terminal-open" => {
                let start: Start = serde_json::from_value(data).map_err(|error| {
                    crate::language::Msg("server.ssh.terminal_window").because(error)
                })?;
                let user = start.user.clone();
                let (sender, mut queue) = mpsc::channel::<Exchange>(1);
                let mut live = self.live.lock().await;
                live.retain(|_, tx| !tx.is_closed());
                ensure!(
                    live.len() < 3 && !live.contains_key(&session),
                    crate::language::Msg("server.ssh.terminal_limit")
                );
                let generation = sender.downgrade();
                live.insert(session.clone(), sender);
                // A slow login must never block closing a different session.
                drop(live);
                let (answer, mut socket) = timeout(
                    Duration::from_secs(24),
                    node.broker.open(Task::SshTerminal(start)),
                )
                .await
                .map_err(|error| crate::language::Msg("server.ssh.timeout").because(error))??;
                ensure!(
                    answer["opened"] == true && generation.strong_count() > 0,
                    CLOSED
                );
                node.db
                    .record_text(
                        "ssh-terminal",
                        Some(("ssh:terminal", "owner", "done")),
                        crate::language::Text {
                            key: "server.ssh_event.opened",
                            args: json!({"user":user}),
                        },
                    )
                    .await?;
                let sessions = self.clone();
                let db = node.db.clone();
                tokio::spawn(async move {
                    let work = async {
                        while let Some(q) = timeout(CLIENT_TIMEOUT, queue.recv()).await? {
                            write_packet(&mut socket, &serde_json::to_vec(&q.frame)?).await?;
                            let reply: Value = serde_json::from_slice(
                                &timeout(Duration::from_secs(7), read_packet(&mut socket))
                                    .await??,
                            )?;
                            let closed = reply["closed"] == true;
                            if q.tx.send(reply).is_err() || closed {
                                break;
                            }
                        }
                        Ok::<(), anyhow::Error>(())
                    };
                    let _ = timeout(LIFETIME, work).await;
                    drop(socket);
                    if let Some(sent) = generation.upgrade() {
                        sessions
                            .live
                            .lock()
                            .await
                            .retain(|_, current| !current.same_channel(&sent));
                    }
                    let _ = db
                        .record_text(
                            "ssh-terminal",
                            Some(("ssh:terminal", "owner", "done")),
                            crate::language::Text {
                                key: "server.ssh_event.closed",
                                args: json!({"user":user}),
                            },
                        )
                        .await;
                });
                Ok(answer)
            }
            "ssh-terminal-close" => {
                self.live.lock().await.remove(&session);
                Ok(json!({"closed":true}))
            }
            "ssh-terminal-io" => {
                let frame: Frame =
                    serde_json::from_value(data).map_err(|error| CLOSED.because(error))?;
                ensure!(frame.input.len() <= 11000, CLOSED);
                let sender = self
                    .live
                    .lock()
                    .await
                    .get(&session)
                    .cloned()
                    .ok_or(CLOSED)?;
                let (tx, rx) = oneshot::channel();
                sender.try_send(Exchange { frame, tx }).map_err(|_| {
                    anyhow::anyhow!(crate::language::Msg("server.ssh.terminal_wait"))
                })?;
                rx.await.map_err(|error| CLOSED.because(error))
            }
            _ => bail!(crate::language::Msg("server.ssh.terminal_operation")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tab_node_and_nonce_all_participate_in_the_terminal_binding() -> Result<()> {
        let nonce = uuid::Uuid::new_v4();
        let scoped = |k, n| bind(k, n, &mut json!({"session":nonce}));
        assert_ne!(scoped("a", "local")?, scoped("b", "local")?);
        assert_ne!(scoped("a", "local")?, scoped("a", "remote")?);
        assert_ne!(
            scoped("a", "local")?,
            bind("a", "local", &mut json!({"session":uuid::Uuid::new_v4()}))?
        );
        assert!(bind("a", "local", &mut json!({"session":"invalid"})).is_err());
        Ok(())
    }
    #[test]
    fn an_interactive_client_cannot_choose_a_host_command_or_weaken_the_login_rule() {
        let base = json!({"user":"alice","uid":20101,"confirm":true,"cols":80,"rows":24});
        assert!(serde_json::from_value::<Start>(base.clone()).is_ok());
        for field in ["command", "target", "args", "address", "password", "port"] {
            let mut other = base.clone();
            other[field] = json!("example");
            assert!(serde_json::from_value::<Start>(other).is_err());
        }
        assert!(size(10, 20).is_err());
        assert!(size(300, 200).is_err());
        assert!(port("port 22\nport 2222\n").is_err());
        assert_eq!(port("Port 2222\n").unwrap(), 2222);
        assert!(port("port 22\nPort 2222\n").is_err());
        assert!(password_login(
            "PasswordAuthentication yes\nAuthenticationMethods any\nPermitEmptyPasswords no"
        ));
        assert!(!password_login(
            "PasswordAuthentication yes\nAuthenticationMethods publickey\nPermitEmptyPasswords no"
        ));
        assert!(password_login(
            "passwordauthentication yes\nauthenticationmethods any\npermitemptypasswords no"
        ));
        assert!(!password_login(
            "passwordauthentication yes\nauthenticationmethods publickey,password\npermitemptypasswords no"
        ));
    }
}
