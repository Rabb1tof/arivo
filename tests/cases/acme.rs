use super::*;
use rustls::server::ResolvesServerCert;
use std::os::unix::fs::PermissionsExt;

// Pebble may accept a previous authorization, avoiding a live ALPN exchange.
// Always feed real rustls ClientHellos to the same certificate selector.
#[tokio::test]
async fn challenge_certificate_is_only_served_for_exclusive_acme_alpn() -> Result<()> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let server = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert.cert.pem().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await?
    .get_inner();
    let provider = server.crypto_provider();
    let der = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    let key = provider.key_provider.load_private_key(der.into())?;
    let pair = Arc::new(rustls::sign::CertifiedKey::new(
        vec![cert.cert.der().clone()],
        key,
    ));
    let resolver = ChallengeCert(pair.clone());
    for (protocols, expected) in [
        (vec![], false),
        (vec!["http/1.1"], false),
        (vec!["acme-tls/1", "h2"], false),
        (vec!["h2", "acme-tls/1"], false),
        (vec!["acme-tls/1"], true),
    ] {
        let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        config.alpn_protocols = protocols
            .iter()
            .map(|name| name.as_bytes().to_vec())
            .collect();
        let mut client = rustls::ClientConnection::new(Arc::new(config), "localhost".try_into()?)?;
        let mut wire = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut wire)?;
        }
        let mut server = rustls::server::Acceptor::default();
        server.read_tls(&mut wire.as_slice())?;
        let received = server
            .accept()
            .map_err(|(err, _)| err)?
            .context("Missing ClientHello")?;
        let selected = resolver.resolve(received.client_hello());
        assert_eq!(
            selected.as_ref().is_some_and(|p| Arc::ptr_eq(p, &pair)),
            expected,
            "{protocols:?}"
        );
    }
    Ok(())
}

fn local(ca: &Path) -> Authority<'_> {
    Authority {
        directory: "https://127.0.0.1:17401/dir",
        ca: Some(ca),
        http: 17403,
        tls: 17404,
        webroot: None,
    }
}
fn earlier(path: &Path) -> Result<()> {
    fs::File::open(path)?
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3 * 86400))?;
    Ok(())
}
#[tokio::test]
async fn private_addresses_skip_public_renewal_before_account_creation() -> Result<()> {
    let home = tempfile::tempdir()?;
    assert!(
        renew_import(
            home.path(),
            "site.test",
            home.path(),
            80,
            "https://127.0.0.1:1",
            None
        )
        .await
        .is_err()
    );
    for address in ["127.0.0.1", "10.1.1.1", "192.0.2.1", "::1", "fc00::3"] {
        let err = renew(home.path(), address.parse()?).await.unwrap_err();
        assert!(err.to_string().contains("public IP"));
        for (tag, expected) in [("ru", "публичный IP"), ("de", "öffentliche IP")] {
            let text = crate::language::resolve("panel", tag)
                .scope(async { err.to_string() })
                .await;
            assert!(text.contains(expected));
        }
    }
    assert_eq!(fs::read_dir(home.path())?.count(), 0);
    Ok(())
}
#[tokio::test]
async fn recent_valid_key_pair_is_reused_offline() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path().join("tls");
    fs::create_dir(&dir)?;
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
    fs::write(dir.join("cert.pem"), cert.cert.pem())?;
    fs::write(dir.join("key.pem"), cert.signing_key.serialize_pem())?;
    fs::write(dir.join("ip"), "127.0.0.1")?;
    request(
        d.path(),
        "127.0.0.1".parse()?,
        local(Path::new("/no-such-ca")),
    )
    .await?;
    assert!(!dir.join("account.json").exists());
    Ok(())
}

#[tokio::test]
#[ignore = "run with tests/acme.sh"]
async fn pebble_http_then_alpn_renewal_and_conflict() -> Result<()> {
    let d = tempfile::tempdir()?;
    let ca = std::env::var("ARIVO_TEST_CA")?;
    let opts = || local(Path::new(&ca));
    let ip = "127.0.0.1".parse()?;
    request(d.path(), ip, opts())
        .await
        .context("HTTP-01 issuance")?;
    let dir = d.path().join("tls");
    let file = dir.join("cert.pem");
    let one = fs::read(&file)?;
    let account = fs::read(dir.join("account.json"))?;
    assert_eq!(
        fs::metadata(dir.join("key.pem"))?.permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read_to_string(dir.join("ip"))?, "127.0.0.1");
    earlier(&file)?;
    let http = TcpListener::bind("127.0.0.1:17403").await?;
    request(d.path(), ip, opts())
        .await
        .context("TLS-ALPN-01 renewal")?;
    assert_eq!(fs::read(dir.join("account.json"))?, account);
    let next = fs::read(&file)?;
    assert_ne!(one, next);
    earlier(&file)?;
    let tls = TcpListener::bind("127.0.0.1:17404").await?;
    assert!(request(d.path(), ip, opts()).await.is_err());
    assert_eq!(fs::read(&file)?, next);
    let www = d.path().join("tokens");
    fs::create_dir(&www)?;
    let root = www.clone();
    let router = axum::Router::new().route(
        "/.well-known/acme-challenge/{name}",
        axum::routing::get(
            move |axum::extract::Path(name): axum::extract::Path<String>| async move {
                fs::read_to_string(root.join(name)).unwrap_or_default()
            },
        ),
    );
    let web = tokio::spawn(async move {
        let _ = axum::serve(http, router).await;
    });
    request(
        d.path(),
        ip,
        Authority {
            webroot: Some(&www),
            ..opts()
        },
    )
    .await?;
    assert_ne!(fs::read(file)?, next);
    assert_eq!(fs::read_dir(www)?.count(), 0);
    web.abort();
    drop(tls);
    Ok(())
}
