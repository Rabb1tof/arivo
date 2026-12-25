//! Forwarded addresses affect audit attribution only. Never apply them to
//! host checks, grants, or LAN restrictions. The panel and SSH tunnels share
//! the same TCP listener, so trusting every loopback connection is unsafe.
use crate::broker::{Client, Task};
use axum::{extract::connect_info::Connected, http::HeaderMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tokio::sync::OnceCell;

#[derive(Clone)]
pub struct Connection {
    pub socket: SocketAddr,
    proxy: Arc<OnceCell<bool>>,
}

impl Connected<SocketAddr> for Connection {
    fn connect_info(socket: SocketAddr) -> Self {
        Self {
            socket,
            proxy: Default::default(),
        }
    }
}
impl Connected<axum::serve::IncomingStream<'_, tokio::net::TcpListener>> for Connection {
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::TcpListener>) -> Self {
        Self::connect_info(*stream.remote_addr())
    }
}

fn forwarded(headers: &HeaderMap, host: &str) -> Option<IpAddr> {
    let single = |key: &str| {
        let mut values = headers.get_all(key).iter();
        let value = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(value)
    };
    if single("x-forwarded-proto")? != "https"
        || !single("x-forwarded-host")?.eq_ignore_ascii_case(host)
    {
        return None;
    }
    // Managed Caddy replaces incoming X-Forwarded-* rather than preserving a
    // user-supplied list. Reject lists and duplicates instead of guessing.
    let ip = single("x-forwarded-for")?
        .parse::<IpAddr>()
        .ok()?
        .to_canonical();
    (!ip.is_unspecified() && !ip.is_multicast()).then_some(ip)
}

impl Connection {
    pub async fn client_ip(
        &self,
        headers: &HeaderMap,
        host: &str,
        port: u16,
        broker: &Client,
    ) -> IpAddr {
        let peer = self.socket.ip();
        if peer != Ipv4Addr::LOCALHOST || !broker.enabled() {
            return peer;
        }
        let Some(ip) = forwarded(headers, host) else {
            return peer;
        };
        // Check the TCP owner once per physical connection. The value in the
        // header is always read afresh: a proxy can reuse it for many clients.
        if *self
            .proxy
            .get_or_init(|| async {
                broker
                    .run(Task::GatewayPeer {
                        source: self.socket.port(),
                        destination: port,
                    })
                    .await
                    .is_ok_and(|v| v == true)
            })
            .await
        {
            ip
        } else {
            peer
        }
    }
}

pub fn gateway_peer(source: u16, destination: u16) -> bool {
    use std::{
        fs,
        io::{BufRead, BufReader},
        os::unix::fs::{FileTypeExt, MetadataExt},
    };
    let caddy = fs::symlink_metadata("/run/arivo-caddy/admin.sock")
        .ok()
        .filter(|m| m.file_type().is_socket() && crate::routes::owned_unit());
    let traefik = fs::symlink_metadata("/run/arivo-traefik")
        .ok()
        .filter(|m| m.is_dir() && crate::traefik::owned_unit());
    let Some(meta) = caddy.or(traefik).filter(|m| m.uid() != 0) else {
        return false;
    };
    let Ok(file) = fs::File::open("/proc/net/tcp") else {
        return false;
    };
    // Caddy upstreams for @panel always use IPv4 loopback, even for an
    // external IPv6 client. Compare both endpoints, state and DynamicUser UID.
    let endpoint = |port| {
        format!(
            "{:08X}:{port:04X}",
            u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets())
        )
    };
    let (from, to) = (endpoint(source), endpoint(destination));
    let uid = meta.uid().to_string();
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .any(|line| {
            let mut columns = line.split_ascii_whitespace();
            columns.nth(1) == Some(&from)
                && columns.next() == Some(&to)
                && columns.next() == Some("01")
                && columns.nth(3) == Some(&uid)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn internal_listener_uses_its_tcp_peer_even_with_a_forged_forwarded_header()
    -> anyhow::Result<()> {
        use axum::{Router, extract::ConnectInfo, routing::get};
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let app = Router::new().route(
            "/",
            get(
                move |ConnectInfo(conn): ConnectInfo<Connection>, headers: HeaderMap| async move {
                    let ip = conn
                        .client_ip(&headers, "panel.test", address.port(), &Client::default())
                        .await;
                    format!("{} {}", conn.socket, ip)
                },
            ),
        );
        let service = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<Connection>(),
            )
            .await
        });
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()?
            .get(format!("http://{address}/"))
            .header("X-Forwarded-Host", "panel.test")
            .header("X-Forwarded-Proto", "https")
            .header("X-Forwarded-For", "192.0.2.90")
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        service.abort();
        let (peer, ip) = response.split_once(' ').unwrap();
        let peer: SocketAddr = peer.parse()?;
        assert_eq!(peer.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(peer.port(), 0);
        assert_eq!(ip, "127.0.0.1");
        Ok(())
    }

    #[tokio::test]
    async fn audit_uses_only_the_current_client_of_a_verified_gateway_connection() {
        let host = "panel.example.org";
        let peer = Connection::connect_info("127.0.0.1:53211".parse::<SocketAddr>().unwrap());
        let client = Client(Some("/missing".into()));
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", "https".parse().unwrap());
        headers.insert("x-forwarded-host", host.parse().unwrap());
        headers.insert("x-forwarded-for", "203.0.113.17".parse().unwrap());
        assert_eq!(
            peer.client_ip(&headers, host, 8733, &client).await,
            Ipv4Addr::LOCALHOST
        );
        let proxy = Connection::connect_info(peer.socket);
        proxy.proxy.set(true).unwrap();
        assert_eq!(
            proxy
                .client_ip(&headers, host, 8733, &client)
                .await
                .to_string(),
            "203.0.113.17"
        );
        headers.insert("x-forwarded-for", "2001:db8::1".parse().unwrap());
        assert_eq!(
            proxy
                .client_ip(&headers, host, 8733, &client)
                .await
                .to_string(),
            "2001:db8::1"
        );
        assert_eq!(
            proxy
                .client_ip(&headers, "other.example.org", 8733, &client)
                .await,
            Ipv4Addr::LOCALHOST
        );
        headers.append("x-forwarded-for", "192.0.2.3".parse().unwrap());
        assert!(forwarded(&headers, host).is_none());
        for v in [
            "192.0.2.3, 10.1.1.1",
            "none",
            "127.0.0.1:80",
            "::",
            "224.0.0.1",
        ] {
            headers.insert("x-forwarded-for", v.parse().unwrap());
            assert!(forwarded(&headers, host).is_none());
        }
        assert!(!gateway_peer(0, 0));
    }
}
