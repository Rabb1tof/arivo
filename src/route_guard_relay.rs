//! Socket-activated transport for executor-issued grants only. No management
//! interface, Docker socket, shell, destination supplied by a client or TLS keys.
use super::*;
use std::{
    net::{SocketAddr, TcpStream},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr as UnixAddress, UnixDatagram},
    },
    sync::Arc,
};
use tokio::{
    net::{TcpListener as Tcp, TcpStream as Stream, UdpSocket as Udp},
    sync::{Semaphore, mpsc, watch},
    time::{Instant, sleep_until},
};

const IDLE: Duration = Duration::from_secs(8);
const MAX_PACKET: usize = 65507;

// setns affects only the calling thread. Never change the network namespace
// of the executor, a Tokio worker or a reusable blocking thread. The created
// socket stays in the original container namespace even after IP reassignment.
fn connect<T: Send + 'static>(
    namespace: Option<fs::File>,
    open: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let Some(net) = namespace else { return open() };
    std::thread::Builder::new()
        .spawn(move || {
            // SAFETY: net is an open, verified network namespace handle. The
            // thread owns it for this syscall and exits after creating the socket.
            ensure!(
                unsafe { libc::setns(net.as_raw_fd(), libc::CLONE_NEWNET) } == 0,
                ISOLATION
            );
            open()
        })?
        .join()
        .map_err(|_| SERVICE)?
}

fn upstream(grant: &Grant) -> Result<TcpStream> {
    let proof = owner::listener(grant)?;
    let destination = SocketAddr::from((LOOPBACK, grant.port));
    let stream = connect(proof.namespace, move || {
        Ok(TcpStream::connect_timeout(
            &destination,
            Duration::from_secs(2),
        )?)
    })?;
    // The TCP handshake can finish before accept(). Until the accepted
    // socket belongs to the reviewed process, neither side receives bytes.
    let client = stream.local_addr()?.port();
    for delay in [0, 5, 15, 30, 50, 100] {
        if delay != 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        if let Ok(actual) = owner::prove(grant, Some(client)) {
            ensure!(actual.network == proof.network, OWNER);
            // Some HTTP servers fork after accept(). An authorized worker
            // must belong to the same executable and cgroup (checked above)
            // and its original listener must still belong to that service.
            if actual.pid != proof.pid {
                let current = owner::listener(grant)?;
                ensure!(
                    current.pid == proof.pid && current.socket == proof.socket,
                    OWNER
                );
            }
            stream.set_nonblocking(true)?;
            return Ok(stream);
        }
    }
    Err(OWNER.into())
}

async fn tcp(
    socket: Tcp,
    grant: Grant,
    limits: Limits,
    mut policy: watch::Receiver<bool>,
) -> Result<()> {
    loop {
        let (mut client, address) = socket.accept().await?;
        if !address.ip().is_loopback() || !*policy.borrow_and_update() {
            continue;
        }
        let Ok(slot) = limits.sessions.clone().try_acquire_owned() else {
            continue;
        };
        let lookups = limits.lookups.clone();
        let grant = grant.clone();
        let mut allowed = policy.clone();
        tokio::spawn(async move {
            let _slot = slot;
            // Session permits also bound the queue for the more expensive
            // owner checks. A burst can wait without dropping every third
            // connection from a browser opening a page.
            let Ok(lookup) = lookups.acquire_owned().await else {
                return;
            };
            if !*allowed.borrow() {
                return;
            }
            let Ok(Ok(stream)) = tokio::task::spawn_blocking(move || {
                let _lookup = lookup;
                upstream(&grant)
            })
            .await
            else {
                return;
            };
            let Ok(mut service) = Stream::from_std(stream) else {
                return;
            };
            tokio::select! {
                biased;
                _=allowed.changed()=>{},
                _=tokio::io::copy_bidirectional(&mut client, &mut service)=>{},
            }
        });
    }
}

async fn datagrams(
    socket: Arc<Udp>,
    peer: SocketAddr,
    grant: Grant,
    mut rx: mpsc::Receiver<Vec<u8>>,
    mut policy: watch::Receiver<bool>,
    lookups: Arc<Semaphore>,
) -> Result<()> {
    let verify = grant.clone();
    let lookup = lookups.clone().acquire_owned().await?;
    if !*policy.borrow() {
        return Ok(());
    }
    let (backend, stamp, _reservation) = tokio::task::spawn_blocking(move || {
        let _lookup = lookup;
        let proof = owner::listener(&verify)?;
        let net = proof.namespace.ok_or(ISOLATION)?;
        let stamp = (proof.pid, proof.socket, proof.network);
        let backend = connect(Some(net), move || {
            let socket = UdpSocket::bind((LOOPBACK, 0))?;
            socket.connect((LOOPBACK, verify.port))?;
            socket.set_nonblocking(true)?;
            Ok(socket)
        })?;
        Ok::<_, anyhow::Error>((backend, stamp, proof.reservation.ok_or(ISOLATION)?))
    })
    .await??;
    let backend = Udp::from_std(backend)?;
    let mut buffer = vec![0; MAX_PACKET];
    let mut until = Instant::now() + IDLE;
    let mut next = Instant::now() + Duration::from_secs(1);
    loop {
        tokio::select! {
            biased;
            _=policy.changed()=>return Ok(()),
            _=sleep_until(until)=>return Ok(()),
            _=sleep_until(next)=>{
                let verify = grant.clone();
                let permit = lookups.clone().acquire_owned().await?;
                let proof = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    owner::listener(&verify)
                }).await??;
                ensure!((proof.pid, proof.socket, proof.network) == stamp,OWNER);
                next=Instant::now()+Duration::from_secs(1);
            }
            data=rx.recv()=>{
                let Some(bytes) = data else {return Ok(())};
                backend.send(&bytes).await?;
                until=Instant::now()+IDLE;
            }
            n=backend.recv(&mut buffer)=>{
                socket.send_to(&buffer[..n?],peer).await?;
            }
        }
    }
}

async fn udp(
    socket: Udp,
    grant: Grant,
    limits: Limits,
    mut policy: watch::Receiver<bool>,
) -> Result<()> {
    let socket = Arc::new(socket);
    let mut peers = BTreeMap::<SocketAddr, mpsc::Sender<Vec<u8>>>::new();
    let mut buffer = vec![0; MAX_PACKET];
    loop {
        let (len, peer) = socket.recv_from(&mut buffer).await?;
        if !peer.ip().is_loopback() || !*policy.borrow_and_update() {
            continue;
        }
        if peers.get(&peer).is_none_or(mpsc::Sender::is_closed) {
            peers.retain(|_, tx| !tx.is_closed());
            let Ok(slot) = limits.sessions.clone().try_acquire_owned() else {
                continue;
            };
            let (tx, rx) = mpsc::channel(4);
            peers.insert(peer, tx);
            let run = datagrams(
                socket.clone(),
                peer,
                grant.clone(),
                rx,
                policy.clone(),
                limits.lookups.clone(),
            );
            tokio::spawn(async move {
                let _slot = slot;
                let _ = run.await;
            });
        }
        if let Ok(permit) = peers[&peer].try_reserve() {
            permit.send(buffer[..len].to_vec());
        }
    }
}

#[derive(Clone)]
struct Limits {
    sessions: Arc<Semaphore>,
    lookups: Arc<Semaphore>,
}

enum Socket {
    Tcp(Tcp),
    Udp(Udp),
}

fn inherited(first: i32, count: i32) -> Result<BTreeMap<(u16, bool), Socket>> {
    ensure!(first >= 3 && (1..=2).contains(&count), SERVICE);
    let mut sockets = BTreeMap::new();
    for raw in first..first + count {
        // SAFETY: duplicate only an inherited descriptor. No ownership of
        // the original is assumed even for a malformed service environment.
        let fd = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, first + count) };
        ensure!(fd >= 0, SERVICE);
        // SAFETY: F_DUPFD_CLOEXEC returned a fresh descriptor owned here.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut kind = 0i32;
        let mut len = size_of::<i32>() as libc::socklen_t;
        // SAFETY: kind and len are initialized writable objects and remain
        // valid for the duration of this synchronous system call.
        ensure!(
            unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_TYPE,
                    (&raw mut kind).cast(),
                    &mut len,
                )
            } == 0,
            SERVICE
        );
        let (address, socket) = match kind {
            libc::SOCK_STREAM => {
                let listener = TcpListener::from(owned);
                listener.set_nonblocking(true)?;
                (
                    listener.local_addr()?,
                    Socket::Tcp(Tcp::from_std(listener)?),
                )
            }
            libc::SOCK_DGRAM => {
                let listener = UdpSocket::from(owned);
                listener.set_nonblocking(true)?;
                (
                    listener.local_addr()?,
                    Socket::Udp(Udp::from_std(listener)?),
                )
            }
            _ => return Err(SERVICE.into()),
        };
        ensure!(
            address.ip() == LOOPBACK
                && (29000..31000).contains(&address.port())
                && sockets
                    .insert((address.port(), kind == libc::SOCK_STREAM), socket)
                    .is_none(),
            SERVICE
        );
    }
    Ok(sockets)
}

fn ready(path: &str) -> Result<()> {
    let socket = UnixDatagram::unbound()?;
    let addr = if let Some(name) = path.strip_prefix('@') {
        UnixAddress::from_abstract_name(name)?
    } else {
        UnixAddress::from_pathname(path)?
    };
    socket.send_to_addr(b"READY=1", &addr)?;
    Ok(())
}

pub(crate) async fn serve() -> Result<()> {
    ensure!(
        crate::install::root() && std::env::var("LISTEN_PID")? == std::process::id().to_string(),
        SERVICE
    );
    let mut sockets = inherited(3, std::env::var("LISTEN_FDS")?.parse()?)?;
    let (port, _) = *sockets.keys().next().ok_or(SERVICE)?;
    ensure!(
        sockets.len() == 2 && sockets.keys().all(|(p, _)| *p == port),
        SERVICE
    );
    let root = Path::new(crate::gateway::ROOT);
    let grant = load(root)?
        .into_values()
        .find(|g| g.listen == port)
        .ok_or(SERVICE)?;
    let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let (policy, allowed) = watch::channel(crate::local_policy::route_targets_enabled());
    let limits = Limits {
        sessions: Arc::new(Semaphore::new(32)),
        lookups: Arc::new(Semaphore::new(2)),
    };
    let mut task = match sockets
        .remove(&(port, grant.protocol == "tcp"))
        .ok_or(SERVICE)?
    {
        Socket::Tcp(s) => tokio::spawn(tcp(s, grant.clone(), limits, allowed)),
        Socket::Udp(s) => tokio::spawn(udp(s, grant.clone(), limits, allowed)),
    };
    drop(sockets);
    ready(&std::env::var("NOTIFY_SOCKET")?)?;
    loop {
        tokio::select! {
            _=stop.recv()=>return Ok(()),
            _=&mut task=>return Err(SERVICE.into()),
            _=tokio::time::sleep(Duration::from_millis(500))=>{
                let enabled = crate::local_policy::route_targets_enabled() && load(root).is_ok_and(|next|next.get(&grant.id)==Some(&grant));
                policy.send_if_modified(|value| {
                    if *value == enabled {false} else {*value=enabled; true}
                });
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/cases/route_guard_relay.rs"]
mod tests;
