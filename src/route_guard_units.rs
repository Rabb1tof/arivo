//! The socket units retain loopback bindings when the worker restarts. They
//! start before Traefik but stopping one never stops the panel's proxy.
use super::*;
use std::{io::Write, os::unix::fs::PermissionsExt};

const DAEMON_FILE: &str = "/etc/systemd/system/arivo-route-guard@.service";
const TEMPLATE: &str = "/etc/systemd/system/arivo-route-guard@.socket";
const SOCKET: &str = "[Unit]
Description=Arivo private route socket %i
Before=arivo-traefik.service
RefuseManualStop=yes
[Socket]
ListenStream=127.0.0.1:%i
ListenDatagram=127.0.0.1:%i
Accept=no
TriggerLimitIntervalSec=0
[Install]
WantedBy=sockets.target
";

// The only namespace operation is entering the authorized service's netns
// on a one-use thread. No Docker API, external network or writable storage.
// systemd includes pidfd_getfd in @debug. Subtract just that syscall from
// the deny list so a UDP session can keep its verified listener reserved.
const WORKER: &str = "[Unit]
Description=Arivo private route owner checks for %i
StartLimitIntervalSec=0
Requires=arivo-route-guard@%i.socket
After=arivo-route-guard@%i.socket
[Service]
Type=notify
NotifyAccess=main
ExecStart=/usr/local/bin/arivo route-guard
CapabilityBoundingSet=CAP_SYS_ADMIN CAP_SYS_PTRACE CAP_DAC_READ_SEARCH
NoNewPrivileges=yes
PrivateDevices=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
RestrictNamespaces=net
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
SystemCallArchitectures=native
SystemCallFilter=~@mount @reboot @swap @module @clock @raw-io @debug
SystemCallFilter=pidfd_getfd
InaccessiblePaths=-/run/docker.sock -/run/containerd -/run/arivo-executor.sock
IPAddressDeny=any
IPAddressAllow=localhost
UMask=0077
LimitCORE=0
TasksMax=10
MemoryMax=64M
TimeoutStartSec=15
TimeoutStopSec=10
Restart=on-failure
RestartSec=2
";
const FILES: [(&str, &str); 2] = [(DAEMON_FILE, WORKER), (TEMPLATE, SOCKET)];

fn socket(port: u16) -> String {
    format!("arivo-route-guard@{port}.socket")
}

fn daemon(port: u16) -> String {
    format!("arivo-route-guard@{port}.service")
}

fn owned(path: &Path, expected: &str) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        value => value?,
    };
    ensure!(
        meta.is_file()
            && meta.uid() == 0
            && meta.mode() & 0o022 == 0
            && crate::runtime::read_limited(path, 16384)? == expected.as_bytes(),
        SERVICE
    );
    Ok(true)
}

fn verify(report: &str, name: &str, path: &str, present: bool) -> Result<bool> {
    let get = |key| report.lines().find_map(|s| s.strip_prefix(key));
    ensure!(
        get("Id=") == Some(name)
            && matches!(get("ActiveState="), Some("active" | "inactive" | "failed"))
            && get("DropInPaths=").is_none_or(str::is_empty)
            && if present {
                get("LoadState=") == Some("loaded")
                    && get("FragmentPath=") == Some(path)
                    && get("NeedDaemonReload=") == Some("no")
            } else {
                get("LoadState=") == Some("not-found")
                    && get("FragmentPath=").is_none_or(str::is_empty)
                    && get("ActiveState=") == Some("inactive")
            },
        SERVICE
    );
    Ok(get("ActiveState=") == Some("active"))
}

async fn inspect(name: &str, path: &str, present: bool) -> Result<bool> {
    let report = crate::gateway::units::control(&[
        "show",
        "--no-pager",
        "--property=Id,LoadState,ActiveState,FragmentPath,DropInPaths,NeedDaemonReload",
        "--",
        name,
    ])
    .await
    .map_err(|e| SERVICE.because(e))?;
    verify(&report, name, path, present)
}

pub(crate) async fn listening(grant: &Grant) -> bool {
    if !owned(Path::new(TEMPLATE), SOCKET).unwrap_or(false)
        || !owned(Path::new(DAEMON_FILE), WORKER).unwrap_or(false)
        || !load(Path::new(crate::gateway::ROOT)).is_ok_and(|all| all.get(&grant.id) == Some(grant))
    {
        return false;
    }
    inspect(&daemon(grant.listen), DAEMON_FILE, true)
        .await
        .is_ok()
        && inspect(&socket(grant.listen), TEMPLATE, true)
            .await
            .unwrap_or(false)
}

pub(crate) fn check_removal() -> Result<()> {
    for (path, body) in FILES {
        owned(Path::new(path), body)?;
    }
    Ok(())
}

fn install(path: &Path, body: &str) -> Result<()> {
    let dir = path.parent().ok_or(SERVICE)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(body.as_bytes())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

async fn prepare_units(ports: &BTreeSet<u16>) -> Result<()> {
    check_removal()?;
    let service = Path::new(DAEMON_FILE).try_exists()?;
    let template = Path::new(TEMPLATE).try_exists()?;
    for port in ports {
        inspect(&daemon(*port), DAEMON_FILE, service).await?;
        inspect(&socket(*port), TEMPLATE, template).await?;
    }
    for (name, body) in FILES {
        if !Path::new(name).try_exists()? {
            install(Path::new(name), body)?;
        }
    }
    if !service || !template {
        crate::gateway::units::control(&["daemon-reload"]).await?;
    }
    check_removal()?;
    for port in ports {
        inspect(&daemon(*port), DAEMON_FILE, true).await?;
        inspect(&socket(*port), TEMPLATE, true).await?;
    }
    Ok(())
}

async fn sockets(ports: impl Iterator<Item = u16>, enable: bool) -> Result<()> {
    let ports = ports.collect::<Vec<_>>();
    let names = ports.iter().copied().map(socket).collect::<Vec<_>>();
    if names.is_empty() {
        return Ok(());
    }
    let mut args = if enable {
        vec!["enable", "--now", "--"]
    } else {
        vec!["disable", "--"]
    };
    args.extend(names.iter().map(String::as_str));
    crate::gateway::units::control(&args)
        .await
        .map_err(|e| SERVICE.because(e))?;
    // Each binding has its own worker. Adding one socket must never replace
    // a worker with existing connections. During removal systemd and the
    // worker retain references to the socket until both units have stopped.
    // RefuseManualStop keeps sockets reserved if an operator stops a worker.
    // There is no persistent target whose stop could release a live binding.
    if enable {
        let workers = ports.iter().copied().map(daemon).collect::<Vec<_>>();
        let mut args = vec!["start", "--"];
        args.extend(workers.iter().map(String::as_str));
        crate::gateway::units::control(&args)
            .await
            .map_err(|e| SERVICE.because(e))?;
    } else {
        release(&names).await?;
    }
    for (name, port) in names.iter().zip(ports) {
        ensure!(
            inspect(name, TEMPLATE, true).await? == enable
                && inspect(&daemon(port), DAEMON_FILE, true).await? == enable,
            SERVICE
        );
    }
    Ok(())
}

// A transient conflict permits an indirect stop only during revocation.
// The worker requires its socket, so systemd waits for both to exit. Names
// come exclusively from validated local grant ports after route withdrawal.
async fn release(names: &[String]) -> Result<()> {
    let sockets = names.join(" ");
    let args = [
        "--quiet",
        "--collect",
        "--wait",
        "--property=DynamicUser=yes",
        &format!("--property=Conflicts={sockets}"),
        &format!("--property=After={sockets}"),
        "--",
        "/usr/bin/true",
    ];
    #[cfg(test)]
    if crate::gateway::units::FIXTURE.try_with(|_| ()).is_ok() {
        crate::gateway::units::control(&args).await?;
        return Ok(());
    }
    output(program("/usr/bin/systemd-run").args(args), 30, 1024)
        .await
        .map_err(|e| SERVICE.because(e))?;
    Ok(())
}

async fn reconcile(root: &Path, ports: &BTreeSet<u16>, grants: &Grants) -> Result<()> {
    let wanted = grants
        .values()
        .map(|g| g.listen)
        .filter(|p| ports.contains(p))
        .collect::<BTreeSet<_>>();
    // The caller has already unlinked revoked routes. Retain the receipt
    // until shutdown is verified, and record new grants before activation.
    // A crash then leaves only removable, inactive grants, never an enabled
    // socket whose identity and ownership have been forgotten.
    sockets(ports.difference(&wanted).copied(), false).await?;
    write_atomic(&root.join(FILE), serde_json::to_vec(grants)?, 0o600)?;
    sockets(wanted.iter().copied(), true).await?;
    Ok(())
}

pub(super) async fn transition(root: &Path, old: &Grants, next: &Grants) -> Result<()> {
    if old == next {
        return Ok(());
    }
    // An unrelated inactive grant must not block a revocation.
    let ports = old
        .values()
        .filter(|g| !next.contains_key(&g.id))
        .chain(next.values().filter(|g| !old.contains_key(&g.id)))
        .map(|g| g.listen)
        .collect();
    prepare_units(&ports).await?;
    if let Err(error) = reconcile(root, &ports, next).await {
        reconcile(root, &ports, old)
            .await
            .map_err(|e| SERVICE.because(e))?;
        if old.is_empty() {
            remove().await?;
        }
        return Err(error);
    }
    if next.is_empty() {
        remove().await?;
    }
    Ok(())
}

pub(crate) async fn remove() -> Result<()> {
    check_removal()?;
    let root = Path::new(crate::gateway::ROOT);
    if Path::new(DAEMON_FILE).try_exists()? || Path::new(TEMPLATE).try_exists()? {
        let current = load(root)?;
        let ports = current.values().map(|g| g.listen).collect::<BTreeSet<_>>();
        prepare_units(&ports).await?;
        if !current.is_empty() {
            reconcile(root, &ports, &Grants::new()).await?;
        }
        for (path, body) in FILES {
            if owned(Path::new(path), body)? {
                fs::remove_file(path)?;
            }
        }
        crate::gateway::units::control(&["daemon-reload"]).await?;
    }
    if root.join(FILE).try_exists()? {
        ensure!(load(root)?.is_empty(), SERVICE);
        fs::remove_file(root.join(FILE))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/cases/route_guard_units.rs"]
mod tests;
