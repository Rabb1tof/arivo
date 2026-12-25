//! Short-lived IP certificates. Runs on installation and in a systemd timer.
//! No permanent ACME task, and no credentials in process arguments.
use crate::util::write_atomic;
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
    fs::read_to_string("/etc/arivo-caddy/Caddyfile")
        .ok()
        .filter(|s| s.contains("/run/arivo-challenges"))
        .map(|_| Path::new("/run/arivo-challenges"))
}

pub async fn renew(home: &Path, ip: IpAddr) -> Result<()> {
    ensure!(
        crate::install::candidate(ip),
        "Для выпуска сертификата нужен публичный IP"
    );
    // When Caddy serves project domains, its explicit HTTP challenge handler
    // can answer for the panel IP without taking those sites offline.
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
    let bind = if ip.is_ipv4() { "0.0.0.0" } else { "::" };
    let (listener, challenge) = match TcpListener::bind((bind, service.http)).await {
        Ok(l) => (Some(l), ChallengeType::Http01),
        Err(_) => match TcpListener::bind((bind, service.tls)).await {
            Ok(l) => (Some(l), ChallengeType::TlsAlpn01),
            Err(_) if service.webroot.is_some() => (None, ChallengeType::Http01),
            Err(_) => bail!("Порты 80 и 443 заняты"),
        },
    };
    let port = if challenge == ChallengeType::Http01 {
        service.http
    } else {
        service.tls
    };
    let ids = [Identifier::Ip(ip)];
    let mut order = account
        .new_order(&NewOrder::new(&ids).profile("shortlived"))
        .await?;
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
                        .context("IP challenge unavailable")?;
                    let key = ch.key_authorization();
                    if let Some(listener) = listener {
                        let handle = if tls {
                            let mut params = rcgen::CertificateParams::new(vec![ip.to_string()])?;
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
    let status = order.poll_ready(&RetryPolicy::new().backoff(1.5).timeout(Duration::from_secs(75))).await
        .with_context(||format!("Проверка IP {ip} не завершена. Проверьте входящий TCP {port} на сервере и у провайдера"))?;
    drop(server);
    ensure!(status == OrderStatus::Ready, "ACME verification failed");
    let private = order.finalize().await?;
    let chain = order
        .poll_certificate(&RetryPolicy::new().timeout(Duration::from_secs(45)))
        .await
        .context("Центр сертификации не вернул готовый сертификат")?;
    axum_server::tls_rustls::RustlsConfig::from_pem(
        chain.as_bytes().to_vec(),
        private.as_bytes().to_vec(),
    )
    .await?;
    write_atomic(&key, private, 0o600)?;
    write_atomic(&cert, chain, 0o600)?;
    write_atomic(&dir.join("ip"), ip.to_string(), 0o600)?;
    Ok(())
}
#[cfg(test)]
#[path = "../tests/cases/acme.rs"]
mod scenarios;
