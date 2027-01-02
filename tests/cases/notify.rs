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
async fn smtp_receiver(
    secure_start: bool,
    accepted: bool,
) -> Result<((u16, String), tokio::task::JoinHandle<Result<String>>)> {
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
        io.write_all(if accepted {
            b"250 Delivered\r\n"
        } else {
            b"550 Not accepted\r\n"
        })
        .await?;
        let mut end = String::new();
        if io.read_line(&mut end).await.is_ok() && end.starts_with("QUIT") {
            let _ = io.write_all(b"221 Bye\r\n").await;
        }
        Ok::<String, anyhow::Error>(body)
    });
    Ok(((port, cert.cert.pem()), fixture))
}

// Route the real consumer through disposable transports, including a TLS
// handshake and a negative SMTP acknowledgment on the first attempt.
impl Notifications {
    pub(crate) async fn local_http_delivery(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        channel: &'static str,
        base: &str,
    ) -> Result<()> {
        let mut consumer = self.clone();
        consumer.test_origin = Some(base.to_owned());
        assert!(consumer.drain(node, fleet, channel).await?);
        Ok(())
    }

    pub(crate) async fn local_email_delivery(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        letter: &Value,
        accepted: bool,
    ) -> Result<()> {
        let (endpoint, fixture) = smtp_receiver(true, accepted).await?;
        let mut consumer = self.clone();
        consumer.test_smtp = Some(endpoint);
        assert!(consumer.drain(node, fleet, "mail").await?);
        let body = tokio::time::timeout(Duration::from_secs(5), fixture).await???;
        let msg = letter["message"].as_str().unwrap();
        let tag = letter["language"].as_str().unwrap();
        let identity = format!("<arivo-{}-{}@arivo.invalid>", letter["ts"], letter["id"]);
        assert!(body.contains(&identity));
        assert!(body.contains("multipart/alternative"));
        // Compare MIME encoded parts, allowing the multipart boundary and
        // transport date to change between attempts.
        use lettre::message::SinglePart;
        for part in [
            SinglePart::plain(msg.to_string()),
            SinglePart::html(mail_body(msg, tag)),
        ] {
            let encoded = String::from_utf8(part.formatted())?;
            assert!(body.contains(encoded.trim_end()));
        }
        Ok(())
    }
}

async fn smtp(secure_start: bool, accepted: bool) -> Result<()> {
    let (endpoint, fixture) = smtp_receiver(secure_start, accepted).await?;
    let notify = Notifications {
        test_smtp: Some(endpoint),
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
        ..Default::default()
    };
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        notify.deliver(
            "mail",
            &c,
            "fixture notification",
            (now(), 123),
            &locales::Wording::for_tag("mail", "en"),
            None,
        ),
    )
    .await?;
    assert_eq!(result.is_ok(), accepted);
    let message = tokio::time::timeout(Duration::from_secs(4), fixture).await???;
    assert!(
        message.contains("multipart/alternative")
            && message.contains("text/plain")
            && message.contains("text/html")
    );
    assert!(message.contains("<arivo-") && message.contains("-123@arivo.invalid>"));
    assert!(message.contains("fixture notification"));
    assert!(!message.contains(&c.secret));
    Ok(())
}
#[tokio::test]
async fn smtp_direct_tls_validates_certificate_and_delivers() -> Result<()> {
    smtp(true, true).await
}
#[tokio::test]
async fn smtp_starttls_upgrades_before_authentication() -> Result<()> {
    smtp(false, true).await
}

#[test]
fn retry_after_http_dates_and_moscow_day_boundary() -> Result<()> {
    let date = time::OffsetDateTime::parse(
        "Sun, 06 Nov 1994 08:49:37 GMT",
        &time::format_description::well_known::Rfc2822,
    )?;
    assert_eq!(date.unix_timestamp(), 784111777);
    for (tag, expected, unknown) in [
        ("ru", "02.01 · 00:00 МСК", "Время неизвестно"),
        ("en", "01/02 · 00:00 MSK", "Time unknown"),
        ("de", "02.01. · 00:00 MSK", "Uhrzeit unbekannt"),
    ] {
        let language = crate::language::resolve("telegram", tag);
        assert_eq!(clock_label(21 * 3600).render(language), expected);
        assert_eq!(clock_label(i64::MAX).render(language), unknown);
    }
    Ok(())
}
#[tokio::test]
async fn summary_schedule_runs_once_per_server_across_restarts() -> Result<()> {
    let d = tempfile::tempdir()?;
    let file = d.path().join("schedule.db");
    let r = Rules {
        daily: true,
        routes: [("summary".to_owned(), vec!["mail".to_owned()])].into(),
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
    db.save(
        "channels",
        &json!({"rules":{},"channels":{"mail":{"enabled":true}}}),
    )
    .await?;
    evaluate_node(&db, &r, &mut limits, "local", &s.host.name, &s, 899).await?;
    let count = |db: Store| async move {
        db.run(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM deliveries WHERE message LIKE '%lab%'",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
    };
    assert_eq!(count(db.clone()).await?, 0);
    evaluate_node(&db, &r, &mut limits, "local", &s.host.name, &s, 900).await?;
    assert_eq!(count(db.clone()).await?, 1);
    drop(db);
    let db = Store::open(&file)?;
    evaluate_node(&db, &r, &mut limits, "local", &s.host.name, &s, 937).await?;
    assert_eq!(count(db.clone()).await?, 1);
    evaluate_node(&db, &r, &mut limits, "remote", &s.host.name, &s, 937).await?;
    assert_eq!(count(db).await?, 2);
    Ok(())
}
#[tokio::test]
async fn durable_load_and_single_backup_failure_wait_for_the_congested_recipient() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("alarms");
    let db = Store::open(&path)?;
    let rules = Rules {
        minutes: 1,
        routes: ["urgent", "load"]
            .into_iter()
            .map(|topic| (topic.into(), vec!["webhook".to_owned(), "mail".to_owned()]))
            .collect(),
        ..Default::default()
    };
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":rules}}),
    )
    .await?;
    db.run(|c| {
        for _ in 0..64 {
            enqueue(c, "webhook", "local", "old", false)?;
        }
        Ok(())
    })
    .await?;
    let mut limits = Default::default();
    let mut snapshot = Snapshot::default();
    for at in [0, 30, 60, 90, 120] {
        snapshot.ts = at;
        snapshot.usage.cpu = Some(if at == 120 { 15.0 } else { 97.0 });
        if at == 120 {
            limits = Default::default();
        } // Recreate the monitor before recovery.
        evaluate_node(&db, &rules, &mut limits, "local", "box", &snapshot, at).await?;
        if at == 90 {
            for _ in 0..2 {
                Notifications::default()
                    .scheduled(
                        &db,
                        "local",
                        "urgent",
                        "backup-failed:1".into(),
                        json!(at),
                        "Backup failure".to_owned(),
                    )
                    .await?;
            }
        }
    }
    drop(db);
    let db = Store::open(&path)?;
    db.run(|c|{
        assert_eq!(c.query_row("SELECT count(*) FROM deliveries WHERE state='waiting' AND channel='webhook'",[],|r|r.get::<_,u32>(0))?,64);
        c.execute("UPDATE deliveries SET state='sent' WHERE message='old'",[])?;
        for channel in ["webhook","mail"] {
            for expected in ["Threshold exceeded","Backup failure","Load back to normal"] {
                incidents::promote(c,channel)?;
                let (id, message) = c.query_row("SELECT id,message FROM deliveries WHERE channel=?1 AND state='waiting' ORDER BY id LIMIT 1",[channel],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?;
                assert!(message.starts_with(expected),"{channel} got {message}");
                c.execute("UPDATE deliveries SET state='sent' WHERE id=?1",[id])?;
            }
        }
        assert_eq!(c.query_row("SELECT count(*) FROM deliveries WHERE message!='old'",[],|r|r.get::<_,u32>(0))?,6);
        Ok(())
    }).await
}

#[tokio::test]
async fn revoking_a_server_retires_its_daily_summary_and_rejects_late_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("panel"))?;
    let fleet = crate::fleet::Fleet::new(db.clone());
    let node = Node::new(db.clone(), dir.path().into(), None);
    let notify = Notifications::default();
    let rules = Rules {
        daily: true,
        routes: [("summary".to_owned(), vec!["webhook".to_owned()])].into(),
        ..Default::default()
    };
    let old = uuid::Uuid::new_v4().simple().to_string();
    let new = uuid::Uuid::new_v4().simple().to_string();
    let device = |id: &str| json!({"id":id,"name":"same","fingerprint":"f","control":true,"updates":false,"created":now()});
    db.save(&format!("device:{old}"), &device(&old)).await?;
    db.save(
        "channels",
        &json!({"channels":{"webhook":{"enabled":true}},"rules":{"local":rules,old.clone():rules}}),
    )
    .await?;
    assert_eq!(notify.daily_schedules(&db).await?.len(), 2);
    fleet.manage("revoke", json!({"id":old})).await?;
    db.save(&format!("device:{new}"), &device(&new)).await?;
    let active = notify.daily_schedules(&db).await?;
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["targets"], json!(["local"]));
    let cfg = db.load::<Config>("channels").await?.unwrap();
    assert!(!cfg.rules.get(&old).is_some_and(|r| r.daily));
    assert!(!cfg.rules.contains_key(&new));
    assert!(
        notify
            .call(&node, "rules-set", json!({"node":old,"rules":rules}))
            .await
            .is_err()
    );
    db.save(
        "channels",
        &json!({"channels":{"webhook":{"enabled":true}},"rules":{"local":rules,old:rules}}),
    )
    .await?;
    assert_eq!(notify.daily_schedules(&db).await?.len(), 1);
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

#[tokio::test]
async fn every_telegram_command_reads_its_own_source_without_revealing_the_environment()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let mut snap = Snapshot {
        ts: now(),
        ..Default::default()
    };
    snap.host.name = "lab-server".into();
    snap.host.interface = "ens3".into();
    snap.usage.cpu = Some(7.5);
    for n in 1u64..=6 {
        snap.services.insert(
            format!("worker{n}"),
            crate::metrics::Usage {
                ram: Some(n * 1048576),
                ..Default::default()
            },
        );
    }
    node.metrics.latest.send_replace(Arc::new(snap));
    let app = crate::deploy::Deployment {
        config: serde_json::from_value(
            json!({"project":"api","instance":"prod","method":"systemd","source":"app","env":{"SECRET":"private-fixture"}}),
        )?,
        runtime: crate::deploy::Runtime {
            targets: vec!["systemd:api.service".into()],
            // The cached flag must not override a fresher inventory.
            running: false,
            ..Default::default()
        },
    };
    db.save("instance:api:prod", &app).await?;
    node.services.sources.write().await.mark_complete();
    node.services
        .all
        .write()
        .await
        .push(crate::services::Service {
            id: "systemd:api.service".into(),
            name: "api.service".into(),
            kind: "systemd".into(),
            state: "running".into(),
            running: true,
            managed_by: Some("api:prod".into()),
            description: String::new(),
            autostart: String::new(),
            stack: String::new(),
            policy: Default::default(),
            group: Default::default(),
            docker: None,
        });
    db.audit("deploy", "release-27").await?;
    db.audit("alert", "memory threshold").await?;
    db.audit("security", "owner login").await?;
    db.run(|c| {
        c.execute(
            "INSERT INTO daily VALUES(?1,'ens3',805306368,268435456)",
            [now() / 86400 * 86400],
        )?;
        Ok(())
    })
    .await?;
    for (command, expected) in [
        ("/status", "7.5%"),
        ("/cpu", "CPU"),
        ("/ram", "RAM"),
        ("/disk", "disk"),
        ("/projects", "api:prod\nRunning"),
        ("/nodes", "lab-server"),
        ("/top", "worker6\n6 MiB"),
        ("/traffic", "1 GiB"),
        ("/alerts", "memory threshold"),
        ("/security", "owner login"),
        ("/deploys", "release-27"),
        ("/unsupported", "/status"),
    ] {
        let reply = telegram::telegram_answer(&node, &fleet, command).await?;
        assert!(reply.contains(expected), "{command}");
        assert!(!reply.contains("private-fixture"));
        if command == "/top" {
            assert_eq!(reply.matches(" MiB").count(), 5);
            assert!(reply.contains("1. worker6\n6 MiB\n\n2. worker5"));
            assert!(!reply.contains("worker1"));
        }
    }
    assert!(db.events(Some("project".into()), 10).await?.is_empty());
    assert_eq!(node.deployments().await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn journal_delivery_and_offsets_survive_restart_and_failed_commit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("panel.db");
    let cfg: Config = serde_json::from_value(json!({
        "channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":{"routes":{"urgent":["mail","webhook"]}}}
    }))?;
    let count = async |db: &Store, text: &'static str| {
        db.run(move |db| {
            Ok(db.query_row(
            "SELECT count(*) FILTER(WHERE channel='mail'), count(*) FILTER(WHERE channel='webhook')
             FROM deliveries WHERE instr(message, ?1)>0",
            [text], |r| Ok((r.get::<_,u32>(0)?,r.get::<_,u32>(1)?))
        )?)
        })
        .await
    };
    let poll = async |db: &Store| {
        let node = Node::new(db.clone(), dir.path().into(), None);
        node.metrics.latest.send_replace(Arc::new(Snapshot {
            ts: now(),
            ..Default::default()
        }));
        Notifications::default()
            .evaluate(&node, &cfg, &mut BTreeMap::new())
            .await
    };
    let db = Store::open(&file)?;
    db.save("channels", &cfg).await?;
    poll(&db).await?;
    db.run(|db| {
        for _ in 0..64 {
            enqueue(db, "webhook", "local", "old", false)?;
        }
        db.execute_batch("CREATE TEMP TRIGGER fail_cursor BEFORE UPDATE ON kv
            WHEN NEW.k='notify-destination:urgent:mail:local' BEGIN SELECT RAISE(ABORT,'fixture'); END;")?;
        Ok(())
    }).await?;
    db.audit("error", "before restart").await?;
    let id = db
        .run(|db| {
            let id: i64 = db.query_row("SELECT max(id) FROM events", [], |row| row.get(0))?;
            db.execute(
                "INSERT INTO event_text(event_id,meta) VALUES(?1,CAST(?2 AS TEXT))",
                rusqlite::params![id, b"private-fixture-\xff".as_slice()],
            )?;
            Ok(id)
        })
        .await?;
    let entry = db.events(Some("error".into()), 1).await?.remove(0);
    assert_eq!(entry["id"], id);
    assert_eq!(entry["message"], "before restart");
    assert!(entry["presentation"].is_null());
    assert!(!entry.to_string().contains("private-fixture"));
    assert!(poll(&db).await.is_err());
    assert_eq!(count(&db, "before restart").await?, (0, 0));
    drop(db);
    let db = Store::open(&file)?;
    poll(&db).await?;
    assert_eq!(count(&db, "before restart").await?, (1, 0));
    drop(db);
    let db = Store::open(&file)?;
    db.run(|db| {
        db.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
        Ok(())
    })
    .await?;
    db.audit("error", "during restart").await?;
    // Start the production monitor without senders. A new monitor must
    // not replace an older offset with the current tail.
    let node = Node::new(db.clone(), dir.path().into(), None);
    node.metrics.latest.send_replace(Arc::new(Snapshot {
        ts: now(),
        ..Default::default()
    }));
    let (active, _rx) = tokio::sync::watch::channel([false; 4]);
    let monitor = Notifications::default();
    tokio::select! {
        _ = monitor.monitor(node, crate::fleet::Fleet::new(db.clone()), active) => bail!("monitor exited"),
        result = tokio::time::timeout(Duration::from_secs(3), async {
            while count(&db, "during restart").await? != (1, 1) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, anyhow::Error>(())
        }) => result??,
    }
    assert_eq!(count(&db, "before restart").await?, (1, 1));
    assert_eq!(count(&db, "private-fixture").await?, (0, 0));
    drop(db);
    let db = Store::open(&file)?;
    poll(&db).await?;
    for text in ["before restart", "during restart"] {
        assert_eq!(count(&db, text).await?, (1, 1));
    }
    Ok(())
}

#[tokio::test]
async fn replacing_an_event_recipient_or_resubscribing_does_not_inherit_a_page() -> Result<()> {
    for replace in [false, true] {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let node = Node::new(db.clone(), dir.path().into(), None);
        let notify = Notifications::default();
        let channel = async |url: &str| {
            notify
                .call(
                    &node,
                    "channel-set",
                    json!({"channel":"webhook","config":{"enabled":true,"secret":url}}),
                )
                .await
        };
        channel("https://old.example.test").await?;
        let rules = json!({"rules":{"routes":{"deploy":["webhook"],"urgent":["webhook"]}}});
        notify.call(&node, "rules-set", rules.clone()).await?;
        let (after, stale) = event_cursors(&db, "local").await?.pop_first().unwrap();
        db.audit("deploy", "old deployment").await?;
        db.audit("error", "old incident").await?;
        let entries = db.event_list(None, None, 100, after).await?;
        if replace {
            channel("https://new.example.test").await?;
        } else {
            notify
                .call(
                    &node,
                    "rules-set",
                    json!({"rules":{"routes":{"urgent":["webhook"]}}}),
                )
                .await?;
            notify.call(&node, "rules-set", rules).await?;
        }
        deliver_events(&db, "local", "box", after, stale, entries).await?;
        db.audit("deploy", "new deployment").await?;
        db.audit("error", "new incident").await?;
        for (after, routes) in event_cursors(&db, "local").await? {
            let entries = db.event_list(None, None, 100, after).await?;
            deliver_events(&db, "local", "box", after, routes, entries).await?;
        }
        let messages: String = db
            .run(|db| {
                Ok(db.query_row(
                    "SELECT group_concat(message) FROM deliveries WHERE state='waiting'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await?;
        assert!(!messages.contains("old deployment"));
        assert_eq!(
            messages.matches("old incident").count(),
            usize::from(!replace)
        );
        assert_eq!(messages.matches("new deployment").count(), 1);
        assert_eq!(messages.matches("new incident").count(), 1);
    }
    Ok(())
}

#[tokio::test]
async fn traffic_threshold_deploy_and_login_errors_go_only_to_their_intended_channels_once()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let notify = Notifications::default();
    let mut snap = Snapshot {
        ts: now(),
        ..Default::default()
    };
    snap.host.name = "qa".into();
    snap.host.interface = "eth0".into();
    node.metrics.latest.send_replace(Arc::new(snap));
    db.run(|c| {
        c.execute(
            "INSERT INTO daily VALUES(?1,'eth0',700000000,300000000)",
            [now() / 86400 * 86400],
        )?;
        Ok(())
    })
    .await?;
    let rules = Rules {
        traffic_gb: 1,
        routes: [
            ("load".to_string(), vec!["webhook".to_string()]),
            ("urgent".to_string(), vec!["mail".to_string()]),
            ("deploy".to_string(), vec!["discord".to_string()]),
        ]
        .into(),
        ..Default::default()
    };
    let mut cfg = Config::default();
    cfg.rules.insert("local".into(), rules);
    for channel in ["webhook", "mail", "discord"] {
        cfg.channels.insert(
            channel.into(),
            Channel {
                enabled: true,
                ..Default::default()
            },
        );
    }
    db.save("channels", &cfg).await?;
    event_cursors(&db, "local").await?;
    db.audit("deploy", "example version").await?;
    db.audit("security", "Вход владельца").await?;
    db.audit("security", "Неудачная попытка входа").await?;
    db.audit("error", "duplicate urgent event").await?;
    let mut states = BTreeMap::new();
    for _ in 0..2 {
        notify.evaluate(&node, &cfg, &mut states).await?;
    }
    let deliveries = notify.call(&node, "deliveries", json!({})).await?;
    let rows = deliveries.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter().any(|row| row["channel"] == "mail"
            && field(row, "message").contains("duplicate urgent event"))
    );
    for (ch, needle) in [
        ("webhook", "Traffic limit"),
        ("mail", "Неудачная"),
        ("discord", "example version"),
    ] {
        assert!(rows.iter().any(|d| d["channel"] == ch
            && field(d, "message").contains(needle)
            && d["node"] == "local"
            && d["state"] == "waiting"));
    }
    assert_eq!(db.events(Some("alert".into()), 20).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn telegram_replies_do_not_wait_for_slow_webhook_or_periodic_drain() -> Result<()> {
    use axum::{Json, Router, routing::post};
    use tokio::time::{Instant, timeout};
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let mut snap = Snapshot {
        ts: now(),
        uptime: 90100,
        ..Default::default()
    };
    snap.host.name = "lab <edge> & QA".into();
    snap.host.total = 8_589_934_592;
    snap.usage.ram = Some(1_073_741_824);
    node.metrics.latest.send_replace(Arc::new(snap));
    let fleet = crate::fleet::Fleet::new(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let (send, mut receive) = tokio::sync::mpsc::channel::<Value>(8);
    let ready = Arc::new(Notify::new());
    let signal = ready.clone();
    let blocked = Arc::new(Notify::new());
    let tell = blocked.clone();
    let srv=Router::new()
        .route("/slow",post(move ||async move{
            tell.notify_one();
            std::future::pending::<()>().await;
        }))
        .route("/botfixture/getUpdates",post(move|Json(data):Json<Value>| {
            let go=signal.clone();
            async move {
                match data["offset"].as_i64() {
                    Some(0)=>{
                        go.notified().await;
                        Json(json!({"ok":true,"result":[
                            {"update_id":10,"message":{"chat":{"type":"private","id":123},"from":{"id":987},"text":"/security"}},
                            {"update_id":11,"message":{"chat":{"type":"private","id":123},"from":{"id":123},"text":"/status"}}
                        ]}))
                    }
                    Some(12)=>Json(json!({"ok":true,"result":[
                        {"update_id":11,"message":{"chat":{"type":"private","id":123},"from":{"id":123},"text":"/cpu"}},
                        {"update_id":12,"message":{"chat":{"type":"private","id":123},"from":{"id":123},"text":"/ram@fixture"}}
                    ]})),
                    _=>std::future::pending().await,
                }
            }
        }))
        .fallback(post(move|Json(body):Json<Value>| {
            let tx=send.clone();
            async move {
                let _ = tx.send(body).await;
                Json(json!({"ok":true,"result":{"message_id":55}}))
            }
        }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, srv).await;
    });
    let cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
        "telegram":{"enabled":true,"secret":"fixture","address":"123"},
        "webhook":{"enabled":true,"secret":format!("{base}/slow")}
    }}))?;
    db.save("channels", &cfg).await?;
    queue(&db, "webhook", "local", "slow".into()).await?;
    let n = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    let worker = tokio::spawn(n.run(node, fleet));
    timeout(Duration::from_secs(5), blocked.notified()).await?;
    let start = Instant::now();
    ready.notify_one();
    for token in ["Uptime", "Swap"] {
        let reply = timeout(Duration::from_millis(1500), receive.recv())
            .await?
            .context("no reply")?;
        println!(
            "Telegram local mock · {token} · {} ms",
            start.elapsed().as_millis()
        );
        assert_eq!(reply["chat_id"], "123");
        let text = field(&reply, "text");
        assert!(text.contains(token) && text.contains("lab <edge> & QA") && text.contains("12.5%"));
        assert_eq!(
            reply["entities"][0]["length"],
            text.lines().next().unwrap().encode_utf16().count()
        );
        assert_eq!(reply["entities"][0]["type"], "bold");
        assert!(reply.get("parse_mode").is_none());
        assert_eq!(reply["link_preview_options"]["is_disabled"], true);
    }
    assert_eq!(db.load::<i64>("tg-offset").await?, Some(13));
    assert!(receive.try_recv().is_err());
    worker.abort();
    server.abort();
    Ok(())
}

#[tokio::test]
async fn telegram_rate_limit_applies_to_new_commands_and_rotation_cancels_pending_replies()
-> Result<()> {
    use axum::{Json, Router, http::StatusCode, routing::post};
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let srv = Router::new().fallback(post(|| async {
        (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"ok":false,"parameters":{"retry_after":33}})),
        )
    }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, srv).await;
    });
    let n = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    let mut channel = json!({"channel":"telegram","config":{"enabled":true,"address":"123","secret":"123:local_test_credential"}});
    n.call(&node, "channel-set", channel.clone()).await?;
    assert!(
        db.load::<Config>("channels")
            .await?
            .unwrap()
            .channels
            .contains_key("telegram")
    );
    queue(&db, "telegram", "local", "old".into()).await?;
    let before = now();
    n.drain(&node, &crate::fleet::Fleet::new(db.clone()), "telegram")
        .await?;
    assert!(db.load::<i64>("tg-limited").await?.unwrap() >= before + 33);
    db.run(|c| enqueue(c, "telegram", "local", "private answer", true))
        .await?;
    n.drain(&node, &crate::fleet::Fleet::new(db.clone()), "telegram")
        .await?;
    let entries = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(entries[0]["tries"], 0);
    assert_eq!(entries[1]["tries"], 1);
    channel["config"]["address"] = json!("456");
    n.call(&node, "channel-set", channel).await?;
    let entries = n.call(&node, "deliveries", json!({})).await?;
    assert!(
        entries
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["state"] == "cancelled")
    );
    server.abort();
    Ok(())
}

#[test]
fn project_alerts_keep_the_name_even_when_it_matches_the_english_description() {
    for tag in ["en", "ru", "de"] {
        let language = crate::language::resolve("mail", tag);
        for (project, label) in [
            ("project", Msg("server.compose.linked")),
            ("link", Msg("server.compose.unlinked")),
            ("draft", Msg("server.compose.draft")),
            ("login", Msg("server.compose.linked")),
        ] {
            let event = json!({"id":7, "kind":"project", "target":project, "outcome":"done",
                "message":label.english(), "presentation":label.presentation()});
            let mut messages = Vec::new();
            append_events(
                &mut messages,
                "host",
                &[event],
                &mut 0,
                language,
                &DisplayClock::new(""),
            );
            assert_eq!(messages.len(), 1);
            let (topic, body, source) = &messages[0];
            assert_eq!((*topic, *source), ("deploy", Some(7)));
            assert_eq!(
                body.lines().collect::<Vec<_>>(),
                [
                    language.format("delivery.project", &json!({"server":"host"})),
                    String::new(),
                    label.presentation().render(language),
                    language.format("delivery.target", &json!({"value":project})),
                    language.format("delivery.completed", &json!({})),
                    String::new(),
                    language.format("delivery.review_project", &json!({})),
                ],
                "{tag} · {project}"
            );
        }
        let failed = Msg("server.audit.failed");
        let login = json!({"kind":"security", "target":"login", "outcome":"failed",
            "message":failed.english(), "presentation":failed.presentation()});
        assert_eq!(
            event_for(language, &login, &DisplayClock::new("")),
            failed.presentation().render(language)
        );
        for text in [
            Text {
                key: "server.deployment.done",
                args: json!({"id":"shop:prod", "action": Msg("server.services.restart").presentation(), "version":"v2"}),
            },
            Text {
                key: "server.task.state",
                args: json!({"target":"shop:prod"}),
            },
            Text {
                key: "server.backup_event.cleanup_trial",
                args: json!({"project":"shop:prod"}),
            },
        ] {
            let event = json!({"kind":"project", "target":"shop:prod",
                "message":text.english(), "presentation":text});
            assert_eq!(
                event_for(language, &event, &DisplayClock::new("")),
                text.render(language)
            );
        }
    }
}

#[test]
fn login_notifications_use_the_recorded_outcome_before_legacy_wording() {
    let events = [
        json!({"id":4,"kind":"security","target":"login","outcome":"failed","message":"Anmeldung abgelehnt"}),
        json!({"id":3,"kind":"security","target":"login","outcome":"done","message":"Неудачная попытка входа"}),
        json!({"id":2,"kind":"security","target":"account","outcome":"failed","message":"Неудачная попытка входа"}),
        json!({"id":1,"kind":"security","message":"Неудачная операция обновления"}),
    ];
    let mut messages = vec![];
    let mut cursor = 0;
    append_events(
        &mut messages,
        "example",
        &events,
        &mut cursor,
        crate::language::resolve("mail", "en"),
        &DisplayClock::new(""),
    );
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].0, "urgent");
    assert!(messages[0].1.contains("Anmeldung abgelehnt"));
    assert!(!messages[0].1.contains("Неудачная"));
    assert_eq!(cursor, 4);
    append_events(
        &mut messages,
        "example",
        &events,
        &mut cursor,
        crate::language::resolve("mail", "en"),
        &DisplayClock::new(""),
    );
    assert_eq!(messages.len(), 1);
}

#[tokio::test]
async fn failed_domain_check_explains_the_target_and_cause_without_raw_input() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let node = Node::new(
        Store::open(&dir.path().join("db"))?,
        dir.path().into(),
        None,
    );
    let fleet = crate::fleet::Fleet::new(node.db.clone());
    let trace = crate::trace::Trace::from_peer(Some("192.0.2.9".parse()?), "Firefox/140");
    trace.scope(async {
        crate::trace::Trace::user("alex");
        assert!(node.call("domain-check",json!({"request_id":uuid::Uuid::new_v4().to_string(),"domain":"site.arivo.test","password":"sensitive-value"})).await.is_err());
    }).await;
    let events = node.db.events(None, 2).await?;
    let mut events_out = vec![];
    append_events(
        &mut events_out,
        "test-node",
        &events,
        &mut 0,
        crate::language::resolve("mail", "en"),
        &DisplayClock::new(""),
    );
    let alert = &events_out[0].1;
    assert_eq!(events[0]["labels"]["reason"], "server.broker.install");
    assert_eq!(
        events[0]["presentation"]["args"]["label"]["key"],
        "server.node_event.https"
    );
    assert_eq!(
        events[0]["presentation"]["args"]["target"],
        "site.arivo.test"
    );
    for (tag, fragment) in [
        ("ru", "Установите локальный исполнитель"),
        (
            "de",
            "Installieren Sie für diesen Vorgang den lokalen Arivo-Ausführungsdienst",
        ),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let mut rows = json!(events);
                crate::store::present("events", &mut rows);
                assert!(field(&rows[0]["display"], "reason").contains(fragment));
                let check = if tag == "ru" {
                    "Проверка HTTPS"
                } else {
                    "HTTPS-Prüfung"
                };
                assert_eq!(
                    rows[0]["display"]["message"],
                    format!("{check} · site.arivo.test")
                );
                assert_eq!(rows[0]["message"], "HTTPS check · site.arivo.test");
                let sent = event_for(
                    crate::language::resolve("mail", tag),
                    &events[0],
                    &DisplayClock::new(""),
                );
                assert!(
                    sent.contains(check)
                        && sent.contains(fragment)
                        && !sent.contains("sensitive-value")
                );
                assert_eq!(rows[0]["reason"], events[0]["reason"]);
                assert!(!rows.to_string().contains("sensitive-value"));
            })
            .await;
    }
    let history = telegram::telegram_answer(&node, &fleet, "/alerts").await?;
    for response in [alert, &history] {
        assert!(
            response.contains("HTTPS check · site.arivo.test")
                && !response.contains("Original message"),
            "{response}"
        );
        assert!(response.contains("Install the local Arivo executor for this operation"));
        assert!(response.contains("User  alex\nIP  192.0.2.9\nClient  Firefox"));
        assert!(!response.contains("sensitive-value"));
    }
    Ok(())
}

#[tokio::test]
async fn inline_menu_edits_one_message_and_recovers_only_a_deleted_menu() -> Result<()> {
    use axum::{
        Json, Router,
        http::{StatusCode, Uri},
        routing::post,
    };
    use tokio::{sync::mpsc, time::timeout};
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    // A long poll can survive its disconnected caller. The provider keeps
    // an update available until the client advances its acknowledged offset.
    // Consuming it from a queue in the first handler can starve the restart.
    let (incoming, updates) = tokio::sync::watch::channel(Vec::<Value>::new());
    let (send, mut replies) = mpsc::channel::<(String, Value)>(24);
    let last = Arc::new(std::sync::atomic::AtomicI64::new(40));
    let count = last.clone();
    let router=Router::new()
        .route("/botfixture/getUpdates",post(move |Json(p):Json<Value>|{
            let mut rx=updates.clone();
            async move {
                assert_eq!(p["allowed_updates"],json!(["message","callback_query"]));
                let cursor=p["offset"].as_i64().unwrap();
                let items=loop {
                    let batch=rx.borrow_and_update().iter()
                        .filter(|item|item["update_id"].as_i64().unwrap()>=cursor)
                        .cloned().collect::<Vec<_>>();
                    if !batch.is_empty() || rx.changed().await.is_err() { break batch; }
                };
                Json(json!({"ok":true,"result":items}))
            }
        }))
        .fallback(post(move|uri:Uri,Json(body):Json<Value>|{
            let tx=send.clone();
            let counter=count.clone();
            async move {
                let op=uri.path().rsplit('/').next().unwrap();
                let _=tx.send((op.into(),body.clone())).await;
                let id=if op=="sendMessage"{counter.fetch_add(1,std::sync::atomic::Ordering::SeqCst)+1}
                    else{41};
                if op=="editMessageText" {
                    let text=field(&body,"text");
                    if text.contains("Swap") {
                        return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"description":"Bad Request: message is not modified"})));
                    }
                    if text.contains("System disk") {
                        return (StatusCode::BAD_REQUEST,Json(json!({"ok":false,"description":"Bad Request: message to edit not found"})));
                    }
                }
                (StatusCode::OK, Json(json!({"ok":true,"result":{"message_id":id}})))
            }
        }));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let cfg: Config = serde_json::from_value(json!({"rules":{},"channels":{
        "telegram":{"enabled":true,"secret":"fixture","address":"123"}
    }}))?;
    db.save("channels", &cfg).await?;
    let n = Notifications {
        test_origin: Some(base),
        ..Default::default()
    };
    let worker = tokio::spawn(
        n.clone()
            .run(node.clone(), crate::fleet::Fleet::new(db.clone())),
    );
    let command = |id: i64, cmd: &str| json!({"update_id":id,"message":{"chat":{"type":"private","id":123},"from":{"id":123},"text":cmd}});
    let press = |id: i64, who: i64, menu: i64, action: &str| {
        json!({"update_id":id,"callback_query":{
            "id":format!("button-{id}"),"from":{"id":who},"data":action,
            "message":{"message_id":menu,"chat":{"type":"private","id":123}}
        }})
    };
    async fn get(rx: &mut mpsc::Receiver<(String, Value)>, method: &str) -> Result<Value> {
        let (op, body) = timeout(Duration::from_secs(3), rx.recv())
            .await
            .with_context(|| format!("Waiting for {method}"))?
            .context("no request")?;
        assert_eq!(op, method);
        Ok(body)
    }
    async fn saved(db: &Store, id: i64) -> Result<()> {
        timeout(Duration::from_secs(3), async {
            while db.load::<i64>("tg-menu").await.unwrap() != Some(id) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        Ok(())
    }
    incoming.send(vec![command(10, "/start")])?;
    let menu = get(&mut replies, "sendMessage").await?;
    assert_eq!(
        menu["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "arivo:/status"
    );
    saved(&db, 41).await?;
    assert_eq!(
        menu["reply_markup"]["inline_keyboard"][0][0]["text"],
        "Summary"
    );
    let previous_choice = db.load::<Value>("tg-choice").await?;
    select_language(&n, &node, "telegram", "de").await?;
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(41));
    assert_eq!(db.load::<Value>("tg-choice").await?, previous_choice);
    incoming.send(vec![
        press(11, 999, 41, "arivo:/cpu"),
        press(12, 123, 41, "arivo:/cpu"),
    ])?;
    assert_eq!(
        get(&mut replies, "answerCallbackQuery").await?["callback_query_id"],
        "button-12"
    );
    let cpu = get(&mut replies, "editMessageText").await?;
    assert_eq!(cpu["message_id"], 41);
    assert!(field(&cpu, "text").contains("Prozessor · CPU"));
    let keys = cpu["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(keys[0]["callback_data"], "arivo:/start");
    assert_eq!(keys[1]["callback_data"], "arivo:/cpu");
    assert_eq!(keys[1]["text"], "↻ Aktualisieren");
    select_language(&n, &node, "telegram", "en").await?;
    incoming.send(vec![command(13, "/ram")])?;
    assert_eq!(
        get(&mut replies, "editMessageText").await?["message_id"],
        41
    );
    incoming.send(vec![command(14, "/disk")])?;
    assert_eq!(
        get(&mut replies, "editMessageText").await?["message_id"],
        41
    );
    let new = get(&mut replies, "sendMessage").await?;
    assert!(new.get("message_id").is_none());
    assert!(field(&new, "text").contains("System disk"));
    saved(&db, 42).await?;
    select_language(&n, &node, "telegram", "ru").await?;
    incoming.send(vec![
        press(15, 123, 41, "arivo:/status"),
        press(16, 123, 42, "arivo:/deploy"),
        press(17, 123, 42, "arivo:/start"),
    ])?;
    for id in [15, 16, 17] {
        let reply = get(&mut replies, "answerCallbackQuery").await?;
        assert_eq!(reply["callback_query_id"], format!("button-{id}"));
        assert_eq!(reply.get("text").is_some(), id < 17);
        if id < 17 {
            assert_eq!(reply["text"], "Откройте актуальное меню командой /start");
        }
    }
    let edited = get(&mut replies, "editMessageText").await?;
    assert_eq!(edited["message_id"], 42);
    assert_eq!(
        edited["reply_markup"]["inline_keyboard"][0][0]["text"],
        "Сводка"
    );
    let callbacks = |value: &Value| {
        value["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                row.as_array()
                    .unwrap()
                    .iter()
                    .map(|button| button["callback_data"].clone())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(callbacks(&edited), callbacks(&menu));
    assert!(field(&edited, "text").contains("Выберите раздел"));
    assert_eq!(last.load(std::sync::atomic::Ordering::SeqCst), 42);
    n.call(&node, "test-channel", json!({"channel":"telegram"}))
        .await?;
    let event = get(&mut replies, "sendMessage").await?;
    assert!(event.get("reply_markup").is_none());
    let text = field(&event, "text");
    assert!(text.starts_with("Arivo · Проверка подключения\nКанал  Telegram\nВремя  "));
    assert!(text.ends_with(" UTC\n\nЭто тестовое сообщение. Выберите события для этого канала в «Интеграции → Оповещения»."));
    assert_eq!(db.load::<i64>("tg-menu").await?, Some(42));
    // The local HTTP handler publishes the request before returning its
    // response. A clean restart must wait for the sender's durable receipt;
    // otherwise the pending notification is correctly retried on startup.
    timeout(Duration::from_secs(3),async{
        loop{
            let sent=db.run(|c|Ok(c.query_row(
                "SELECT state='sent' FROM deliveries WHERE channel='telegram' ORDER BY id DESC LIMIT 1",
                [],|r|r.get::<_,bool>(0))?)).await?;
            if sent{break}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<(),anyhow::Error>(())
    }).await??;
    worker.abort();
    let _ = worker.await;
    // Simulate a delivered response lost before the next long poll can
    // acknowledge it. The restarted consumer must receive the very same id.
    incoming.send(vec![command(18, "/projects")])?;
    let pending = n
        .client()
        .await?
        .post(format!(
            "{}/botfixture/getUpdates",
            n.test_origin.as_deref().unwrap()
        ))
        .json(&json!({"offset":18,"allowed_updates":["message","callback_query"]}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(pending["result"][0]["update_id"], 18);
    let restarted = Notifications {
        test_origin: n.test_origin.clone(),
        ..Default::default()
    };
    let worker = tokio::spawn(restarted.run(node, crate::fleet::Fleet::new(db.clone())));
    let later = get(&mut replies, "editMessageText").await?;
    assert_eq!(later["message_id"], 42);
    assert!(field(&later, "text").contains("Инстансы"));
    worker.abort();
    server.abort();
    Ok(())
}
#[tokio::test]
async fn smtp_rejection_after_data_is_not_treated_as_success() -> Result<()> {
    smtp(true, false).await
}

#[tokio::test]
async fn one_off_partial_queue_reports_the_missed_channel_without_repeating_other_deliveries()
-> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let notify = Notifications::default();
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":{"routes":{"summary":["webhook","mail"],"updates":["webhook","mail"]}}}}),
    )
    .await?;
    db.run(|db| {
        for _ in 0..64 {
            enqueue(db, "webhook", "local", "busy", false)?;
        }
        Ok(())
    })
    .await?;
    let schedule = || {
        notify.scheduled(
            &db,
            "local",
            "summary",
            "disks:local".into(),
            json!(71),
            Msg("server.scheduled_run.partial").presentation(),
        )
    };
    let delivered = schedule().await?;
    assert_eq!(delivered.queued, ["mail"]);
    assert_eq!(delivered.full, ["webhook"]);
    let completed = Msg("server.scheduled_run.summary").presentation();
    let outcome = delivered.annotate(completed.clone()).english();
    assert!(outcome.contains(&completed.english()) && outcome.contains("Notification queue full"));
    let again = schedule().await?;
    assert_eq!(again.full, ["webhook"]);
    assert!(again.queued.is_empty());
    let audit = db.events(Some("integration".into()), 10).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["outcome"], "failed");
    assert_eq!(audit[0]["target"], "local");
    assert_eq!(
        audit[0]["presentation"]["key"],
        "server.delivery.not_queued"
    );
    assert_eq!(audit[0]["presentation"]["args"]["channels"], "webhook");
    db.run(|db| {
        db.execute(
            "UPDATE deliveries SET state='sent' WHERE message='busy'",
            [],
        )?;
        Ok(())
    })
    .await?;
    let retried = schedule().await?;
    assert_eq!(retried.queued, ["webhook"]);
    assert!(retried.full.is_empty());
    assert_eq!(
        retried.annotate(completed.clone()).english(),
        completed.english()
    );
    assert!(schedule().await?.queued.is_empty());
    db.run(|db| {
        for channel in ["mail", "webhook"] {
            let count: i64 = db.query_row(
                "SELECT count(*) FROM deliveries WHERE channel=?1 AND state='waiting'",
                [channel],
                |row| row.get(0),
            )?;
            assert_eq!(count, 1);
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn full_queues_warn_once_per_period_without_consuming_delivery_receipts() -> Result<()> {
    for (topic, routes) in [
        ("summary", vec!["webhook", "mail"]),
        ("updates", vec!["webhook"]),
    ] {
        let home = tempfile::tempdir()?;
        let path = home.path().join("queue.db");
        let db = Store::open(&path)?;
        let notify = Notifications::default();
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
                "rules":{"local":{"routes":{(topic):routes}}}}),
        )
        .await?;
        db.run(|db| {
            for channel in ["webhook", "mail"] {
                for _ in 0..64 {
                    enqueue(db, channel, "local", "busy", false)?;
                }
            }
            Ok(())
        })
        .await?;
        let key = "event-sent:test";
        let schedule = async |db: &Store, period: i64| {
            notify
                .scheduled(
                    db,
                    "local",
                    topic,
                    key.into(),
                    json!(period),
                    "report".to_owned(),
                )
                .await
        };
        let first = schedule(&db, 71).await?;
        assert_eq!(first.full, routes);
        assert!(first.queued.is_empty());
        drop(db);
        let db = Store::open(&path)?;
        let repeated = schedule(&db, 71).await?;
        assert_eq!(repeated.full, routes);
        assert!(repeated.queued.is_empty());
        assert!(db.load::<Value>(key).await?.is_none());
        for channel in &routes {
            assert!(
                db.load::<Value>(&format!("{key}:{channel}"))
                    .await?
                    .is_none()
            );
        }
        let warnings = db.events(Some("integration".into()), 10).await?;
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            warnings[0]["presentation"]["key"],
            "server.delivery.not_queued"
        );
        assert_eq!(
            warnings[0]["presentation"]["args"]["channels"],
            routes.join(", ")
        );
        for (index, &channel) in routes.iter().enumerate() {
            db.run(move |db| {
                assert_eq!(
                    db.execute(
                        "UPDATE deliveries SET state='sent' WHERE channel=?1 AND message='busy'",
                        [channel],
                    )?,
                    64
                );
                Ok(())
            })
            .await?;
            let next = schedule(&db, 71).await?;
            assert_eq!(next.queued, [channel]);
            assert_eq!(next.full, routes[index + 1..]);
            assert_eq!(db.events(Some("integration".into()), 10).await?, warnings);
        }
        assert_eq!(db.load::<Value>(key).await?, Some(json!(71)));
        assert!(schedule(&db, 71).await?.queued.is_empty());
        for &channel in &routes {
            db.run(move |db| {
                let count: i64 = db.query_row(
                    "SELECT count(*) FROM deliveries WHERE channel=?1 AND message='report'",
                    [channel],
                    |row| row.get(0),
                )?;
                assert_eq!(count, 1);
                for _ in 0..63 {
                    enqueue(db, channel, "local", "busy", false)?;
                }
                Ok(())
            })
            .await?;
        }
        for _ in 0..2 {
            assert_eq!(schedule(&db, 72).await?.full, routes);
        }
        assert_eq!(db.events(Some("integration".into()), 10).await?.len(), 2);
    }
    Ok(())
}

#[tokio::test]
async fn formatted_reports_keep_the_original_measurement_and_only_the_routed_host() -> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let instant = 1_798_877_864;
    db.run(move |db| {
        crate::store::put(db, "device:edge", &json!({"name":"West", "secret":"fixture-only"}))?;
        crate::store::put(db, "device:other", &json!({"name":"Private"}))?;
        let clock = DisplayClock::new("Europe/Moscow");
        let lang = crate::language::resolve("telegram","en");
        let render = |kind, line| Report {kind, at:instant, lines:vec![line], local:"OriginNode".into()}
            .render(lang, &clock, db, "edge");
        for (kind, key, title, action) in [
            (ReportKind::Disks, "server.scheduled_run.partial", "Disk usage scan", "Disks and cleanup"),
            (ReportKind::Cleanup, "server.scheduled_run.partial", "Cleanup preview", "did not delete anything"),
            (ReportKind::Backup, "server.scheduled_run.failed", "Backup failed", "Backups"),
            (ReportKind::Backup, "server.scheduled_run.skipped", "Backup skipped", "Backups"),
            (ReportKind::Backup, "server.scheduled_run.unknown", "Backup outcome unconfirmed", "Backups"),
        ] {
            let line = if matches!(kind,ReportKind::Backup) {
                Text {key,args:json!({"instance":"site:prod","node":"edge","message":Text::literal("Storage unavailable")})}
            } else {
                Msg(key).presentation()
            };
            let message = render(kind, line);
            assert!(message.starts_with(title));
            for value in ["Server  West", "2027-01-02 11:17:44 · Europe/Moscow (UTC+03:00)", action] {
                assert!(message.contains(value), "{message}");
            }
            if matches!(kind,ReportKind::Backup) {
                assert!(message.contains("site:prod") && message.contains("Storage unavailable"));
            }
            for forbidden in ["Private", "OriginNode", "fixture-only"] {
                assert!(!message.contains(forbidden));
            }
        }
        let mut sample = super::channels::sample(instant);
        let summary = server_summary(&sample, "West");
        assert!(summary.english().contains("MSK"));
        let localized = render(ReportKind::Summary, summary);
        assert!(localized.contains("11:17:44 · Europe/Moscow") && !localized.contains("MSK"));
        sample.ts = 0;
        let missing = render(ReportKind::Summary, server_summary(&sample,"West"));
        assert_eq!(missing,"West · Arivo\nWaiting for the first measurements\n\nCheck the connection under Servers before using these readings.");
        assert!(!missing.contains("11:17:44"));
        assert_eq!(clock.reading(&server_summary(&sample, ""), 0).render(lang),
            "Arivo\nWaiting for the first measurements");
        Ok(())
    }).await
}

#[tokio::test]
async fn ssh_links_require_confirmed_primary_domains_and_keep_discord_fragments() -> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    db.run(|db| {
        assert!(crate::access::notification_domain(db).is_none());
        for (mode, domain, pending) in [
            ("local", "panel.example.org", ""),
            ("direct", "panel.example.org", ""),
            ("domain", "", "panel.example.org"),
            ("domain", "pending.example.org", "pending.example.org"),
            ("domain", "panel.example.org/path", ""),
            ("domain", "fake@panel.example.org", ""),
        ] {
            crate::store::put(
                db,
                "access",
                &json!({"mode":mode,"domain":domain,"pending":pending}),
            )?;
            assert!(crate::access::notification_domain(db).is_none());
        }
        crate::store::put(
            db,
            "access",
            &json!({"mode":"domain","domain":"panel.example.org",
            "pending":"new.example.org","aliases":["alias.example.org"]}),
        )?;
        assert_eq!(
            crate::access::notification_domain(db).as_deref(),
            Some("panel.example.org")
        );
        let url = "https://panel.example.org/#security/40235bdd-2d45-4dd4-ba4f-4baad77767d2";
        assert_eq!(
            discord_body(&format!("SSH\n#text\n{url}")),
            Some(format!("**SSH**\n\\#text\n{url}"))
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn destination_timezone_has_its_own_clock_but_shares_the_recipient_revision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("time.db");
    let db = Store::open(&path)?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let notify = Notifications::default();
    let id = "discord";
    let saved = || notify.call(&node, "channels", json!({}));
    let edit =
        |config: Value| notify.call(&node, "channel-set", json!({"channel":id, "config":config}));
    let mut config = json!({"enabled":true, "secret":"https://discord.com/api/webhooks/fixture-only", "language":"de", "charts":true});
    edit(config.clone()).await?;
    notify.call(&node, "rules-set", json!({"rules":{"daily":true, "hour":4, "minute":23, "routes":{"summary":[id],"urgent":[id]}}})).await?;
    let original = saved().await?;
    let rev = &original["channels"][id]["language_revision"];
    let before = db.load::<Value>("channels").await?;
    let schedule = notify.daily_schedules(&db).await?;
    let pref_key = "destination-language:discord";
    assert_eq!(original["channels"][id]["timezone"], "");
    assert!(
        db.load::<Value>(pref_key)
            .await?
            .unwrap()
            .get("timezone")
            .is_none()
    );
    for zone in [
        "UTC",
        "Asia/Kathmandu",
        "Europe/Berlin",
        "Europe/Moscow",
        "America/St_Johns",
        "Etc/GMT+2",
    ] {
        assert_eq!(parse_zone(&json!(zone))?, zone);
    }
    for bad in [
        json!("etc/unknown"),
        json!("Etc/Unknown"),
        json!("UTC+1"),
        json!("/etc/localtime"),
        json!("Europe/../Berlin"),
        json!("Bad/Zone"),
        json!("Europe/Berlin\n"),
        json!("x".repeat(81)),
        json!(5),
        Value::Null,
    ] {
        assert!(
            edit(json!({"timezone":bad, "language_revision":rev}))
                .await
                .is_err(),
            "{bad}"
        );
    }
    for invalid in [
        json!({"timezone":"UTC"}),
        json!({"timezone":"UTC","language_revision":rev,"enabled":false}),
    ] {
        assert!(edit(invalid).await.is_err());
    }
    assert_eq!(saved().await?, original);
    let changed = edit(json!({"timezone":"Asia/Kathmandu", "language_revision":rev})).await?;
    let active = &changed["language_revision"];
    assert_ne!(active, rev);
    assert_eq!(changed["language"], "de");
    assert_eq!(changed["timezone"], "Asia/Kathmandu");
    assert_eq!(edit(changed.clone()).await?, changed);
    assert_eq!(saved().await?["channels"][id]["timezone"], "Asia/Kathmandu");
    assert!(
        edit(json!({"language":"en","language_revision":rev}))
            .await
            .is_err()
    );
    assert!(
        notify
            .call(
                &node,
                "test-channel",
                json!({"channel":id,"language_revision":rev})
            )
            .await
            .is_err()
    );
    let audit = db.events(Some("integration".into()), 1).await?.remove(0);
    assert!(field(&audit, "message").contains("discord · de · Asia/Kathmandu"));
    assert!(!audit.to_string().contains("fixture-only"));
    notify
        .call(
            &node,
            "test-channel",
            json!({"channel":id,"language_revision":active}),
        )
        .await?;
    let rows = notify.call(&node, "deliveries", json!({})).await?;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert!(field(&rows[0], "message").contains("Asia/Kathmandu (UTC+05:45)"));
    let item = rows[0]["id"].as_i64().unwrap();
    let words = db
        .load::<Value>(&format!("delivery-words:{item}"))
        .await?
        .unwrap();
    assert_eq!(words["timezone"], "Asia/Kathmandu");
    assert!(field(&words, "description").contains("Zeitzone der Grafik  Asia/Kathmandu"));
    let combined =
        edit(json!({"language":"ru","timezone":"UTC","language_revision":active})).await?;
    assert_eq!(combined["language"], "ru");
    assert_eq!(combined["timezone"], "UTC");
    assert_eq!(db.load::<Value>("channels").await?, before);
    assert_eq!(notify.daily_schedules(&db).await?, schedule);
    assert_eq!(notify.call(&node, "deliveries", json!({})).await?, rows);
    db.run(move |c| {
        let frozen = locales::Wording::load(c, item, "discord", "de")?;
        assert_eq!(frozen.timezone, "Asia/Kathmandu");
        assert_eq!(frozen.description, words["description"]);
        Ok(())
    })
    .await?;
    // A previous client saves other channel options without our new field.
    config.as_object_mut().unwrap().remove("language");
    config["chart_hours"] = json!(24);
    edit(config.clone()).await?;
    let pref = saved().await?["channels"][id].clone();
    assert_eq!(pref["language"], "ru");
    assert_eq!(pref["timezone"], "UTC");
    let reset = edit(json!({"timezone":"","language_revision":pref["language_revision"]})).await?;
    assert_eq!(reset["language"], "ru");
    assert_eq!(reset["timezone"], "");
    assert!(
        db.load::<Value>("destination-timezone:discord")
            .await?
            .is_none()
    );
    let other =
        edit(json!({"timezone":"Europe/Moscow","language_revision":reset["language_revision"]}))
            .await?;
    assert_eq!(other["timezone"], "Europe/Moscow");
    config["secret"] = json!("https://discord.com/api/webhooks/replaced");
    edit(config).await?;
    let new = saved().await?["channels"][id].clone();
    assert_eq!(new["language"], "en");
    assert_eq!(new["timezone"], "");
    assert!(
        db.load::<Value>("destination-timezone:discord")
            .await?
            .is_none()
    );
    assert_eq!(
        notify.call(&node, "deliveries", json!({})).await?[0]["state"],
        "cancelled"
    );
    edit(json!({"enabled":false,"language_revision":new["language_revision"]})).await?;
    assert!(db.load::<Value>(pref_key).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn rc2_language_rewrite_keeps_only_the_same_mail_recipient_timezone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("preferences.db");
    let notify = Notifications::default();
    let language_key = "destination-language:mail";
    let zone_key = "destination-timezone:mail";
    let legacy_revision = uuid::Uuid::new_v4();
    let (config, history, zone) = {
        let db = Store::open(&path)?;
        let node = Node::new(db.clone(), dir.path().into(), None);
        notify.call(&node, "channel-set", json!({"channel":"mail","config":{
            "enabled":true, "server":"mail.example.test", "port":465, "user":"sender",
            "from":"sender@example.test", "address":"first@example.test", "secret":"fixture-only",
            "language":"en","timezone":"Europe/Berlin"
        }})).await?;
        notify
            .call(
                &node,
                "rules-set",
                json!({"rules":{"daily":true, "hour":4, "minute":23,
            "routes":{"summary":["mail"],"updates":["mail"]}}}),
            )
            .await?;
        // No delivery worker runs here. A pre-existing queued report must
        // keep its original body and language through both binary changes.
        notify
            .call(&node, "test-channel", json!({"channel":"mail"}))
            .await?;
        let config = db.load::<Value>("channels").await?.unwrap();
        let history = notify.call(&node, "deliveries", json!({})).await?;
        let saved = db.load::<Value>(language_key).await?.unwrap();
        let zone = db.load::<Value>(zone_key).await?.unwrap();
        assert_eq!(saved.as_object().unwrap().len(), 3);
        assert!(saved.get("timezone").is_none());
        assert_eq!(zone, json!([saved["recipient"], "Europe/Berlin"]));
        assert!(!zone.to_string().contains("fixture-only"));
        // rc.2 serializes exactly these three fields and rotates the revision.
        db.save(
            language_key,
            &json!({"recipient":saved["recipient"],
            "language":"de","revision":legacy_revision}),
        )
        .await?;
        (config, history, zone)
    };
    let db = Store::open(&path)?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let channels = || notify.call(&node, "channels", json!({}));
    let restored = channels().await?;
    let mail = &restored["channels"]["mail"];
    assert_eq!(mail["language"], "de");
    assert_eq!(mail["timezone"], "Europe/Berlin");
    assert_eq!(mail["language_revision"], json!(legacy_revision));
    assert!(mail.get("recipient").is_none());
    assert_eq!(db.load::<Value>("channels").await?.unwrap(), config);
    assert_eq!(notify.call(&node, "deliveries", json!({})).await?, history);
    assert_eq!(notify.daily_schedules(&db).await?[0]["cron"], "23 4 * * *");
    let before = db.events(Some("integration".into()), 10).await?;
    db.run(|db| {
        db.execute_batch(
            "CREATE TRIGGER reject_zone BEFORE UPDATE ON kv
            WHEN NEW.k='destination-timezone:mail' BEGIN SELECT RAISE(FAIL,'fixture'); END;",
        )?;
        Ok(())
    })
    .await?;
    assert!(
        notify
            .call(
                &node,
                "channel-set",
                json!({"channel":"mail","config":{
                    "language":"ru","timezone":"UTC","language_revision":legacy_revision
                }})
            )
            .await
            .is_err()
    );
    assert_eq!(channels().await?, restored);
    assert_eq!(db.events(Some("integration".into()), 10).await?, before);
    // A replacement on the older binary leaves the unknown zone key behind.
    let mut other = config;
    other["channels"]["mail"]["address"] = json!("next@example.test");
    let recipient = crate::util::digest(serde_json::to_vec(&(
        "mail",
        "next@example.test",
        "fixture-only",
        "mail.example.test",
        "sender",
        465,
    ))?);
    db.save("channels", &other).await?;
    db.save(
        language_key,
        &json!({"recipient":recipient,"language":"ru","revision":uuid::Uuid::new_v4()}),
    )
    .await?;
    let replaced = channels().await?;
    assert_eq!(replaced["channels"]["mail"]["language"], "ru");
    assert_eq!(replaced["channels"]["mail"]["timezone"], "");
    assert_eq!(db.load::<Value>(zone_key).await?, Some(zone));
    notify
        .call(
            &node,
            "channel-set",
            json!({"channel":"mail","config":{"enabled":false}}),
        )
        .await?;
    assert!(db.load::<Value>(zone_key).await?.is_none());
    assert!(db.load::<Value>(language_key).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn corrupt_optional_mail_wording_cannot_stall_the_delivery_worker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("mail.db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let notify = Notifications::default();
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true,"server":"localhost",
        "port":465,"from":"arivo@example.invalid","address":"owner@example.invalid",
        "user":"arivo","secret":"local"}},"rules":{}}),
    )
    .await?;
    for _ in 0..2 {
        notify
            .call(&node, "test-channel", json!({"channel":"mail"}))
            .await?;
    }
    let letters = notify.call(&node, "deliveries", json!({})).await?;
    let items = letters.as_array().unwrap();
    assert_eq!(items.len(), 2);
    let first = items[1]["id"].as_i64().unwrap();
    db.run(move |db| {
        assert_eq!(
            db.execute(
                "UPDATE kv SET v=CAST(X'FF' AS TEXT) WHERE k=?",
                [format!("delivery-words:{first}")]
            )?,
            1
        );
        Ok(())
    })
    .await?;
    for letter in items.iter().rev() {
        notify
            .local_email_delivery(&node, &fleet, letter, true)
            .await?;
    }
    let after = notify.call(&node, "deliveries", json!({})).await?;
    for (index, letter) in items.iter().enumerate() {
        assert_eq!(after[index]["id"], letter["id"]);
        assert_eq!(after[index]["message"], letter["message"]);
        assert_eq!(after[index]["tries"], 1);
        assert_eq!(after[index]["state"], "sent");
    }
    Ok(())
}

#[tokio::test]
async fn destination_language_does_not_rewrite_subscriptions_or_queued_content() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("channels.db");
    let db = Store::open(&path)?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let notifications = Notifications::default();
    let mail = json!({"enabled":true,"server":"mail.example.test","port":465,"user":"sender",
      "from":"sender@example.test", "address":"first@example.test", "secret":"fixture-only"});
    for (id, channel) in [
        ("mail", mail.clone()),
        (
            "telegram",
            json!({"enabled":true,"address":"123","secret":"123:local_test_credential","language":"de"}),
        ),
        (
            "webhook",
            json!({"enabled":true,"secret":"https://notify.invalid/fixture-only","language":"de"}),
        ),
        (
            "discord",
            json!({"enabled":true,"secret":"https://discord.com/api/webhooks/fixture-only"}),
        ),
    ] {
        notifications
            .call(&node, "channel-set", json!({"channel":id,"config":channel}))
            .await?;
    }
    let rules = json!({"daily":true,"hour":17,"minute":47,"routes":{"updates":IDS,"urgent":["mail"],"summary":["mail"]}});
    notifications
        .call(&node, "rules-set", json!({"rules":rules}))
        .await?;
    let initial = notifications.call(&node, "channels", json!({})).await?;
    assert!(!initial.to_string().contains("fixture-only"));
    assert_eq!(initial["channels"]["discord"]["language"], "en");
    assert_eq!(initial["channels"]["mail"]["language"], "en");
    assert_eq!(initial["channels"]["telegram"]["language"], "de");
    let revision = initial["channels"]["mail"]["language_revision"].clone();
    let old = db.load::<Value>("channels").await?.unwrap();
    let routes = db.run(|c| update_recipients(c, "local")).await?;
    let schedules = notifications.daily_schedules(&db).await?;
    db.run(|db|{
        crate::store::put(db,"incident:mail:local:load-test",&json!({"down":true,"last":17}))?;
        for status in ["waiting","deferred","failed","sent"]{
            db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(1700000000,'mail','local','Original email',?,1700000001,2)",[status])?;
        }
        Ok(())
    }).await?;
    let queued = notifications.call(&node, "deliveries", json!({})).await?;
    let change =
        json!({"channel":"mail","config":{"language":"ru_RU","language_revision":revision}});
    let saved = notifications
        .call(&node, "channel-set", change.clone())
        .await?;
    assert_eq!(saved["language"], "ru");
    assert_ne!(saved["language_revision"], revision);
    let stale_language = notifications
        .call(&node, "channel-set", change)
        .await
        .unwrap_err();
    for (tag, reason, title) in [
        ("en", "The destination changed", "Message language"),
        ("ru", "Получатель изменился", "Язык сообщений"),
        ("de", "Das Ziel hat sich geändert", "Nachrichtensprache"),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let error = crate::problem::payload(&stale_language, 400);
                assert_eq!(error["presentation"]["key"], "server.delivery.stale");
                assert!(error["error"].as_str().unwrap().starts_with(reason));
                let mut rows = Value::Array(db.events(Some("integration".into()), 1).await?);
                crate::store::present("events", &mut rows);
                assert_eq!(
                    rows[0]["display"]["message"],
                    format!("{title} · mail · ru")
                );
                assert!(!rows.to_string().contains("fixture-only"));
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    for invalid in [
        json!({"language":"unsupported","language_revision":saved["language_revision"]}),
        json!({"language":"ru"}),
        json!({"language":"en","enabled":false,"language_revision":saved["language_revision"]}),
        json!({"language":"en","secret":"","language_revision":saved["language_revision"]}),
    ] {
        assert!(
            notifications
                .call(
                    &node,
                    "channel-set",
                    json!({"channel":"mail","config":invalid})
                )
                .await
                .is_err()
        );
    }
    let mut stale = mail.clone();
    stale["address"] = json!("new@example.test");
    stale["language_revision"] = revision.clone();
    assert!(
        notifications
            .call(
                &node,
                "channel-set",
                json!({"channel":"mail","config":stale})
            )
            .await
            .is_err()
    );
    assert!(
        notifications
            .call(
                &node,
                "test-channel",
                json!({"channel":"mail","language_revision":revision})
            )
            .await
            .is_err()
    );
    assert_eq!(db.load::<Value>("channels").await?.unwrap(), old);
    assert_eq!(db.run(|c| update_recipients(c, "local")).await?, routes);
    assert_eq!(notifications.daily_schedules(&db).await?, schedules);
    assert_eq!(
        db.load::<Value>("incident:mail:local:load-test")
            .await?
            .unwrap()["down"],
        true
    );
    assert_eq!(
        notifications.call(&node, "deliveries", json!({})).await?,
        queued
    );
    let current = notifications.call(&node, "channels", json!({})).await?;
    for id in ["telegram", "webhook", "discord"] {
        assert_eq!(initial["channels"][id], current["channels"][id]);
    }
    assert_eq!(current["rules"], initial["rules"]);
    assert_eq!(current["channels"]["mail"]["language"], "ru");
    assert_eq!(current["channels"]["mail"]["has_secret"], true);
    assert!(!current.to_string().contains("fixture-only"));
    // No sender task is running. Inspect the queued test, without opening a network connection.
    notifications
        .call(
            &node,
            "test-channel",
            json!({"channel":"mail","language_revision":saved["language_revision"]}),
        )
        .await?;
    let deliveries = notifications.call(&node, "deliveries", json!({})).await?;
    let test = field(&deliveries[0], "message");
    assert!(test.starts_with("Arivo · Проверка подключения\nКанал  Электронная почта\nВремя  "));
    assert!(test.ends_with(" UTC\n\nЭто тестовое сообщение. Выберите события для этого канала в «Интеграции → Оповещения»."));
    assert!(!test.contains("fixture-only"));
    assert_eq!(
        deliveries.as_array().unwrap().len(),
        queued.as_array().unwrap().len() + 1
    );
    drop(node);
    drop(db);
    let restored = Store::open(&path)?;
    let node = Node::new(restored, dir.path().into(), None);
    assert_eq!(
        notifications.call(&node, "channels", json!({})).await?,
        current
    );
    let mut replaced = mail;
    replaced["address"] = json!("next@example.test");
    notifications
        .call(
            &node,
            "channel-set",
            json!({"channel":"mail","config":replaced}),
        )
        .await?;
    assert_eq!(
        notifications.call(&node, "channels", json!({})).await?["channels"]["mail"]["language"],
        "en"
    );
    assert!(notifications.call(&node,"channel-set",json!({"channel":"mail","config":{"language":"de","language_revision":saved["language_revision"]}})).await.is_err());
    Ok(())
}

#[tokio::test]
async fn delivery_language_and_identity_are_frozen_until_retention() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("frozen.sqlite");
    let notify = Notifications::default();
    let node = Node::new(Store::open(&path)?, dir.path().into(), None);
    let id = "webhook";
    notify.call(&node,"channel-set",json!({"channel":id,"config":{"enabled":true,"secret":"https://notify.invalid/test","language":"de"}})).await?;
    let revision =
        notify.call(&node, "channels", json!({})).await?["channels"][id]["language_revision"]
            .clone();
    queue(&node.db, id, "local", "Original message".into()).await?;
    notify
        .call(
            &node,
            "test-channel",
            json!({"channel":id,"language_revision":revision}),
        )
        .await?;
    let entries = notify.call(&node, "deliveries", json!({})).await?;
    assert_eq!(entries[0]["language"], "de");
    let original = field(&entries[0], "message");
    assert!(original.starts_with("Arivo · Verbindungstest\nKanal  Webhook\nZeit  "));
    assert!(original.ends_with(" UTC\n\nDies ist eine Testnachricht. Wählen Sie unter „Integrationen → Meldungen“ die Ereignisse für diesen Kanal aus."));
    assert!(entries[1]["language"].is_null());
    let first = entries[0]["id"].as_i64().unwrap();
    node.db
        .run(move |c| {
            c.execute(
                "UPDATE deliveries SET state='failed',tries=3 WHERE id=?",
                [first],
            )?;
            Ok(())
        })
        .await?;
    drop(node);
    let node = Node::new(Store::open(&path)?, dir.path().into(), None);
    notify
        .call(
            &node,
            "channel-set",
            json!({"channel":id,"config":{"language":"en","language_revision":revision}}),
        )
        .await?;
    notify
        .call(&node, "retry-delivery", json!({"channel":id,"id":first}))
        .await?;
    notify
        .call(&node, "test-channel", json!({"channel":id}))
        .await?;
    let latest = notify.call(&node, "deliveries", json!({})).await?;
    assert_eq!(latest.as_array().unwrap().len(), 3);
    assert_eq!(latest[0]["language"], "en");
    let current = field(&latest[0], "message");
    assert!(current.starts_with("Arivo · Connection test\nChannel  Webhook\nTime  "));
    assert!(current.ends_with(" UTC\n\nThis is a test message. Select events for this channel under Integrations → Alerts."));
    assert_eq!(latest[1], entries[0]);
    assert_eq!(latest[2], entries[1]);
    node.db.run(move|c|{
        assert_eq!(c.query_row("SELECT COUNT(*) FROM delivery_text",[],|row| row.get::<_,i64>(0))?,2);
        c.execute("DELETE FROM deliveries WHERE id=?",[first])?;
        assert_eq!(c.query_row("SELECT COUNT(*) FROM delivery_text",[],|row| row.get::<_,i64>(0))?,1);
        c.execute_batch("CREATE TRIGGER reject_locale BEFORE INSERT ON delivery_text BEGIN SELECT RAISE(FAIL,'fixture');END;")?;
        Ok(())
    }).await?;
    assert!(
        notify
            .call(&node, "test-channel", json!({"channel":id}))
            .await
            .is_err()
    );
    let after = notify.call(&node, "deliveries", json!({})).await?;
    assert_eq!(after, json!([latest[0], latest[2]]));
    Ok(())
}

#[tokio::test]
async fn maintenance_reports_freeze_each_language_at_enqueue_and_keep_reviewed_recipients()
-> Result<()> {
    use crate::language::{Msg, Text};
    let root = tempfile::tempdir()?;
    let node = Node::new(
        Store::open(&root.path().join("channels.db"))?,
        root.path().into(),
        None,
    );
    let channels = Notifications::default();
    for (name, secret, tag) in [
        (
            "discord",
            "https://discord.com/api/webhooks/fixture-only",
            "de",
        ),
        ("webhook", "https://notify.invalid/fixture-only", "ru"),
    ] {
        channels
            .call(
                &node,
                "channel-set",
                json!({"channel":name,"config":{"enabled":true,"secret":secret,"language":tag}}),
            )
            .await?;
    }
    let routes = vec!["discord".to_owned(), "webhook".to_owned()];
    channels
        .call(
            &node,
            "rules-set",
            json!({"rules":{"routes":{"summary":routes}}}),
        )
        .await?;
    let (_, hash) = Notifications::care_routes(&node.db, "local", &routes).await?;
    let period = json!(["window", 1, "paused"]);
    let lines = vec![
        Text {
            key: "server.detail.node",
            args: json!({"node":"α {step}","message":Text{key:"server.care.paused",args:json!({"done":1,"total":3})}}),
        },
        Msg("server.care.unconfirmed").presentation(),
    ];
    channels
        .care_report(
            &node.db,
            "local",
            &routes,
            &hash,
            period.clone(),
            lines.clone(),
        )
        .await?;
    let queued = channels.call(&node, "deliveries", json!({})).await?;
    assert_eq!(queued.as_array().unwrap().len(), 2);
    for (route, tag, wording, warning) in [
        (
            "webhook",
            "ru",
            "Обслуживание приостановлено",
            "Команду не повторяем",
        ),
        (
            "discord",
            "de",
            "Wartung pausiert",
            "wiederholt den Befehl nicht",
        ),
    ] {
        let item = queued
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["channel"] == route)
            .unwrap();
        assert_eq!(item["language"], tag);
        let body = field(item, "message");
        assert!(
            body.contains("α {step}") && body.contains(wording) && body.contains(warning),
            "{body}"
        );
    }
    let revision=channels.call(&node,"channels",json!({})).await?["channels"]["discord"]["language_revision"].clone();
    channels
        .call(
            &node,
            "channel-set",
            json!({"channel":"discord","config":{"language":"en","language_revision":revision}}),
        )
        .await?;
    channels
        .care_report(&node.db, "local", &routes, &hash, period, lines.clone())
        .await?;
    assert_eq!(channels.call(&node, "deliveries", json!({})).await?, queued);
    channels
        .care_report(
            &node.db,
            "local",
            &routes,
            &hash,
            json!(["window", 2, "paused"]),
            lines,
        )
        .await?;
    let next = channels.call(&node, "deliveries", json!({})).await?;
    assert_eq!(next.as_array().unwrap().len(), 4);
    assert_eq!(next[1]["language"], "en");
    assert!(field(&next[1], "message").contains("will not repeat"));
    assert_eq!(next[0]["language"], "ru");
    Ok(())
}

pub(super) async fn select_language(
    n: &Notifications,
    node: &Node,
    channel: &str,
    language: &str,
) -> Result<()> {
    let before = n.call(node, "channels", json!({})).await?;
    n.call(
        node,
        "channel-set",
        json!({"channel":channel,"config":{
            "language":language,"language_revision":before["channels"][channel]["language_revision"]
        }}),
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn scheduled_incident_ssh_and_update_messages_use_their_own_recipient_language() -> Result<()>
{
    let d = tempfile::tempdir()?;
    let db = Store::open(&d.path().join("db"))?;
    let node = Node::new(db.clone(), d.path().into(), None);
    let n = Notifications::default();
    db.save("channels",&json!({
        "channels":IDS.into_iter().map(|name|(name.to_owned(),json!({"enabled":true}))).collect::<serde_json::Map<String,Value>>(),
        "rules":{"local":{"routes":{"urgent":IDS,"updates":IDS}}}
    })).await?;
    let expected = [
        ("telegram", "de", "Arivo · Verbindungstest"),
        ("discord", "en", "Arivo · Connection test"),
        ("mail", "ru", "Arivo · Проверка подключения"),
        ("webhook", "de", "Arivo · Verbindungstest"),
    ];
    for (channel, tag, _) in expected {
        select_language(&n, &node, channel, tag).await?;
    }
    let text = crate::language::Msg("delivery.check").presentation();
    for _ in 0..2 {
        n.scheduled(
            &db,
            "local",
            "urgent",
            "fixture".into(),
            json!(1),
            text.clone(),
        )
        .await?;
        n.scheduled(
            &db,
            "local",
            "urgent",
            "lines".into(),
            json!(1),
            vec![text.clone(), Text::literal("{name} · Ü")],
        )
        .await?;
        n.incident(&db, "local", "probe-fixture", true, text.clone(), None)
            .await?;
    }
    db.run(move |db| {
        let tx = db.transaction()?;
        for channel in IDS {
            assert!(enqueue_update(&tx, "local", channel, &text)?);
        }
        let (routes, full) =
            Notifications::enqueue_ssh_localized(&tx, "local", |_, language, _| {
                Ok(vec![SshPacket {
                    text: format!("SSH · {}", text.render(language)),
                    events: 1,
                }])
            })?;
        assert_eq!(routes, IDS);
        assert!(!full);
        tx.commit()?;
        Ok(())
    })
    .await?;
    let result = n.call(&node, "deliveries", json!({})).await?;
    let entries = result.as_array().unwrap();
    assert_eq!(entries.len(), 20);
    for (channel, tag, body) in expected {
        let messages = entries
            .iter()
            .filter(|row| row["channel"] == channel)
            .map(|row| {
                assert_eq!(row["language"], tag);
                field(row, "message").to_owned()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            messages,
            [
                format!("SSH · {body}"),
                body.to_owned(),
                body.to_owned(),
                format!("{body}\n{{name}} · Ü"),
                body.to_owned()
            ]
        );
    }
    select_language(&n, &node, "webhook", "ru").await?;
    assert_eq!(n.call(&node, "deliveries", json!({})).await?, result);
    Ok(())
}

#[tokio::test]
async fn deferred_transitions_never_reuse_an_old_id_or_truncate_a_multibyte_target() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("frozen.sqlite");
    let n = Notifications::default();
    let node = Node::new(Store::open(&path)?, dir.path().into(), None);
    let db = &node.db;
    db.save(
        "channels",
        &json!({"channels":{"mail":{"enabled":true}},
        "rules":{"local":{"routes":{"urgent":["mail"]}}}}),
    )
    .await?;
    select_language(&n, &node, "mail", "de").await?;
    db.run(|db| {
        for _ in 0..64 {
            enqueue(db, "mail", "local", "pending", false)?;
        }
        Ok(())
    })
    .await?;
    let target = format!("{} · node-41", "⚠️🔒Ёöß<&>{x}".repeat(404));
    let outage = Text {
        key: "delivery.offline",
        args: json!({"server":target}),
    };
    let recovery = Text {
        key: "delivery.online",
        args: json!({"server":target}),
    };
    n.incident(db, "local", "link", true, outage.clone(), None)
        .await?;
    n.incident(db, "local", "link", false, recovery, None)
        .await?;
    let before = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(before[0]["state"], "deferred");
    assert_eq!(before[0]["language"], "de");
    assert!(field(&before[0], "message").contains(&target));
    select_language(&n, &node, "mail", "ru").await?;
    n.incident(db, "local", "link", true, outage, None).await?;
    drop(node);
    let node = Node::new(Store::open(&path)?, dir.path().into(), None);
    let rows = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(rows[0]["state"], "deferred");
    assert_eq!(rows[0]["language"], "ru");
    assert_ne!(rows[0]["id"], before[0]["id"]);
    assert!(field(&rows[0], "message").contains(&target));
    assert!(field(&rows[0], "message").contains("состояние менялось"));
    let mut superseded = before[0].clone();
    superseded["state"] = json!("cancelled");
    assert_eq!(rows[1], superseded);
    assert_eq!(rows[2], before[1]);
    select_language(&n, &node, "mail", "en").await?;
    node.db
        .run(|db| {
            db.execute(
                "UPDATE deliveries SET state='sent' WHERE state='waiting'",
                [],
            )?;
            incidents::promote(db, "mail")?;
            db.execute(
                "UPDATE deliveries SET state='failed' WHERE state='waiting'",
                [],
            )?;
            incidents::promote(db, "mail")
        })
        .await?;
    let latest = n.call(&node, "deliveries", json!({})).await?;
    assert_eq!(latest[0]["language"], "ru");
    assert_eq!(
        latest[0]["message"],
        format!(
            "Доставка предыдущего оповещения не подтверждена. {}",
            field(&rows[0], "message")
        )
    );
    assert_eq!(latest[2]["message"], rows[2]["message"]);
    Ok(())
}

#[tokio::test]
async fn daily_report_and_journal_render_separately_and_leave_raw_evidence_intact() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    let node = Node::new(db.clone(), dir.path().into(), None);
    let n = Notifications::default();
    db.save("channels",&json!({"channels":{"mail":{"enabled":true},"telegram":{"enabled":true},"webhook":{"enabled":true}},
        "rules":{"local":{"routes":{"urgent":["mail","telegram","webhook"],"summary":["mail","telegram","webhook"]}}}})).await?;
    select_language(&n, &node, "mail", "ru").await?;
    select_language(&n, &node, "telegram", "de").await?;
    let mut sample = super::channels::sample(now());
    sample.usage.cpu = Some(12.5);
    sample.usage.ram = Some(1 << 30);
    sample.host.total = 2 << 30;
    let host = "Köln · Ж🔐 {target}";
    let view = json!({"name":host,"snapshot":sample});
    crate::language::resolve("panel", "ru")
        .scope(n.summary_now(&db, "local", &view, 47, true))
        .await?;
    let event = db.events(Some("schedule".into()), 1).await?.remove(0);
    assert_eq!(event["presentation"]["key"], "server.report.status");
    assert!(field(&event, "message").contains("Processor · 12.5%"));
    let (after, routes) = event_cursors(&db, "local").await?.pop_first().unwrap();
    let id = after.unwrap() + 1;
    let page = json!({"id":id,"kind":"error","target":"git:prod","outcome":"failed","message":"original",
        "presentation":{"key":"server.report.recovery","args":{}},
        "reason":"raw failure","labels":{"reason":"server.broker.install"},
        "display":{"message":"untrusted translation","reason":"untrusted translation"}});
    deliver_events(&db, "local", host, after, routes, vec![page]).await?;
    let rows = n.call(&node, "deliveries", json!({})).await?;
    let entries = rows.as_array().unwrap();
    assert_eq!(entries.len(), 6);
    for (channel, tag, cpu, ram, reason, original) in [
        (
            "telegram",
            "de",
            "Prozessor · 12,5 %",
            "1 GiB von 2 GiB",
            "Installieren Sie",
            "Original",
        ),
        (
            "mail",
            "ru",
            "Процессор · 12,5%",
            "1 ГиБ из 2 ГиБ",
            "Установите локальный",
            "Исход",
        ),
        (
            "webhook",
            "en",
            "Processor · 12.5%",
            "1 GiB of 2 GiB",
            "Install the local",
            "Original",
        ),
    ] {
        let messages = entries
            .iter()
            .filter(|row| row["channel"] == channel)
            .collect::<Vec<_>>();
        assert_eq!(messages.len(), 2);
        for row in &messages {
            assert_eq!(row["language"], tag);
            assert!(field(row, "message").contains(host), "{row}");
        }
        let alert = field(messages[0], "message");
        assert_eq!(messages[0]["event_id"], id);
        assert!(
            alert.contains(reason) && alert.contains("git:prod") && alert.contains(original),
            "{alert}"
        );
        assert!(!alert.contains("untrusted") && !alert.contains("raw failure"));
        let summary = field(messages[1], "message");
        assert!(summary.contains(cpu) && summary.contains(ram), "{summary}");
    }
    Ok(())
}
