use super::*;
use crate::route_guard::tests::grant;
use tokio::time::timeout;

#[tokio::test]
async fn accepts_only_private_socket_activation_and_acknowledges_readiness() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let port = private_port(
        tmp.path(),
        &Grants::new(),
        &uuid::Uuid::new_v4().to_string(),
    )?;
    let tcp = TcpListener::bind((LOOPBACK, port))?;
    let udp = UdpSocket::bind((LOOPBACK, port))?;
    assert!(matches!(
        inherited(tcp.as_raw_fd(), 1)?.get(&(port, true)),
        Some(Socket::Tcp(_))
    ));
    assert!(matches!(
        inherited(udp.as_raw_fd(), 1)?.get(&(port, false)),
        Some(Socket::Udp(_))
    ));
    assert!(inherited(3, 0).is_err());
    assert!(inherited(3, 129).is_err());
    let marker = tempfile::tempfile()?;
    assert!(inherited(marker.as_raw_fd(), 1).is_err());
    let path = tmp.path().join("notify");
    let receiver = UnixDatagram::bind(&path)?;
    receiver.set_read_timeout(Some(Duration::from_secs(1)))?;
    ready(path.to_str().unwrap())?;
    let mut buffer = [0; 32];
    let length = receiver.recv(&mut buffer)?;
    assert_eq!(&buffer[..length], b"READY=1");
    assert!(serve().await.is_err());
    Ok(())
}

#[tokio::test]
async fn failed_namespace_or_owner_proof_never_forwards_to_a_local_listener() -> Result<()> {
    assert_eq!(connect(None, || Ok(42))?, 42);
    assert!(connect(Some(tempfile::tempfile()?), || Ok(42)).is_err());
    let (_sender, policy) = watch::channel(true);
    let limits = Limits {
        sessions: Arc::new(Semaphore::new(1)),
        lookups: Arc::new(Semaphore::new(1)),
    };
    let mut unavailable = grant();
    unavailable.group = format!("/system.slice/{}.service", uuid::Uuid::new_v4());
    let service = Tcp::bind((LOOPBACK, 0)).await?;
    unavailable.port = service.local_addr()?.port();
    assert!(upstream(&unavailable).is_err());
    let proxy = Tcp::bind((LOOPBACK, 0)).await?;
    let address = proxy.local_addr()?;
    let handle = tokio::spawn(tcp(
        proxy,
        unavailable.clone(),
        limits.clone(),
        policy.clone(),
    ));
    let client = Stream::connect(address).await?;
    timeout(Duration::from_secs(2), client.readable()).await??;
    assert_eq!(client.try_read(&mut [0; 16])?, 0);
    assert!(
        timeout(Duration::from_millis(50), service.accept())
            .await
            .is_err()
    );
    handle.abort();
    assert!(handle.await.unwrap_err().is_cancelled());

    unavailable.protocol = "udp".into();
    let service = Udp::bind((LOOPBACK, 0)).await?;
    unavailable.port = service.local_addr()?.port();
    let client = Arc::new(Udp::bind((LOOPBACK, 0)).await?);
    let (_sender, rx) = mpsc::channel(1);
    assert!(
        datagrams(
            client.clone(),
            client.local_addr()?,
            unavailable.clone(),
            rx,
            policy.clone(),
            limits.lookups.clone()
        )
        .await
        .is_err()
    );
    let proxy = Udp::bind((LOOPBACK, 0)).await?;
    let address = proxy.local_addr()?;
    let handle = tokio::spawn(udp(proxy, unavailable, limits, policy));
    client.send_to(b"private", address).await?;
    assert!(
        timeout(Duration::from_millis(100), service.recv(&mut [0; 16]))
            .await
            .is_err()
    );
    handle.abort();
    assert!(handle.await.unwrap_err().is_cancelled());
    Ok(())
}
