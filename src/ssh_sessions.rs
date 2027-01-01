//! Exact SSH sessions from systemd-logind, independent of the legacy who listing.

//! logind owns the session namespace. Neither a login name, an address,
//! a PID nor a TTY from who(1) is sufficient to authorize termination.
use super::*;
use std::collections::BTreeMap;

const LOGINCTL: &str = "/usr/bin/loginctl";
const CHANGED: crate::language::Msg = crate::language::Msg("server.ssh.session_stale");
const FIELDS: &[&str] = &[
    "--property=Id",
    "--property=User",
    "--property=Name",
    "--property=Leader",
    "--property=Scope",
    "--property=TTY",
    "--property=Remote",
    "--property=RemoteHost",
    "--property=State",
    "--property=Service",
    "--property=Class",
    "--property=Type",
    "--property=TimestampMonotonic",
];

async fn loginctl(args: &[&str]) -> Result<String> {
    let raw = output(
        program(LOGINCTL)
            .args(["--no-pager", "--no-ask-password"])
            .args(args),
        5,
        256 * 1024,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.logind").because(error))?;
    Ok(String::from_utf8(raw)?)
}

fn valid_session(id: &str) -> bool {
    let digits = id.strip_prefix('c').unwrap_or(id);
    !digits.is_empty()
        && digits.len() <= 10
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit())
}

fn selected(raw: &str, u: &User) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    for line in raw.lines().filter(|s| !s.trim().is_empty()) {
        let mut fields = line.split_whitespace();
        let id = fields.next().ok_or(CHANGED)?;
        let uid = fields
            .next()
            .ok_or(CHANGED)?
            .parse::<u32>()
            .map_err(|error| CHANGED.because(error))?;
        if uid == u.uid {
            ensure!(valid_session(id) && ids.insert(id.to_owned()), CHANGED);
        }
    }
    ensure!(
        ids.len() <= 64,
        crate::language::Msg("server.ssh.session_limit")
    );
    Ok(ids)
}

// Bind the login1 record to the kernel session leader, its immutable
// process start time, the boot and the exact per-login systemd scope.
fn process(proc: &Path, leader: u32, uid: u32, scope: &str) -> Result<(String, u64, i64)> {
    ensure!(leader > 1, CHANGED);
    let path = proc.join(leader.to_string());
    let exe = fs::read_link(path.join("exe"))?;
    ensure!(
        matches!(
            exe.to_str(),
            Some(
                "/usr/sbin/sshd"
                    | "/usr/lib/openssh/sshd-session"
                    | "/usr/libexec/openssh/sshd-session"
                    | "/usr/lib/ssh/sshd-session"
                    | "/usr/libexec/sshd-session"
            )
        ),
        crate::language::Msg("server.ssh.process")
    );
    let contents = |file: &Path| -> Result<String> {
        Ok(String::from_utf8(runtime::read_limited(
            file,
            1024 * 1024,
        )?)?)
    };
    let member = format!("0::/user.slice/user-{uid}.slice/{scope}");
    ensure!(
        contents(&path.join("cgroup"))?
            .lines()
            .any(|row| row == member),
        CHANGED
    );
    let stat = contents(&path.join("stat"))?;
    let ticks = stat
        .rsplit_once(") ")
        .and_then(|(_, tail)| tail.split_whitespace().nth(19))
        .ok_or(CHANGED)?
        .parse::<u64>()?;
    let boot = contents(&proc.join("sys/kernel/random/boot_id"))?;
    let boot = Uuid::parse_str(boot.trim())?;
    let epoch = contents(&proc.join("stat"))?
        .lines()
        .find_map(|s| s.strip_prefix("btime "))
        .ok_or(CHANGED)?
        .parse::<i64>()?;
    // SAFETY: sysconf reads a single constant system property.
    let rate = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    ensure!(rate > 0 && ticks > 0 && epoch > 0, CHANGED);
    let started = epoch
        .checked_add(i64::try_from(ticks / rate as u64)?)
        .ok_or(CHANGED)?;
    Ok((boot.to_string(), ticks, started))
}

fn session(raw: &str, proc: &Path, id: &str, u: &User) -> Result<Option<Value>> {
    let mut properties = BTreeMap::new();
    for line in raw.lines().filter(|s| !s.is_empty()) {
        let (key, value) = line.split_once('=').ok_or(CHANGED)?;
        ensure!(properties.insert(key, value).is_none(), CHANGED);
    }
    let get = |key: &str| properties.get(key).copied().unwrap_or("");
    let remote = get("RemoteHost").parse::<std::net::IpAddr>().ok();
    // pam_systemd can mark a connection from localhost as non-remote.
    // Require a genuine SSH PAM session and a numeric loopback peer then.
    if !matches!(get("Service"), "sshd" | "sshd-session")
        || !(get("Remote") == "yes"
            || get("Remote") == "no" && remote.is_some_and(|ip| ip.is_loopback()))
    {
        return Ok(None);
    }
    ensure!(
        valid_session(id)
            && get("Id") == id
            && get("Name") == u.user
            && get("User").parse::<u32>().ok() == Some(u.uid),
        CHANGED
    );
    let tty = get("TTY");
    let tty = if tty.len() <= 64
        && tty
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-._".contains(&c))
    {
        tty
    } else {
        ""
    };
    let leader = get("Leader").parse::<u32>().unwrap_or_default();
    let scope = get("Scope");
    let observed = process(proc, leader, u.uid, scope).ok();
    let reason = if !u.eligible() {
        Some(Msg("server.ssh_check.read_only"))
    } else if observed.is_none()
        || remote.is_none()
        || scope != format!("session-{id}.scope")
        || !matches!(
            get("Class"),
            "user" | "user-early" | "user-light" | "background"
        )
        || !matches!(get("State"), "active" | "online")
    {
        Some(Msg("server.ssh_check.session"))
    } else {
        None
    };
    // The human-readable wall clock can jump while the guest synchronizes
    // time. Bind to the boot and kernel ticks, not the derived display date.
    let identity = digest(serde_json::to_vec(&(
        id,
        u,
        leader,
        observed.as_ref().map(|(boot, ticks, _)| (boot, ticks)),
        get("TimestampMonotonic"),
        scope,
        tty,
        remote,
        get("Service"),
    ))?);
    Ok(Some(
        json!({"session":id,"identity":identity,"user":u.user,"uid":u.uid,"remote":remote,
        "tty":tty,"started":observed.map(|v|v.2),"terminable":reason.is_none(),"reason":reason.map(Msg::english).unwrap_or_default(),"labels":{"reason":reason.map(Msg::presentation)}}),
    ))
}

async fn inspect(
    u: &User,
    id: &str,
    proc: &Path,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<Option<Value>> {
    ensure!(valid_session(id), CHANGED);
    let mut args = FIELDS.to_vec();
    args.extend(["--all", "show-session", id]);
    session(&run(&args).await?, proc, id, u)
}

async fn list_from(
    u: &User,
    proc: &Path,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<Vec<Value>> {
    let ids = selected(&run(&["--no-legend", "list-sessions"]).await?, u)?;
    let mut list = Vec::new();
    for id in ids {
        if let Some(record) = inspect(u, &id, proc, run).await? {
            list.push(record);
        }
    }
    Ok(list)
}

pub(super) async fn list(u: &User) -> Result<Vec<Value>> {
    timeout(
        Duration::from_secs(8),
        list_from(u, Path::new("/proc"), &loginctl),
    )
    .await?
}

pub(super) async fn execute(op: &str, data: &Value, review: &Review<'_>) -> Result<Value> {
    change(op, data, review, Path::new("/proc"), &loginctl).await
}

async fn change(
    op: &str,
    data: &Value,
    review: &Review<'_>,
    proc: &Path,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<Value> {
    managed_keys::check_fields(data, &["session", "identity"])?;
    let user = review.user;
    let id = text(data, "session")?;
    ensure!(
        user.eligible() && valid_session(id),
        crate::language::Msg("server.ssh.choose_session")
    );
    let at = prepared(data, now())?;
    ensure!(
        at > now() - 90,
        crate::language::Msg("server.ssh.session_expired")
    );
    let mut proof = inspect(user, id, proc, run).await?.ok_or(CHANGED)?;
    ensure!(
        proof["terminable"] == true,
        crate::language::Msg("server.ssh.session_state")
    );
    ensure!(
        proof["identity"] == text(data, "identity")?,
        crate::language::Msg("server.ssh.session_changed")
    );
    proof["recovery"] = json!(review.recovery.user);
    proof["prepared"] = json!(at);
    proof["plan"] = json!(digest(serde_json::to_vec(&(
        "ssh-session-v1",
        &proof["identity"],
        at,
        &user.home,
        review.recovery,
        &review.recovery.home,
        &review.recovery_settings.stamp,
        review.recovery_keys("")?
    ))?));
    if op == "ssh-session-plan" {
        return Ok(proof);
    }
    ensure!(
        op == "ssh-session-apply",
        crate::language::Msg("server.ssh.session_action")
    );
    confirm(data, &proof)?;
    let current = inspect(user, id, proc, run).await?.ok_or(CHANGED)?;
    ensure!(
        current["terminable"] == true && current["identity"] == proof["identity"],
        CHANGED
    );
    // logind terminates exactly this login scope, never all sessions of a
    // user. No signal is sent to a mutable or client-supplied PID.
    run(&["terminate-session", id])
        .await
        .map_err(|error| crate::language::Msg("server.ssh.end_unconfirmed").because(error))?;
    for _ in 0..15 {
        let listing = run(&["--no-legend", "list-sessions"])
            .await
            .map_err(|error| crate::language::Msg("server.ssh.end_sent").because(error))?;
        if !selected(&listing, user)?.contains(id) {
            proof["applied"] = json!(true);
            return Ok(proof);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    bail!(crate::language::Msg("server.ssh.still_listed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        os::unix::fs::symlink,
    };

    fn property(id: &str, login: &str, pid: u32) -> String {
        format!(
            "Id={id}\nUser=1040\nName={login}\nLeader={pid}\nService=sshd\nState=active\nScope=session-{id}.scope\nRemote=yes\nRemoteHost=192.0.2.8\nTTY=pts/5\nClass=user\nType=tty\nTimestampMonotonic=2400\n"
        )
    }

    fn task(base: &Path, pid: u32, id: &str) -> Result<()> {
        let path = base.join(pid.to_string());
        fs::create_dir(&path)?;
        symlink("/usr/sbin/sshd", path.join("exe"))?;
        fs::write(
            path.join("cgroup"),
            format!("0::/user.slice/user-1040.slice/session-{id}.scope\n"),
        )?;
        fs::write(
            path.join("stat"),
            format!("{pid} (sshd) S {} 2400 0", "0 ".repeat(18)),
        )?;
        Ok(())
    }

    fn machine() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::create_dir_all(root.join("sys/kernel/random"))?;
        fs::write(
            root.join("sys/kernel/random/boot_id"),
            Uuid::new_v4().to_string(),
        )?;
        fs::write(root.join("stat"), "btime 1704067200\n")?;
        task(root, 900, "c8")?;
        task(root, 901, "c9")?;
        Ok(dir)
    }

    #[tokio::test]
    async fn exact_logind_session_requires_fresh_identity_and_preserves_a_sibling() -> Result<()> {
        let dir = machine()?;
        let user = &users("anna:x:1040:1040::/home/anna:/bin/bash")[0];
        let policy = Policy::from_effective(
            "pubkeyauthentication yes\npubkeyacceptedalgorithms ssh-ed25519",
            Some(user),
            (9, 1),
        );
        let backup = [Fingerprint {
            fingerprint: "SHA256:fixture".into(),
            algorithm: "ssh-ed25519".into(),
            plain: true,
            source: LEGACY[0].into(),
        }];
        let review = Review {
            user,
            recovery: user,
            settings: &policy,
            recovery_settings: &policy,
            existing: &[],
            backup: &backup,
            stamp: "",
        };
        let prior = property("c8", "anna", 900);
        let next = RefCell::new(prior.clone());
        let changes = Cell::new(0);
        let mutate_before_send = Cell::new(false);
        let show = Cell::new(0);
        let run = async |args: &[&str]| -> Result<String> {
            match args {
                ["--no-legend", "list-sessions"] => Ok(format!(
                    "{}c9 1040 anna - pts/6\n3 0 root - pts/4\n",
                    if changes.get() == 0 {
                        "c8 1040 anna - pts/5\n"
                    } else {
                        ""
                    }
                )),
                [.., "show-session", "c8"] => {
                    let value = next.borrow().clone();
                    show.set(show.get() + 1);
                    if mutate_before_send.replace(false) {
                        next.replace(prior.replace("pts/5", "pts/22"));
                    }
                    Ok(value)
                }
                [.., "show-session", "c9"] => {
                    Ok(property("c9", "anna", 901).replace("pts/5", "pts/6"))
                }
                ["terminate-session", "c8"] => {
                    changes.set(changes.get() + 1);
                    Ok(String::new())
                }
                _ => panic!("unexpected call {args:?}"),
            }
        };
        let sessions = list_from(user, dir.path(), &run).await?;
        assert_eq!(sessions.len(), 2);
        let first = &sessions[0];
        assert!(first["terminable"] == true && first["started"].is_number());
        assert_ne!(first["identity"], sessions[1]["identity"]);
        let ask =
            json!({"user":"anna","recovery":"anna","session":"c8","identity":first["identity"]});
        let plan = change("ssh-session-plan", &ask, &review, dir.path(), &run).await?;
        let mut execute = ask.clone();
        execute["plan"] = plan["plan"].clone();
        execute["prepared"] = plan["prepared"].clone();
        execute["confirm"] = json!(true);
        assert!(
            change("ssh-session-apply", &execute, &review, dir.path(), &run)
                .await
                .is_err()
        );
        execute["verified_access"] = json!(true);
        let mut stale = execute.clone();
        stale["prepared"] = json!(now() - 91);
        assert!(
            change("ssh-session-apply", &stale, &review, dir.path(), &run)
                .await
                .is_err()
        );
        for changed in [
            prior.replace("anna", "eve"),
            prior.replace("192.0.2.8", "192.0.2.20"),
            prior.replace("2400", "2401"),
            prior.replace("sshd", "login"),
            prior.replace("900", "901"),
            prior.replace("active", "closing"),
        ] {
            next.replace(changed);
            assert!(
                change("ssh-session-apply", &execute, &review, dir.path(), &run)
                    .await
                    .is_err()
            );
        }
        next.replace(prior.clone());
        let missing = Review {
            backup: &[],
            ..review
        };
        assert!(
            change("ssh-session-plan", &ask, &missing, dir.path(), &run)
                .await
                .is_err()
        );
        mutate_before_send.set(true);
        assert!(
            change("ssh-session-apply", &execute, &review, dir.path(), &run)
                .await
                .is_err()
        );
        assert_eq!(changes.get(), 0);
        next.replace(prior.clone());
        let count = show.get();
        let reply = change("ssh-session-apply", &execute, &review, dir.path(), &run).await?;
        assert_eq!(reply["applied"], true);
        assert_eq!(show.get() - count, 2);
        assert_eq!(changes.get(), 1);
        assert_eq!(
            list_from(user, dir.path(), &run).await?,
            vec![sessions[1].clone()]
        );
        Ok(())
    }

    #[tokio::test]
    async fn unverified_or_reused_session_is_not_a_termination_target() -> Result<()> {
        let dir = machine()?;
        let user = &users("anna:x:1040:1040::/home/anna:/bin/bash")[0];
        let raw = property("c8", "anna", 900);
        let parse = |line: &str| session(line, dir.path(), "c8", user);
        let first = parse(&raw)?.unwrap();
        fs::write(dir.path().join("stat"), "btime 1704067210\n")?;
        assert_eq!(parse(&raw)?.unwrap()["identity"], first["identity"]);
        assert!(parse(&raw.replace("sshd", "login"))?.is_none());
        assert!(parse(&raw.replace("Remote=yes", "Remote=no"))?.is_none());
        assert!(
            parse(
                &raw.replace("Remote=yes", "Remote=no")
                    .replace("192.0.2.8", "127.0.0.1")
            )?
            .unwrap()["terminable"]
                == true
        );
        fs::write(
            dir.path().join("900/stat"),
            format!("900 (sshd) R {} 3000 0", "0 ".repeat(18)),
        )?;
        assert_ne!(parse(&raw)?.unwrap()["identity"], first["identity"]);
        fs::write(
            dir.path().join("900/cgroup"),
            "0::/system.slice/ssh.service\n",
        )?;
        assert_eq!(parse(&raw)?.unwrap()["terminable"], false);
        for bad in [
            "", "auto", "self", "--all", "c0", "0", "2;3", "2/3", "-1", "1 2",
        ] {
            assert!(!valid_session(bad));
        }
        let offline = async |_: &[&str]| -> Result<String> { bail!("no logind") };
        assert!(list_from(user, dir.path(), &offline).await.is_err());
        assert_eq!(
            sessions("anna pts/4 2026-03-01 09:00 (192.0.2.8)")[0]["user"],
            "anna"
        );
        Ok(())
    }
}
