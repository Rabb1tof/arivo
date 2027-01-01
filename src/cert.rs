//! Short-lived IP certificates and HTTP-01 renewal of a transferred website.
//! No permanent ACME task, and no credentials in process arguments.
use crate::util::{random_token, write_atomic};
use anyhow::{Context, Result, bail, ensure};
use instant_acme::{
    Account, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt, NewAccount, NewOrder,
    OrderStatus, RetryPolicy,
};
use std::{fs, net::IpAddr, path::Path, sync::Arc, time::Duration};
use tokio::net::TcpListener;

struct Authority<'a> {
    directory: &'a str,
    http: u16,
    tls: u16,
    ca: Option<&'a Path>,
    webroot: Option<&'a Path>,
}
// RFC 8737 requires a *critical* acmeIdentifier. It is only valid on the
// challenge listener for acme-tls/1. Ordinary HTTPS continues using WebPKI.
#[derive(Debug)]
struct ChallengeCert(Arc<rustls::sign::CertifiedKey>);
impl rustls::server::ResolvesServerCert for ChallengeCert {
    fn resolve(
        &self,
        hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        let mut protocols = hello.alpn()?;
        if protocols.next() != Some(&b"acme-tls/1"[..]) || protocols.next().is_some() {
            return None;
        }
        Some(self.0.clone())
    }
}
#[derive(Default)]
struct ChallengeGuard {
    task: Option<tokio::task::JoinHandle<()>>,
    file: Option<std::path::PathBuf>,
}
impl Drop for ChallengeGuard {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if let Some(path) = self.file.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn managed_webroot() -> Option<&'static Path> {
    // arivo-cert runs as arivo. The private config and the admin sockets
    // belong to different users. Only inspect the runtime directories here.
    let active = |dir: &str| fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    ((active("/run/arivo-traefik") && crate::traefik::owned_unit())
        || (active("/run/arivo-caddy") && crate::routes::owned_unit()))
    .then_some(Path::new("/run/arivo-challenges"))
}

// Prove that the current IP route serves our temporary file, not just a
// matching status code or an echo of the URL. Never follow a redirect.
async fn probe_webroot(dir: &Path, ip: IpAddr, port: u16) -> Result<()> {
    let host = match ip {
        IpAddr::V4(v) => v.to_string(),
        IpAddr::V6(v) => format!("[{v}]"),
    };
    probe_host(dir, &host, port).await
}

async fn probe_host(dir: &Path, host: &str, port: u16) -> Result<()> {
    let token = random_token(32);
    let answer = format!("{token}.{}", random_token(32));
    let path = dir.join(&token);
    let _guard = ChallengeGuard {
        file: Some(path.clone()),
        task: None,
    };
    write_atomic(&path, &answer, 0o644)?;
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()?
        .get(format!(
            "http://127.0.0.1:{port}/.well-known/acme-challenge/{token}"
        ))
        .header(reqwest::header::HOST, host)
        .send()
        .await?;
    ensure!(response.status() == 200, "HTTP {}", response.status());
    let mut expected = answer.as_bytes();
    while let Some(chunk) = response.chunk().await? {
        expected = expected
            .strip_prefix(chunk.as_ref())
            .ok_or(crate::language::Msg("server.gateway.http_token"))?;
    }
    ensure!(
        expected.is_empty(),
        crate::language::Msg("server.gateway.http_incomplete")
    );
    Ok(())
}

pub async fn renew(home: &Path, ip: IpAddr) -> Result<()> {
    ensure!(
        crate::install::candidate(ip),
        crate::language::Msg("server.gateway.require_public")
    );
    // Managed gateways can answer HTTP-01 for the panel IP while serving sites.
    let webroot = managed_webroot();
    request(
        home,
        ip,
        Authority {
            directory: LetsEncrypt::Production.url(),
            http: 80,
            tls: 443,
            ca: None,
            webroot,
        },
    )
    .await
}

async fn request(home: &Path, ip: IpAddr, service: Authority<'_>) -> Result<()> {
    let dir = home.join("tls");
    fs::create_dir_all(&dir)?;
    let cert = dir.join("cert.pem");
    let key = dir.join("key.pem");
    if cert.exists()
        && key.exists()
        && fs::read_to_string(dir.join("ip")).unwrap_or_default() == ip.to_string()
        && fs::metadata(&cert)?
            .modified()?
            .elapsed()
            .is_ok_and(|v| v < Duration::from_secs(2 * 86400))
        && axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key)
            .await
            .is_ok()
    {
        return Ok(());
    }
    let bind = if ip.is_ipv4() { "0.0.0.0" } else { "::" };
    let (listener, challenge) = match TcpListener::bind((bind, service.http)).await {
        Ok(l) => (Some(l), ChallengeType::Http01),
        Err(_) => match TcpListener::bind((bind, service.tls)).await {
            Ok(l) => (Some(l), ChallengeType::TlsAlpn01),
            Err(_) => {
                let www = service
                    .webroot
                    .ok_or(crate::language::Msg("server.gateway.cert_ports"))?;
                probe_webroot(www, ip, service.http)
                    .await
                    .map_err(|e| crate::language::Text {
                        key:"server.certificate.http_probe",
                        args:serde_json::json!({"ip":ip.to_string(),"port":service.http.to_string()}),
                    }.because(e))?;
                (None, ChallengeType::Http01)
            }
        },
    };
    let (chain, private) = issue(&dir, Identifier::Ip(ip), service, listener, challenge).await?;
    write_atomic(&key, private, 0o600)?;
    write_atomic(&cert, chain, 0o600)?;
    write_atomic(&dir.join("ip"), ip.to_string(), 0o600)?;
    Ok(())
}

// The old gateway's certificate continues to serve traffic throughout the
// order. This client never opens a listener or reads a gateway account.
pub(crate) async fn renew_import(
    dir: &Path,
    host: &str,
    webroot: &Path,
    port: u16,
    directory: &str,
    ca: Option<&Path>,
) -> Result<(Vec<u8>, Vec<u8>)> {
    crate::util::hostname(host)?;
    ensure!(
        !host.ends_with(".test") && host.parse::<IpAddr>().is_err(),
        crate::language::Msg("server.gateway.require_domain")
    );
    probe_host(webroot, host, port)
        .await
        .map_err(|e| crate::language::Msg("server.gateway.domain_check").because(e))?;
    let service = Authority {
        directory,
        http: port,
        tls: 443,
        ca,
        webroot: Some(webroot),
    };
    issue(
        dir,
        Identifier::Dns(host.to_owned()),
        service,
        None,
        ChallengeType::Http01,
    )
    .await
}

async fn issue(
    dir: &Path,
    subject: Identifier,
    service: Authority<'_>,
    listener: Option<TcpListener>,
    challenge: ChallengeType,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let builder = match service.ca {
        Some(p) => Account::builder_with_root(p)?,
        None => Account::builder()?,
    };
    let path = dir.join("account.json");
    let account = if path.exists() {
        builder
            .from_credentials(serde_json::from_slice(&fs::read(path)?)?)
            .await?
    } else {
        let (account, creds) = builder
            .create(
                &NewAccount {
                    contact: &[],
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                service.directory.to_string(),
                None,
            )
            .await?;
        write_atomic(&path, serde_json::to_vec(&creds)?, 0o600)?;
        account
    };
    let port = if challenge == ChallengeType::Http01 {
        service.http
    } else {
        service.tls
    };
    let name = match &subject {
        Identifier::Ip(ip) => ip.to_string(),
        Identifier::Dns(host) => host.clone(),
        _ => bail!(crate::language::Msg("server.gateway.cert_type")),
    };
    let ids = [subject];
    let request = NewOrder::new(&ids);
    let request = if matches!(&ids[0], Identifier::Ip(_)) {
        request.profile("shortlived")
    } else {
        request
    };
    let mut order = account.new_order(&request).await?;
    let mut server = ChallengeGuard::default();
    {
        let mut auths = order.authorizations();
        if let Some(result) = auths.next().await {
            let mut auth = result?;
            match auth.status {
                AuthorizationStatus::Valid => (),
                AuthorizationStatus::Pending => {
                    let tls = challenge == ChallengeType::TlsAlpn01;
                    let mut ch = auth
                        .challenge(challenge)
                        .ok_or(crate::language::Msg("server.gateway.ca_unavailable"))?;
                    let key = ch.key_authorization();
                    if let Some(listener) = listener {
                        let handle = if tls {
                            let mut params = rcgen::CertificateParams::new(vec![name.clone()])?;
                            params.custom_extensions.push(
                                rcgen::CustomExtension::new_acme_identifier(key.digest().as_ref()),
                            );
                            let key = rcgen::KeyPair::generate()?;
                            let cert = params.self_signed(&key)?;
                            let provider = rustls::crypto::CryptoProvider::get_default()
                                .cloned()
                                .context("TLS provider unavailable")?;
                            let der =
                                rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
                            let signer = provider.key_provider.load_private_key(der.into())?;
                            let pair =
                                rustls::sign::CertifiedKey::new(vec![cert.der().clone()], signer);
                            let mut config = rustls::ServerConfig::builder_with_provider(provider)
                                .with_safe_default_protocol_versions()?
                                .with_no_client_auth()
                                .with_cert_resolver(Arc::new(ChallengeCert(Arc::new(pair))));
                            config.alpn_protocols = vec![b"acme-tls/1".to_vec()];
                            let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
                            tokio::spawn(async move {
                                while let Ok((sock, _)) = listener.accept().await {
                                    let _ = tokio::time::timeout(
                                        Duration::from_secs(3),
                                        tls.accept(sock),
                                    )
                                    .await;
                                }
                            })
                        } else {
                            let token = format!("/.well-known/acme-challenge/{}", ch.token);
                            let answer = key.as_str().to_string();
                            let router = axum::Router::new()
                                .route(&token, axum::routing::get(move || async move { answer }));
                            tokio::spawn(async move {
                                let _ = axum::serve(listener, router).await;
                            })
                        };
                        server.task = Some(handle);
                    } else {
                        ensure!(
                            !ch.token.is_empty()
                                && ch
                                    .token
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                            "Invalid ACME challenge name"
                        );
                        let path = service.webroot.context("ACME webroot")?.join(&ch.token);
                        write_atomic(&path, key.as_str(), 0o644)?;
                        server.file = Some(path);
                    }
                    ch.set_ready().await?;
                }
                _ => bail!("ACME authorization rejected"),
            }
        }
    }
    let status = order
        .poll_ready(
            &RetryPolicy::new()
                .backoff(1.5)
                .timeout(Duration::from_secs(75)),
        )
        .await
        .map_err(|e| {
            crate::language::Text {
                key: "server.certificate.verify_address",
                args: serde_json::json!({"name":name,"port":port.to_string()}),
            }
            .because(e)
        })?;
    drop(server);
    ensure!(status == OrderStatus::Ready, "ACME verification failed");
    let private = order.finalize().await?;
    let chain = order
        .poll_certificate(&RetryPolicy::new().timeout(Duration::from_secs(45)))
        .await
        .map_err(|e| crate::language::Msg("server.gateway.ca_missing").because(e))?;
    axum_server::tls_rustls::RustlsConfig::from_pem(
        chain.as_bytes().to_vec(),
        private.as_bytes().to_vec(),
    )
    .await?;
    Ok((chain.into_bytes(), private.into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::get,
    };

    #[tokio::test]
    async fn webroot_requires_exact_file_and_ip_host_then_removes_probe() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_path_buf();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let app = Router::new().route(
            "/.well-known/acme-challenge/{name}",
            get(
                move |axum::extract::Path(name): axum::extract::Path<String>,
                      headers: HeaderMap| {
                    let path = root.join(&name);
                    async move {
                        let answer = fs::read_to_string(path).unwrap();
                        assert!(answer.starts_with(&format!("{name}.")));
                        assert!(
                            !headers.contains_key("authorization")
                                && !headers.contains_key("cookie")
                        );
                        match headers["host"].to_str().unwrap() {
                            "192.0.2.1" | "[2001:db8::1]" => answer.into_response(),
                            "192.0.2.2" => {
                                (StatusCode::TEMPORARY_REDIRECT, [("location", "/elsewhere")])
                                    .into_response()
                            }
                            "192.0.2.3" => name.into_response(),
                            "192.0.2.4" => format!("{answer}extra").into_response(),
                            _ => StatusCode::NOT_FOUND.into_response(),
                        }
                    }
                },
            ),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        for ip in ["192.0.2.1", "2001:db8::1"] {
            probe_webroot(dir.path(), ip.parse()?, port).await?;
            assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        }
        for ip in ["192.0.2.2", "192.0.2.3", "192.0.2.4", "192.0.2.5"] {
            let err = probe_webroot(dir.path(), ip.parse()?, port)
                .await
                .unwrap_err();
            if ip == "192.0.2.2" {
                assert!(err.to_string().contains("307"));
            }
            assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        }
        // The local proxy failed the challenge. A domain or CA lookup
        // must never run and no temporary path may enter the public reply.
        let error = renew_import(
            dir.path(),
            "site.example.invalid",
            dir.path(),
            port,
            "https://127.0.0.1:1/directory",
            None,
        )
        .await
        .unwrap_err();
        let reply = crate::problem::executor_reply(&error);
        assert_eq!(reply["presentation"]["key"], "server.gateway.domain_check");
        assert!(!reply.to_string().contains(dir.path().to_str().unwrap()));
        assert!(fs::read_dir(dir.path())?.next().is_none());
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn occupied_ports_with_stale_route_fail_before_opening_an_acme_account() -> Result<()> {
        let home = tempfile::tempdir()?;
        let www = tempfile::tempdir()?;
        let http = TcpListener::bind("127.0.0.1:0").await?;
        let tls = TcpListener::bind("127.0.0.1:0").await?;
        let service = Authority {
            directory: "https://127.0.0.1:1/dir",
            http: http.local_addr()?.port(),
            tls: tls.local_addr()?.port(),
            ca: Some(Path::new("/no-such-ca")),
            webroot: Some(www.path()),
        };
        let port = service.http.to_string();
        let server = tokio::spawn(async move {
            axum::serve(http, Router::new().fallback(|| async { "other service" })).await
        });
        let err = request(home.path(), "192.0.2.1".parse()?, service)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("HTTP-01"));
        let public = crate::problem::executor_reply(&err);
        assert_eq!(
            public["presentation"]["key"],
            "server.certificate.http_probe"
        );
        assert_eq!(
            public["presentation"]["args"],
            serde_json::json!({"ip":"192.0.2.1","port":port})
        );
        assert!(!public.to_string().contains("other service"));
        let shown = crate::problem::presentation(&err).unwrap();
        for (tag, marker) in [("en", "proxy"), ("de", "Proxy"), ("ru", "Прокси")] {
            let text = shown.render(crate::language::resolve("cli", tag));
            assert!(
                text.contains(marker) && text.contains("192.0.2.1") && text.contains(&port),
                "{text}"
            );
        }
        assert!(!home.path().join("tls/account.json").exists());
        assert_eq!(fs::read_dir(www.path())?.count(), 0);
        server.abort();
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/cases/acme.rs"]
mod scenarios;
