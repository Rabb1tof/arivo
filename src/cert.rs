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

pub async fn renew(home: &Path, ip: IpAddr) -> Result<()> {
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
    let path = dir.join("account.json");
    let account = if path.exists() {
        Account::builder()?
            .from_credentials(serde_json::from_slice(&fs::read(path)?)?)
            .await?
    } else {
        let (account, creds) = Account::builder()?
            .create(
                &NewAccount {
                    contact: &[],
                    terms_of_service_agreed: true,
                    only_return_existing: false,
                },
                LetsEncrypt::Production.url().to_string(),
                None,
            )
            .await?;
        write_atomic(&path, serde_json::to_vec(&creds)?, 0o600)?;
        account
    };
    let bind = if ip.is_ipv4() { "0.0.0.0" } else { "::" };
    let (listener, challenge) = match TcpListener::bind((bind, 80)).await {
        Ok(l) => (l, ChallengeType::Http01),
        Err(_) => (
            TcpListener::bind((bind, 443))
                .await
                .context("Порты 80 и 443 заняты")?,
            ChallengeType::TlsAlpn01,
        ),
    };
    let ids = [Identifier::Ip(ip)];
    let mut order = account
        .new_order(&NewOrder::new(&ids).profile("shortlived"))
        .await?;
    let mut server = None;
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
                    let handle = if tls {
                        let mut params = rcgen::CertificateParams::new(vec![ip.to_string()])?;
                        params
                            .custom_extensions
                            .push(rcgen::CustomExtension::new_acme_identifier(
                                key.digest().as_ref(),
                            ));
                        let key = rcgen::KeyPair::generate()?;
                        let cert = params.self_signed(&key)?;
                        let provider = axum_server::tls_rustls::RustlsConfig::from_pem(
                            cert.pem().into_bytes(),
                            key.serialize_pem().into_bytes(),
                        )
                        .await?;
                        let mut config = provider.get_inner().as_ref().clone();
                        config.alpn_protocols = vec![b"acme-tls/1".to_vec()];
                        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
                        tokio::spawn(async move {
                            while let Ok((sock, _)) = listener.accept().await {
                                let _ =
                                    tokio::time::timeout(Duration::from_secs(3), tls.accept(sock))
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
                    server = Some(handle);
                    ch.set_ready().await?;
                }
                _ => bail!("ACME authorization rejected"),
            }
        }
    }
    let status = order.poll_ready(&RetryPolicy::default()).await?;
    if let Some(handle) = server {
        handle.abort()
    }
    ensure!(status == OrderStatus::Ready, "ACME verification failed");
    let private = order.finalize().await?;
    let chain = order.poll_certificate(&RetryPolicy::default()).await?;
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
