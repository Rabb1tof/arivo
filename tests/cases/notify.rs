use super::*;
use std::io;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

async fn expect<R: tokio::io::AsyncRead + Unpin>(
    s: &mut BufReader<R>,
    cmd: &str,
) -> io::Result<()> {
    let mut line = String::new();
    s.read_line(&mut line).await?;
    if !line.starts_with(cmd) {
        return Err(io::Error::other(format!("Expected {cmd}")));
    }
    Ok(())
}
async fn smtp(secure_start: bool) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert.cert.pem().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await?;
    let connection = TlsAcceptor::from(tls.get_inner());
    let fixture = tokio::spawn(async move {
        let (mut socket, peer) = listener.accept().await?;
        assert!(peer.ip().is_loopback());
        if !secure_start {
            let mut plain = BufReader::new(socket);
            plain.write_all(b"220 localhost\r\n").await?;
            expect(&mut plain, "EHLO ").await?;
            plain
                .write_all(b"250-localhost\r\n250 STARTTLS\r\n")
                .await?;
            expect(&mut plain, "STARTTLS").await?;
            plain.write_all(b"220 Continue\r\n").await?;
            socket = plain.into_inner();
        }
        let mut io = BufReader::new(connection.accept(socket).await?);
        if secure_start {
            io.write_all(b"220 localhost\r\n").await?;
        }
        expect(&mut io, "EHLO ").await?;
        io.write_all(b"250-localhost\r\n250 AUTH PLAIN\r\n").await?;
        expect(&mut io, "AUTH PLAIN").await?;
        io.write_all(b"235 2.7.0 Authenticated\r\n").await?;
        expect(&mut io, "MAIL FROM:<arivo@example.invalid>").await?;
        io.write_all(b"250 OK\r\n").await?;
        expect(&mut io, "RCPT TO:<owner@example.invalid>").await?;
        io.write_all(b"250 OK\r\n").await?;
        expect(&mut io, "DATA").await?;
        io.write_all(b"354 Data\r\n").await?;
        let mut body = String::new();
        loop {
            let mut line = String::new();
            if io.read_line(&mut line).await? == 0 {
                bail!("Truncated message")
            }
            if line == ".\r\n" {
                break;
            }
            body.push_str(&line);
            ensure!(body.len() < 8192);
        }
        io.write_all(b"250 Delivered\r\n").await?;
        let mut end = String::new();
        if io.read_line(&mut end).await.is_ok() && end.starts_with("QUIT") {
            let _ = io.write_all(b"221 Bye\r\n").await;
        }
        Ok::<String, anyhow::Error>(body)
    });
    let notify = Notifications {
        test_smtp: Some((port, cert.cert.pem())),
        ..Default::default()
    };
    let c = Channel {
        enabled: true,
        port: if secure_start { 465 } else { 587 },
        address: "owner@example.invalid".into(),
        from: "arivo@example.invalid".into(),
        server: "localhost".into(),
        user: "arivo".into(),
        secret: crate::util::random_token(18),
    };
    tokio::time::timeout(
        Duration::from_secs(8),
        notify.deliver("mail", &c, "fixture notification"),
    )
    .await??;
    let message = tokio::time::timeout(Duration::from_secs(4), fixture).await???;
    assert!(message.contains("fixture notification"));
    assert!(!message.contains(&c.secret));
    Ok(())
}
#[tokio::test]
async fn smtp_direct_tls_validates_certificate_and_delivers() -> Result<()> {
    smtp(true).await
}
#[tokio::test]
async fn smtp_starttls_upgrades_before_authentication() -> Result<()> {
    smtp(false).await
}

#[tokio::test]
async fn summary_schedule_runs_once_per_server_across_restarts() -> Result<()> {
    let d = tempfile::tempdir()?;
    let file = d.path().join("schedule.db");
    let r = Rules {
        daily: true,
        hour: 3,
        minute: 15,
        ..Default::default()
    };
    let mut s = Snapshot {
        ts: 900,
        ..Default::default()
    };
    s.host.name = "lab".into();
    let mut limits = Default::default();
    let db = Store::open(&file)?;
    assert!(
        evaluate_node(&db, &r, &mut limits, "local", &s, 899)
            .await?
            .is_empty()
    );
    let messages = evaluate_node(&db, &r, &mut limits, "local", &s, 900).await?;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].0, "summary");
    assert!(messages[0].1.contains("lab"));
    drop(db);
    let db = Store::open(&file)?;
    assert!(
        evaluate_node(&db, &r, &mut limits, "local", &s, 937)
            .await?
            .is_empty()
    );
    assert_eq!(
        evaluate_node(&db, &r, &mut limits, "remote", &s, 937)
            .await?
            .len(),
        1
    );
    Ok(())
}
#[tokio::test]
async fn failed_delivery_can_be_retried_only_on_its_channel() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("d"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let n = Notifications::default();
    n.call(&node,"channel-set",json!({"channel":"webhook","config":{"enabled":true,"secret":"https://notify.invalid/fixture"}})).await?;
    queue(&db, "webhook", "local", "test".into()).await?;
    let id = db
        .run(|c| {
            c.execute("UPDATE deliveries SET state='failed',tries=3", [])?;
            Ok(c.query_row("SELECT id FROM deliveries", [], |r| r.get::<_, i64>(0))?)
        })
        .await?;
    assert!(
        n.call(
            &node,
            "retry-delivery",
            json!({"id":id,"channel":"discord"})
        )
        .await
        .is_err()
    );
    n.call(
        &node,
        "retry-delivery",
        json!({"id":id,"channel":"webhook"}),
    )
    .await?;
    let list = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(list[0]["state"], "waiting");
    assert_eq!(list[0]["tries"], 0);
    assert!(
        n.call(
            &node,
            "retry-delivery",
            json!({"id":id,"channel":"webhook"})
        )
        .await
        .is_err()
    );
    n.call(
        &node,
        "channel-set",
        json!({"channel":"webhook","config":{"enabled":false}}),
    )
    .await?;
    assert_eq!(
        n.call(&node, "deliveries", json!({})).await?[0]["state"],
        "cancelled"
    );
    Ok(())
}
