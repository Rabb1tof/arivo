use super::*;
use anyhow::Context;
use std::cell::RefCell;
use std::fs;

fn outline_fixture(root: &Path, port: u16) -> Result<Deployment> {
    let source = crate::templates::source("outline")?;
    let mut item = Deployment {
        config: serde_json::from_value(
            json!({"project":"office","instance":"prod","service":"app","method":"compose",
            "template":"outline","source":"templates/outline/compose.yaml","template_hash":digest(source),
            "ports":crate::templates::get("outline")?.ports,"env":{"PUBLIC_HOST":"office.example.org","SB_API_PREFIX":"opaquePrefixOnlyForTest"}}),
        )?,
        runtime: crate::deploy::Runtime {
            release: "b".repeat(32),
            running: true,
            primary: Some("docker:office-app-1".into()),
            targets: vec!["docker:office-app-1".into()],
            ..Default::default()
        },
    };
    item.config.ports[2].host = port;
    let dir = runtime::control_dir(root, &item);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("template.yaml"), source)?;
    fs::write(
        dir.join("compose-images.json"),
        json!({"app":format!("sha256:{}","a".repeat(64))}).to_string(),
    )?;
    crate::templates::outline_identity(root, &mut item)?;
    runtime::save(root, &item)?;
    Ok(item)
}

#[tokio::test]
async fn provider_must_be_the_actual_template_primary_image_and_private_listener() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut item = outline_fixture(root, 19091)?;
    let (container, pin) = instance::trusted(root, &item, &item.runtime.release)?;
    let owner = item.config.runtime();
    let mut view = json!({"name":"/office-app-1","image":pin,"id":"d".repeat(64),"running":true,"paused":false,"restarting":false,
       "network":format!("{owner}_default"),"instance":owner,"service":"app","project":owner,"privileged":false,
       "release":"b".repeat(12),"ports":{"9091/tcp":[{"HostIp":"127.0.0.1","HostPort":"19091"}]},
       "mounts":[{"Type":"volume","Name":format!("{owner}_state"),"Destination":"/state"}]});
    let target = instance::checked(root, &item, container, &pin, &view)?;
    assert_eq!(target.endpoint, "office.example.org:18388");
    assert!(target.local);
    for (field, val) in [
        ("instance", json!("foreign")),
        ("image", json!("sha256:replaced")),
        ("running", json!(false)),
        ("project", json!("other")),
        ("service", json!("other")),
        ("release", json!("stale")),
        ("privileged", json!(true)),
        ("network", json!("host")),
        ("mounts", json!([])),
        (
            "ports",
            json!({"9091/tcp":[{"HostIp":"0.0.0.0","HostPort":"19091"}]}),
        ),
    ] {
        let mut bad = view.clone();
        bad[field] = val;
        assert!(instance::checked(root, &item, container, &pin, &bad).is_err());
    }
    let request = json!({"id":"office:prod"});
    assert!(
        executor(root, "client-list", "wrong", &request)
            .await
            .is_err()
    );
    item.config.template_hash.clear();
    assert!(instance::trusted(root, &item, &item.runtime.release).is_err());
    let mut other = item.clone();
    other.config.template = "headscale".into();
    other.config.port = 8080;
    other.config.domains = vec!["office.example.org".into()];
    other.config.ports.clear();
    let dir = runtime::control_dir(root, &other);
    crate::network_templates::write_config(&dir, &other.config)?;
    let path = dir.join("headscale.yaml");
    view["ports"] = json!({"8080/tcp":null});
    view["mounts"] = json!([{"Type":"volume","Name":format!("{owner}_data"),"Destination":"/var/lib/headscale"},
        {"Type":"bind","Source":path,"Destination":"/etc/headscale/config.yaml","RW":false}]);
    let check = |v: &Value| instance::checked(root, &other, "office-app-1", &pin, v);
    assert_eq!(check(&view)?.endpoint, "https://office.example.org");
    for (field, bad) in [
        ("RW", json!(true)),
        ("Type", json!("volume")),
        ("Source", json!("/foreign/headscale.yaml")),
        ("Destination", json!("/other")),
    ] {
        let mut changed = view.clone();
        changed["mounts"][1][field] = bad;
        assert!(check(&changed).is_err());
    }
    let mut published = view.clone();
    published["ports"]["8080/tcp"] = json!([{"HostIp":"0.0.0.0","HostPort":"8080"}]);
    assert!(check(&published).is_err());
    let mut missing = view.clone();
    missing["mounts"].as_array_mut().unwrap().pop();
    assert!(check(&missing).is_err());
    crate::util::write_atomic(&path, "server_url: https://other.example.org", 0o444)?;
    assert!(check(&view).is_err());
    Ok(())
}

#[test]
fn saturated_catalog_keeps_read_and_revoke_but_refuses_new_entries() -> Result<()> {
    let mut list = Inventory::default();
    let provider = instance::Service {
        provider: "outline".into(),
        container: "a".repeat(64),
        endpoint: "vpn.example:18388".into(),
        local: false,
        release: "c".repeat(32),
    };
    let create = Request::parse(
        "client-plan",
        &json!({"id":"office:prod","action":"issue-key","name":"Office"}),
    )?;
    for i in 0..1025 {
        list.entries
            .push(Entry::new("key", &i.to_string(), "Viewer", "revoke-key"));
        if i >= 1022 {
            list.validate()?;
            assert_eq!(list.review(&provider, &create).is_ok(), i == 1022);
            let page = list.page("office:prod", &provider, 0)?;
            assert_eq!(page["capacity_reached"], i >= 1023);
            assert_eq!(page["next_offset"], CLIENT_PAGE);
        }
    }
    let tail = list.page("office:prod", &provider, 1024)?;
    assert_eq!(tail["entries"].as_array().unwrap().len(), 1);
    assert!(tail["next_offset"].is_null());
    let revoke = Request::parse(
        "client-plan",
        &json!({"id":"office:prod","action":"revoke-key","target":tail["entries"][0]["target"]}),
    )?;
    assert!(list.review(&provider, &revoke).is_ok());
    let mut aged = create;
    aged.prepared = Some(now() - 840);
    let fresh = Inventory::default().review(&provider, &aged)?;
    assert!(
        fresh["valid_for"]
            .as_i64()
            .is_some_and(|n| (1..=60).contains(&n))
    );
    aged.prepared = Some(now() - 900);
    assert!(Inventory::default().review(&provider, &aged).is_err());
    Ok(())
}

#[test]
fn plans_bind_service_client_and_revision_without_credentials() -> Result<()> {
    let mut list = Inventory::default();
    let mut service = instance::Service {
        provider: "outline".into(),
        container: "a".repeat(64),
        endpoint: "office.example.org:18388".into(),
        local: false,
        release: "b".repeat(32),
    };
    let base = json!({"id":"office:prod","action":"issue-key","name":"Office"});
    for k in [
        "password",
        "accessUrl",
        "apiUrl",
        "command",
        "key",
        "token",
        "prefix",
        "container",
        "release",
    ] {
        let mut request = base.clone();
        request[k] = json!("must-not-leak");
        let err = Request::parse("client-plan", &request)
            .err()
            .unwrap()
            .to_string();
        assert!(!err.contains("must-not-leak"));
    }
    for bad in [
        "",
        "hskey-auth-123",
        "ss://test",
        "https://example.org",
        "x:y",
    ] {
        let mut request = base.clone();
        request["name"] = json!(bad);
        assert!(Request::parse("client-plan", &request).is_err());
    }
    let mut request = Request::parse("client-plan", &base)?;
    let plan = list.review(&service, &request)?;
    let mut approval = base;
    approval["confirm"] = json!(true);
    approval["prepared"] = plan["prepared"].clone();
    approval["plan"] = plan["plan"].clone();
    confirm("client-issue", &approval, &plan)?;
    assert!(confirm("client-revoke", &approval, &plan).is_err());
    request.prepared = plan["prepared"].as_i64();
    service.release = "d".repeat(32);
    assert!(confirm("client-issue", &approval, &list.review(&service, &request)?).is_err());
    request.prepared = Some(now() - 901);
    assert!(list.review(&service, &request).is_err());
    request.prepared = None;
    list.entries
        .push(Entry::new("key", "1", "Office", "revoke-key"));
    assert!(list.review(&service, &request).is_err());
    request.action = "revoke-key".into();
    request.name.clear();
    request.target = list.entries[0].target.clone();
    let preview = list.review(&service, &request)?;
    list.entries[0].revision = "changed".into();
    assert_ne!(preview["plan"], list.review(&service, &request)?["plan"]);
    list.entries.push(list.entries[0].clone());
    assert!(list.validate().is_err());
    Ok(())
}

#[tokio::test]
async fn outline_uses_pinned_loopback_tls_and_verifies_new_and_revoked_keys() -> Result<()> {
    use axum::{Json, Router, http::StatusCode, routing::get};
    use std::sync::{Arc, Mutex};

    let tmp = tempfile::tempdir()?;
    let local = std::net::TcpListener::bind("127.0.0.1:0")?;
    local.set_nonblocking(true)?;
    let port = local.local_addr()?.port();
    let mut item = outline_fixture(tmp.path(), port)?;
    let dir = runtime::control_dir(tmp.path(), &item);
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
        fs::read(dir.join("outline.crt"))?,
        fs::read(dir.join("outline.key"))?,
    )
    .await?;
    let rows = Arc::new(Mutex::new(Vec::<Value>::new()));
    let listing = rows.clone();
    let create = rows.clone();
    let delete = rows.clone();
    let app=Router::new()
        .route("/opaquePrefixOnlyForTest/server",get(||async{
            Json(json!({"portForNewAccessKeys":18388,"hostnameForAccessKeys":"office.example.org"}))
        }))
        .route("/opaquePrefixOnlyForTest/access-keys",get(move||{
            let rows=listing.clone();async move{Json(json!({"accessKeys":*rows.lock().unwrap()}))}
        }).post(move|Json(data):Json<Value>|{
            let rows=create.clone();async move{
                let row=json!({"id":"1","name":data["name"],"port":18388,
                    "password":"dummy-credential","accessUrl":"ss://dummy@office.example.org:18388/?outline=1"});
                rows.lock().unwrap().push(row.clone());
                (StatusCode::CREATED,Json(row))
            }
        }))
        .route("/opaquePrefixOnlyForTest/access-keys/1",axum::routing::delete(move||{
            let rows=delete.clone();async move{rows.lock().unwrap().clear();StatusCode::NO_CONTENT}
        }))
        .fallback(||async{(StatusCode::BAD_REQUEST,"dummy-credential")});
    let worker =
        tokio::spawn(axum_server::from_tcp_rustls(local, tls)?.serve(app.into_make_service()));
    let server = outline::Server::connect(tmp.path(), &item)?;
    let empty = server.list().await?;
    assert!(empty.entries.is_empty() && empty.issue_blocked.is_none());
    let issue = Request::parse(
        "client-issue",
        &json!({"id":"office:prod","action":"issue-key","name":"Example"}),
    )?;
    let key = server.apply(&empty, &issue).await?.context("no key")?;
    assert!(key.0.starts_with("ss://"));
    let current = server.list().await?;
    assert_eq!(current.entries.len(), 1);
    let public = serde_json::to_string(&current.entries)?;
    assert!(
        !public.contains("dummy")
            && !public.contains("accessUrl")
            && !public.contains("opaquePrefix")
    );
    let revoke = Request::parse(
        "client-revoke",
        &json!({"id":"office:prod","action":"revoke-key","target":current.entries[0].target}),
    )?;
    assert!(server.apply(&current, &revoke).await?.is_none());
    assert!(server.list().await?.entries.is_empty());
    item.config
        .env
        .insert("SB_API_PREFIX".into(), "differentPrefixForTest".into());
    let wrong = outline::Server::connect(tmp.path(), &item)?;
    let err = wrong.list().await.err().unwrap();
    assert!(
        !format!("{err:?}").contains("differentPrefix") && !format!("{err:?}").contains("dummy")
    );
    let other = tempfile::tempdir()?;
    let bad_cert = outline_fixture(other.path(), port)?;
    assert!(
        outline::Server::connect(other.path(), &bad_cert)?
            .list()
            .await
            .is_err()
    );
    item.runtime.outline_fingerprint = "e".repeat(64);
    assert!(outline::Server::connect(tmp.path(), &item).is_err());
    worker.abort();
    Ok(())
}

struct LocalCli {
    users: RefCell<Vec<Value>>,
    keys: RefCell<Vec<Value>>,
    nodes: RefCell<Vec<Value>>,
    args: RefCell<Vec<Vec<String>>>,
}

impl LocalCli {
    async fn run(&self, args: &[&str]) -> Result<Value> {
        self.args
            .borrow_mut()
            .push(args.iter().map(|s| s.to_string()).collect());
        match args {
            ["users", "list"] => Ok(json!(*self.users.borrow())),
            ["preauthkeys", "list"] => Ok(json!(*self.keys.borrow())),
            ["nodes", "list"] => Ok(json!(*self.nodes.borrow())),
            ["users", "create", "support"] => {
                let user = json!({"id":4,"name":"support"});
                self.users.borrow_mut().push(user.clone());
                Ok(user)
            }
            [
                "preauthkeys",
                "create",
                "--user",
                "4",
                "--expiration",
                "10m",
            ] => {
                let row = json!({"user":{"id":"4","name":"support"},"id":"12","key":"hskey-auth-dummy-prefix-credential",
                    "expiration":{"seconds":now()+600}});
                self.keys.borrow_mut().push(row.clone());
                Ok(row)
            }
            ["preauthkeys", "expire", "--id", "12"] => {
                self.keys.borrow_mut()[0]["expiration"] = json!({"seconds":now()-1});
                Ok(json!({}))
            }
            ["nodes", "expire", "--identifier", "7"] => {
                self.nodes.borrow_mut()[0]["expiry"] = json!({"seconds":now()-1});
                Ok(json!({}))
            }
            _ => bail!("unexpected CLI invocation"),
        }
    }
}

#[tokio::test]
async fn headscale_never_puts_invitations_in_arguments_and_treats_nodes_separately() -> Result<()> {
    let fixture = LocalCli {
        users: RefCell::new(vec![]),
        keys: RefCell::new(vec![]),
        args: RefCell::new(vec![]),
        nodes: RefCell::new(vec![
            json!({"id":7,"given_name":"workstation","user":{"id":4,"name":"support"},
        "expiry":"2038-05-01T10:00:00Z","online":true,"machine_key":"sensitive-machine-key",
        "pre_auth_key":{"key":"sensitive-invitation"}}),
        ]),
    };
    let service = instance::Service {
        provider: "headscale".into(),
        container: "a".repeat(64),
        endpoint: "https://h.example.org".into(),
        local: false,
        release: "b".repeat(32),
    };
    let cli = headscale::Cli {
        container: &service.container,
        execute: async |cmd: &mut tokio::process::Command,
                        secs: u64,
                        cap: usize|
               -> Result<Vec<u8>> {
            assert_eq!(cmd.as_std().get_program(), "/usr/bin/docker");
            assert!(secs <= 6 && cap <= 1024 * 1024);
            let argv = cmd
                .as_std()
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                &argv[..7],
                [
                    "exec",
                    &service.container,
                    "/ko-app/headscale",
                    "--config",
                    "/etc/headscale/config.yaml",
                    "--output",
                    "json"
                ]
            );
            Ok(serde_json::to_vec(&fixture.run(&argv[7..]).await?)?)
        },
    };
    let initial = cli.list().await?;
    let create = Request::parse(
        "client-user",
        &json!({"id":"office:prod","action":"add-user","name":"support"}),
    )?;
    assert_eq!(
        initial.review(&service, &create)?["operation"],
        "client-user"
    );
    cli.apply(&initial, &create).await?;
    let users = cli.list().await?;
    let invite = Request::parse(
        "client-issue",
        &json!({"id":"office:prod","action":"invite","target":users.entries[0].target}),
    )?;
    assert_eq!(
        users.review(&service, &invite)?["operation"],
        "client-issue"
    );
    let issued = cli.apply(&users, &invite).await?.context("no invitation")?;
    assert!(issued.0.starts_with("hskey-auth-"));
    let current = cli.list().await?;
    let key = &current.entries[1];
    let node = &current.entries[2];
    let public = serde_json::to_string(&current.entries)?;
    assert!(!public.contains("hskey-auth-") && !public.contains("sensitive"));
    let expire = Request::parse(
        "client-revoke",
        &json!({"id":"office:prod","action":"expire-invite","target":key.target}),
    )?;
    let disconnect = Request::parse(
        "client-revoke",
        &json!({"id":"office:prod","action":"disconnect","target":node.target}),
    )?;
    assert_ne!(
        current.review(&service, &expire)?["impact"],
        current.review(&service, &disconnect)?["impact"]
    );
    cli.apply(&current, &expire).await?;
    let next = cli.list().await?;
    assert_eq!(next.entries[1].state, "expired");
    assert_eq!(next.entries[2].state, "online");
    assert!(next.review(&service, &expire).is_err());
    cli.apply(&next, &disconnect).await?;
    let final_list = cli.list().await?;
    assert_eq!(final_list.entries[2].state, "expired");
    assert!(final_list.review(&service, &disconnect).is_err());
    assert!(!serde_json::to_string(&*fixture.args.borrow())?.contains("hskey-auth"));
    fixture.keys.borrow_mut()[0]["used"] = json!(true);
    assert_eq!(cli.list().await?.entries[1].state, "used");
    fixture.nodes.borrow_mut().push(json!({"error":"broken"}));
    assert!(cli.list().await.is_err());
    Ok(())
}

#[tokio::test]
async fn entry_labels_preserve_v1_revisions_user_names_and_approval_evidence() -> Result<()> {
    let service = instance::Service {
        provider: "headscale".into(),
        container: "a".repeat(64),
        endpoint: "https://hs.example.test".into(),
        local: false,
        release: "f".repeat(32),
    };
    let named = "Без имени пользователя";
    let key = "synthetic-key-for-revision";
    let list = headscale::parse(
        &json!([]),
        &json!([
            {"id":41,"key":key,"user":{"id":7,"name":named}},
            {"id":42,"reusable":true,"key":key,"user":{"id":7}},
        ]),
        &json!([]),
    )?;
    let target = list.entries[0].target.clone();
    let at = now();
    let raw = json!({"id":"team:prod","prepared":at,"action":"expire-invite","target":target});
    let request = Request::parse("client-plan", &raw)?;
    let mut revision = Vec::new();
    for (id, multiple, scope) in [(41, false, "Одно устройство"), (42, true, "Многоразовое")]
    {
        let selector = digest(format!("invite/{id}"));
        let stamp = digest(serde_json::to_vec(&json!([
            7, null, key, null, multiple, null
        ]))?);
        revision.push((
            selector,
            format!("№ {id}"),
            format!("Без имени пользователя · {scope}"),
            stamp,
            None::<i64>,
            "expire-invite",
        ));
    }
    revision.sort();
    let expected = digest(serde_json::to_vec(&(
        &service,
        "team:prod",
        "expire-invite",
        &target,
        "",
        at,
        &revision,
    ))?);
    let mut approval = raw;
    approval["confirm"] = json!(true);
    approval["plan"] = json!(expected);
    let original = list.review(&service, &request)?;
    assert_eq!(original["plan"], expected);
    assert_eq!(original["title"], "Отозвать приглашение Headscale");
    assert_eq!(
        original["recipient"],
        format!("№ 41 · {named} · Одно устройство")
    );
    let mut labels = crate::review_text::ReviewText::default();
    review_labels(&original, &mut labels);
    let evidence = json!({"Действие":original["title"],"Получатель":original["recipient"],"Последствия":original["impact"]});
    for (tag, verb, scope, anon, effect) in [
        (
            "en",
            "Revoke a Headscale invitation",
            "One device",
            "No username · Reusable",
            "stay connected",
        ),
        (
            "de",
            "Headscale-Einladung widerrufen",
            "Ein Gerät",
            "Kein Benutzername · Mehrfach verwendbar",
            "bleiben verbunden",
        ),
        (
            "ru",
            "Отозвать приглашение Headscale",
            "Одно устройство",
            "Без имени пользователя · Многоразовое",
            "останутся подключёнными",
        ),
    ] {
        crate::language::resolve("panel", tag)
            .scope(async {
                let mut rows = list.page("team:prod", &service, 0)?;
                present("client-list", &mut rows);
                assert_eq!(
                    rows["entries"][0]["display"]["subject"],
                    format!("{named} · {scope}")
                );
                assert_eq!(rows["entries"][1]["display"]["subject"], anon);
                assert_eq!(rows["entries"][0]["title"], "№ 41");
                assert_eq!(rows["entries"][0]["target"], target);
                let mut proposal = list.review(&service, &request)?;
                present("client-plan", &mut proposal);
                confirm("client-revoke", &approval, &proposal)?;
                assert_eq!(proposal["plan"], expected);
                for name in [
                    "provider",
                    "title",
                    "impact",
                    "recipient",
                    "endpoint",
                    "prepared",
                    "operation",
                    "action",
                ] {
                    assert_eq!(proposal[name], original[name]);
                }
                assert_eq!(proposal["display"]["title"], verb);
                assert_eq!(
                    proposal["display"]["recipient"],
                    format!("№ 41 · {named} · {scope}")
                );
                assert!(field(&proposal["display"], "impact").contains(effect));
                let summary = labels.show(&evidence);
                for (field, key) in [
                    ("Действие", "title"),
                    ("Получатель", "recipient"),
                    ("Последствия", "impact"),
                ] {
                    assert_eq!(summary[field]["value"], proposal["display"][key]);
                }
                assert!(!json!([rows, proposal, summary]).to_string().contains(key));
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    let mut tampered = original;
    tampered["labels"]["recipient"]["args"]["target"] = json!("different person");
    present("client-plan", &mut tampered);
    assert!(tampered["display"]["recipient"].is_null());
    assert_eq!(tampered["recipient"], evidence["Получатель"]);
    Ok(())
}

#[tokio::test]
async fn capacity_precedes_endpoint_mismatch_and_neither_blocks_revocation() -> Result<()> {
    let service = instance::Service {
        provider: "outline".into(),
        container: "a".repeat(64),
        endpoint: "example.test:18388".into(),
        local: false,
        release: "f".repeat(32),
    };
    let mut inventory = Inventory {
        issue_blocked: Some(ENDPOINT),
        ..Default::default()
    };
    let issue = Request::parse(
        "client-plan",
        &json!({"id":"team:prod","action":"issue-key","name":"Phone"}),
    )?;
    for (index, reason) in [(1, ENDPOINT), (CAPACITY, FULL)] {
        while inventory.entries.len() < index {
            inventory.entries.push(Entry::new(
                "key",
                &inventory.entries.len().to_string(),
                "Device",
                "revoke-key",
            ));
        }
        let revoke = Request::parse(
            "client-plan",
            &json!({"id":"team:prod","action":"revoke-key","target":inventory.entries[0].target}),
        )?;
        let error = inventory.review(&service, &issue).unwrap_err();
        assert_eq!(crate::problem::presentation(&error).unwrap().key, reason.0);
        for tag in ["en", "ru", "de"] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let mut page = inventory.page("team:prod", &service, 0)?;
                    present("client-list", &mut page);
                    assert_eq!(page["issue_allowed"], false);
                    assert_eq!(page["capacity_reached"], index == CAPACITY);
                    assert_eq!(page["display"]["issue_blocked"], reason.to_string());
                    assert_eq!(error.to_string(), reason.to_string());
                    assert_eq!(
                        inventory.review(&service, &revoke)?["operation"],
                        "client-revoke"
                    );
                    Ok::<_, anyhow::Error>(())
                })
                .await?;
        }
    }
    Ok(())
}

#[test]
fn public_error_contract_survives_executor_transport_without_private_causes() -> Result<()> {
    let request = json!({"id":"office:prod","password":"private-fixture"});
    let err = Request::parse("client-list", &request).err().unwrap();
    let replies = crate::problem::executor_reply(&err);
    assert_eq!(replies["presentation"]["key"], INVALID.0, "{replies}");
    assert!(!replies.to_string().contains("private-fixture"));
    let root = tempfile::tempdir()?;
    let item = outline_fixture(root.path(), 19091)?;
    let dir = runtime::control_dir(root.path(), &item);
    fs::remove_file(dir.join("template.yaml"))?;
    let err = instance::trusted(root.path(), &item, &item.runtime.release)
        .err()
        .unwrap();
    let reply = crate::problem::executor_reply(&err);
    assert_eq!(reply["presentation"]["key"], UNTRUSTED.0, "{reply}");
    assert!(!reply.to_string().contains("template.yaml"));
    let cause = crate::problem::from_executor(&reply).unwrap();
    let info = crate::problem::presentation(&cause).unwrap();
    assert_eq!(info.key, UNTRUSTED.0);
    for (tag, word) in [("de", "Vorlage"), ("ru", "шаблон"), ("en", "template")] {
        assert!(
            info.render(crate::language::resolve("panel", tag))
                .contains(word)
        );
    }
    Ok(())
}
