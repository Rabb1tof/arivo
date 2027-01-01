//! Bind to the exact service cgroup and listening process. Never retain a
//! container address. Private network namespace descriptors pin their owner.
use super::*;
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::PathBuf,
};

pub(super) fn validate_group(
    group: &str,
    name: &str,
    container: Option<&str>,
    target: &str,
) -> Result<()> {
    ensure!(
        group.len() <= 1024
            && group.starts_with('/')
            && group[1..].split('/').all(|part| {
                !part.is_empty()
                    && !matches!(part, "." | "..")
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.:@\\".contains(&c))
            }),
        INVALID
    );
    let unit = group.rsplit('/').next().unwrap_or_default();
    match container {
        Some(id) => ensure!(
            target.starts_with("docker:")
                && crate::docker_inventory::valid_id(id)
                && (unit == id || unit == format!("docker-{id}.scope")),
            INVALID
        ),
        None => ensure!(target.starts_with("systemd:") && unit == name, INVALID),
    }
    Ok(())
}

fn container_owner(data: &Value, protocol: &str, port: u16) -> Result<(u32, String)> {
    let host = &data["HostConfig"];
    let mode = field(host, "NetworkMode");
    let id = field(data, "Id");
    let pid = data["State"]["Pid"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or(OWNER)?;
    ensure!(
        crate::docker_inventory::valid_id(id)
            && data["State"]["Running"] == true
            && pid > 1
            && data["State"]["Paused"] == false
            && !matches!(mode, "" | "host" | "none")
            && !mode.starts_with("container:")
            && host["Privileged"] == false
            && host["PublishAllPorts"] == false,
        OWNER
    );
    let mut keys = vec![format!("{port}/{protocol}")];
    if protocol == "tcp" {
        keys.push(port.to_string());
    }
    let internal = |entry: &Value| {
        entry.is_null()
            || entry.as_array().is_some_and(|rows| {
                rows.iter()
                    .all(|r| matches!(field(r, "HostIp"), "127.0.0.1" | "::1"))
            })
    };
    ensure!(
        keys.iter()
            .any(|key| data["Config"]["ExposedPorts"][key].is_object())
            && keys.iter().all(|key| internal(&host["PortBindings"][key])
                && internal(&data["NetworkSettings"]["Ports"][key])),
        Msg("server.gateway.close_direct")
    );
    Ok((pid, id.to_owned()))
}

pub(super) async fn resolve(
    kind: &str,
    name: &str,
    protocol: &str,
    port: u16,
) -> Result<(String, Option<String>)> {
    let (group, container) = if kind == "docker" {
        let data = crate::external::find(name).await?;
        let (pid, id) = container_owner(&data, protocol, port)?;
        (membership(pid)?, Some(id))
    } else {
        crate::systemd::check_target(name).await?;
        let props = output(
            program("/usr/bin/systemctl").args([
                "show",
                "--property=Id,ControlGroup,ActiveState,NeedDaemonReload",
                "--",
                name,
            ]),
            6,
            8192,
        )
        .await?;
        let text = std::str::from_utf8(&props)?;
        let get = |key| text.lines().find_map(|s| s.strip_prefix(key));
        ensure!(
            get("Id=") == Some(name)
                && get("ActiveState=") == Some("active")
                && get("NeedDaemonReload=") == Some("no"),
            OWNER
        );
        (get("ControlGroup=").ok_or(OWNER)?.to_owned(), None)
    };
    validate_group(
        &group,
        name,
        container.as_deref(),
        &format!("{kind}:{name}"),
    )?;
    Ok((group, container))
}

fn read(path: impl AsRef<Path>, limit: u64) -> Result<String> {
    let mut raw = String::new();
    File::open(path)?.take(limit + 1).read_to_string(&mut raw)?;
    ensure!((raw.len() as u64) <= limit, OWNER);
    Ok(raw)
}

fn membership(pid: u32) -> Result<String> {
    read(format!("/proc/{pid}/cgroup"), 16384)?
        .lines()
        .find_map(|line| line.strip_prefix("0::").map(str::to_owned))
        .ok_or_else(|| OWNER.into())
}

fn processes(group: &str) -> Result<Vec<u32>> {
    let path = Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'));
    let pids = read(path.join("cgroup.procs"), 8192)?
        .lines()
        .map(str::parse)
        .collect::<std::result::Result<Vec<u32>, _>>()?;
    ensure!(
        (1..=256).contains(&pids.len()) && pids.iter().all(|p| *p > 1),
        OWNER
    );
    Ok(pids)
}

// /proc/net represents addresses as native-endian 32-bit words. Both
// supported release targets are little endian. IPv6 dual-stack listeners
// accept IPv4-mapped peers; a v6-only socket fails the connection check.
fn loopback(address: &str) -> bool {
    matches!(address, "0100007F" | "0000000000000000FFFF00000100007F")
}

fn inode(
    tables: &[String; 2],
    protocol: &str,
    port: u16,
    peer: Option<u16>,
    private: bool,
) -> Result<u64> {
    let state = match (protocol, peer) {
        ("tcp", None) => "0A",
        ("tcp", Some(_)) => "01",
        ("udp", None) => "07",
        _ => return Err(OWNER.into()),
    };
    let mut found = None;
    for line in tables.iter().flat_map(|table| table.lines().skip(1)) {
        let mut fields = line.split_ascii_whitespace();
        let (local, number) = fields.nth(1).and_then(|s| s.split_once(':')).ok_or(OWNER)?;
        if u16::from_str_radix(number, 16)? != port {
            continue;
        }
        let (remote, service) = fields.next().and_then(|s| s.split_once(':')).ok_or(OWNER)?;
        if fields.next() != Some(state) {
            continue;
        }
        if let Some(client) = peer
            && (!loopback(remote) || u16::from_str_radix(service, 16)? != client)
        {
            continue;
        }
        ensure!(
            loopback(local)
                || (private
                    && peer.is_none()
                    && matches!(local, "00000000" | "00000000000000000000000000000000")),
            OWNER
        );
        let id = fields.nth(5).ok_or(OWNER)?.parse::<u64>()?;
        ensure!(id > 0 && found.replace(id).is_none(), OWNER);
    }
    found.ok_or_else(|| OWNER.into())
}

fn socket_owner(pids: &[u32], id: u64) -> Result<(u32, i32)> {
    let socket = PathBuf::from(format!("socket:[{id}]"));
    let mut budget = 8192;
    let mut owner = None;
    for pid in pids {
        for entry in fs::read_dir(format!("/proc/{pid}/fd"))? {
            ensure!(budget > 0, OWNER);
            budget -= 1;
            let entry = entry?;
            if fs::read_link(entry.path()).is_ok_and(|link| link == socket) {
                ensure!(owner.is_none_or(|(p, _)| p == *pid), OWNER);
                let number = entry.file_name().to_str().ok_or(OWNER)?.parse::<i32>()?;
                owner = Some((*pid, number));
            }
        }
    }
    owner.ok_or_else(|| OWNER.into())
}

// Keep the verified UDP binding occupied until the flow ends. Unlike a TCP
// connection, a connected UDP socket would otherwise follow the next owner
// of that port in a shared container network namespace. The duplicate is
// used solely as a reservation. Never receive or send on the service socket.
fn udp_reservation(pid: u32, number: i32, inode: u64) -> Result<OwnedFd> {
    // SAFETY: Linux returns a new descriptor on success. No user pointer
    // is passed to either call and both descriptors have a single owner.
    let process = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    ensure!(process >= 0, ISOLATION);
    // SAFETY: pidfd_open returned a new descriptor.
    let process = unsafe { OwnedFd::from_raw_fd(process as i32) };
    // SAFETY: the PID handle lives across this syscall. The kernel checks
    // access and either fails or duplicates exactly one descriptor.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_getfd, process.as_raw_fd(), number, 0) };
    ensure!(fd >= 0, ISOLATION);
    // SAFETY: pidfd_getfd returned a new descriptor. Verify the inode again
    // to reject process exit or descriptor reuse during the lookup.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    exclusive_udp(&fd, inode)?;
    Ok(fd)
}

fn exclusive_udp(socket: &OwnedFd, inode: u64) -> Result<()> {
    let fd = socket.as_raw_fd();
    ensure!(
        fs::metadata(format!("/proc/self/fd/{fd}"))?.ino() == inode,
        ISOLATION
    );
    // An IPv6-only binding or one bound to a particular device need not
    // exclude another receiver on the IPv4 loopback interface.
    for (option, wanted) in [
        (libc::SO_TYPE, libc::SOCK_DGRAM),
        (libc::SO_DOMAIN, libc::AF_INET),
        (libc::SO_REUSEADDR, 0),
        (libc::SO_REUSEPORT, 0),
    ] {
        let mut value = 0i32;
        let mut size = size_of::<i32>() as libc::socklen_t;
        // SAFETY: value and size are initialized and writable throughout.
        ensure!(
            unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    option,
                    (&raw mut value).cast(),
                    &mut size,
                )
            } == 0
                && size as usize == size_of::<i32>()
                && value == wanted,
            ISOLATION
        );
    }
    let mut device = [0u8; libc::IFNAMSIZ];
    let mut size = device.len() as libc::socklen_t;
    // SAFETY: size specifies the full writable byte array length.
    ensure!(
        unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_BINDTODEVICE,
                device.as_mut_ptr().cast(),
                &mut size,
            )
        } == 0
            && size == 0,
        ISOLATION
    );
    Ok(())
}

pub(super) struct Proof {
    pub executable: String,
    pub xray: bool,
    pub namespace: Option<File>,
    pub network: u64,
    pub pid: u32,
    pub socket: u64,
    pub reservation: Option<OwnedFd>,
}

fn program_identity(target: &str, path: &Path, private: bool) -> Result<(String, bool)> {
    let file = path.file_name().and_then(|s| s.to_str()).ok_or(OWNER)?;
    let xray = file == "xray" || file.starts_with("xray-");
    let unit = target.split_once(':').ok_or(OWNER)?.1.to_ascii_lowercase();
    ensure!(
        path.is_absolute()
            && !file.ends_with(" (deleted)")
            && !matches!(
                file,
                "arivo" | "x-ui" | "3x-ui" | "traefik" | "caddy" | "sshd" | "dockerd"
            )
            && (!unit.starts_with("x-ui") && !unit.starts_with("3x-ui") || xray),
        OWNER
    );
    // The external REALITY return leg uses host loopback. A service with
    // PrivateNetwork=yes has its own 127.0.0.1 and can only use normal TCP.
    Ok((
        digest(path.as_os_str().as_encoded_bytes()),
        xray && !private,
    ))
}

pub(super) fn listener(grant: &Grant) -> Result<Proof> {
    prove(grant, None).map_err(|e| {
        if crate::problem::presentation(&e).is_some_and(|m| m.key == ISOLATION.0) {
            e
        } else {
            OWNER.because(e)
        }
    })
}

pub(super) fn prove(grant: &Grant, peer: Option<u16>) -> Result<Proof> {
    // Keep stale grants removable if the panel moved to a different port.
    // The dynamic port policy applies before every new connection.
    crate::bindings::validate_port(grant.port)?;
    let pids = processes(&grant.group)?;
    let first = pids[0];
    let namespace = File::open(format!("/proc/{first}/ns/net"))?;
    let net = namespace.metadata()?.ino();
    let private = net != fs::metadata("/proc/self/ns/net")?.ino();
    ensure!(grant.container.is_none() || private, OWNER);
    ensure!(
        grant.protocol != "udp" || (private && grant.container.is_some()),
        ISOLATION
    );
    let table = |suffix: &str| {
        read(
            format!("/proc/{first}/net/{}{suffix}", grant.protocol),
            4 * 1024 * 1024,
        )
    };
    let socket = inode(
        &[table("")?, table("6")?],
        &grant.protocol,
        grant.port,
        peer,
        private,
    )?;
    let (pid, number) = socket_owner(&pids, socket)?;
    let exe = format!("/proc/{pid}/exe");
    let (mut executable, xray) = program_identity(&grant.target, &fs::read_link(&exe)?, private)?;
    if grant.container.is_none() {
        // A restart is fine, replacing the executable behind a familiar
        // unit name requires another review. Docker already binds the full
        // container ID and may remount its overlay on a routine restart.
        let file = fs::metadata(&exe)?;
        executable = digest(format!(
            "{executable}:{}:{}:{}",
            file.ino(),
            file.ctime(),
            file.ctime_nsec()
        ));
    }
    ensure!(
        membership(pid)? == grant.group
            && fs::metadata(format!("/proc/{pid}/ns/net"))?.ino() == net
            && (grant.executable.is_empty()
                || (grant.executable == executable && grant.xray == xray)),
        OWNER
    );
    Ok(Proof {
        executable,
        xray,
        namespace: private.then_some(namespace),
        network: net,
        pid,
        socket,
        reservation: if grant.protocol == "udp" {
            Some(udp_reservation(pid, number, socket)?)
        } else {
            None
        },
    })
}

#[cfg(test)]
#[path = "../tests/cases/route_guard_owner.rs"]
mod tests;
