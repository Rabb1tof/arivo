//! Only in-memory directory data and synthetic executor acknowledgements.
use super::*;

fn grant(member: Option<Uuid>, login: &str) -> Grant {
    Grant {
        member,
        owner: login.into(),
        origin: "https://panel.test".into(),
        key: String::new(),
        expires: now() + 120,
        revoked: tokio::sync::watch::channel(false).1,
    }
}
fn example(seed: u8) -> Result<(String, String)> {
    let public = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]).verifying_key();
    let mut buffer = Vec::new();
    for field in [b"ssh-ed25519".as_slice(), public.as_bytes()] {
        buffer.extend_from_slice(&(field.len() as u32).to_be_bytes());
        buffer.extend_from_slice(field);
    }
    public_key(&format!(
        "ssh-ed25519 {} ignored-comment",
        STANDARD.encode(buffer)
    ))
}
async fn add(db: &Store, g: &Grant, seed: u8) -> Result<Value> {
    let (key, fingerprint) = example(seed)?;
    panel(db,g,g.member.is_none(),json!({"action":"save","key":key,"name":format!("Laptop {seed}"),"fingerprint":fingerprint})).await
}

fn apply(identity: &Value) -> Value {
    json!({"request_id":Uuid::new_v4(),"action":"grant","user":"deployer","recovery":"backup",
        "identity_id":identity["id"],"identity_fingerprint":identity["fingerprint"],"name":identity["name"],
        "expires":now()+3600,"sources":[],"prepared":now(),"plan":"reviewed","verified_access":true,"confirm":true})
}

fn applied(request: &Value, key: &Value, id: Uuid) -> Value {
    json!({"user":"deployer","uid":1501,"id":id,"action":request["action"],
        "name":request["name"],"expires":request["expires"],"assignment":request["assignment"],
        "fingerprint":key["fingerprint"],"applied":true})
}

#[tokio::test]
async fn profile_keys_belong_to_one_member_but_assignments_outlive_profile_and_target() -> Result<()>
{
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let id = Uuid::new_v4();
    db.save(
        &format!("member:{id}"),
        &json!({"id":id,"name":"alex","role":"operator","password":"fixture"}),
    )
    .await?;
    let actor = grant(Some(id), "alex");
    let owner = grant(None, "owner");
    let key = add(&db, &actor, 1).await?;
    assert!(key.get("key").is_none());
    assert!(add(&db, &actor, 1).await.is_err());
    let remove = json!({"action":"remove","id":key["id"],"fingerprint":key["fingerprint"]});
    assert!(panel(&db, &owner, true, remove.clone()).await.is_err());
    assert!(
        panel(&db, &actor, false, json!({"action":"assignments"}))
            .await
            .is_err()
    );
    assert!(
        panel(&db, &actor, true, json!({"action":"assignments"}))
            .await
            .is_err()
    );
    let nodes = ["local", "remote"];
    db.save("device:remote", &json!({"id":"remote"})).await?;
    for node in nodes {
        let mut data = apply(&key);
        let mut plan = data.clone();
        assert!(
            prepare(&db, node, "ssh-key-plan", &mut plan)
                .await?
                .is_none()
        );
        assert_eq!(plan["key"], example(1)?.0);
        let attempt = prepare(&db, node, "ssh-key-apply", &mut data).await?;
        assert_eq!(data["assignment"], key["id"]);
        let reply = applied(&data, &key, Uuid::new_v4());
        finish(&db, attempt, Some(&reply)).await?;
    }
    panel(&db, &actor, false, remove).await?;
    let personal = panel(&db, &actor, false, json!({"action":"list"})).await?;
    assert_eq!(personal["keys"], json!([]));
    assert_eq!(personal["assignments"].as_array().unwrap().len(), 2);
    assert!(
        prepare(&db, "local", "ssh-key-plan", &mut apply(&key))
            .await
            .is_err()
    );
    db.delete(&format!("member:{id}")).await?;
    db.delete("device:remote").await?;
    let stale = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    let assignments = stale["assignments"].as_array().unwrap();
    assert!(
        assignments
            .iter()
            .all(|v| v["member"] == json!(id) && v["member_missing"] == true)
    );
    assert_eq!(
        assignments
            .iter()
            .filter(|v| v["node_missing"] == true)
            .count(),
        1
    );
    assert!(
        panel(&db, &actor, false, json!({"action":"list"}))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn renaming_a_member_updates_labels_and_never_transfers_saved_keys_to_the_new_login_holder()
-> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let owner = grant(None, "owner");
    let id = Uuid::new_v4();
    let member = format!("member:{id}");
    let profile =
        |id: Uuid, name: &str| json!({"id":id,"name":name,"role":"operator","password":"fixture"});
    db.save(&member, &profile(id, "jules")).await?;
    let previous = grant(Some(id), "jules");
    let key = add(&db, &previous, 9).await?;
    let mut request = apply(&key);
    let attempt = prepare(&db, "local", "ssh-key-apply", &mut request).await?;
    let reply = applied(&request, &key, Uuid::new_v4());
    finish(&db, attempt, Some(&reply)).await?;
    db.save(&member, &profile(id, "jane")).await?;
    let other = Uuid::new_v4();
    db.save(&format!("member:{other}"), &profile(other, "jules"))
        .await?;
    let profile = json!({"action":"list"});
    assert!(panel(&db, &previous, false, profile.clone()).await.is_err());
    let fresh = panel(&db, &grant(Some(other), "jules"), false, profile.clone()).await?;
    assert_eq!(fresh["keys"], json!([]));
    assert_eq!(fresh["assignments"], json!([]));
    let current = panel(&db, &grant(Some(id), "jane"), false, profile).await?;
    assert_eq!(current["keys"][0]["login"], "jane");
    assert_eq!(current["assignments"][0]["login"], "jane");
    let options = json!({"action":"options","node":"local","user":"deployer"});
    let choices = panel(&db, &owner, true, options.clone()).await?;
    assert_eq!(choices["keys"][0]["login"], "jane");
    assert_eq!(choices["keys"][0]["member"], json!(id));
    db.delete(&member).await?;
    assert_eq!(panel(&db, &owner, true, options).await?["keys"], json!([]));
    let remaining = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    assert_eq!(remaining["assignments"][0]["member"], json!(id));
    assert_eq!(remaining["assignments"][0]["member_missing"], true);
    Ok(())
}

#[tokio::test]
async fn one_invite_accepts_only_one_submission_and_needs_a_separate_owner_decision() -> Result<()>
{
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let owner = grant(None, "owner");
    let invite = json!({"action":"invite","node":"local","user":"deployer","name":"Support"});
    let options = json!({"action":"options","node":"local","user":"deployer"});
    let entry = panel(&db, &owner, true, invite.clone()).await?;
    let inspected = offer(&db, json!({"action":"inspect","token":entry["token"]})).await?;
    assert_eq!(inspected["user"], "deployer");
    assert_eq!(
        panel(&db, &owner, true, options.clone()).await?["keys"],
        json!([])
    );
    let (key, fp) = example(2)?;
    let submit = json!({"action":"submit","token":entry["token"],"key":key,"fingerprint":fp});
    let mut wrong = submit.clone();
    wrong["fingerprint"] = json!("changed");
    assert!(offer(&db, wrong).await.is_err());
    let (first, second) = tokio::join!(offer(&db, submit.clone()), offer(&db, submit.clone()));
    assert_ne!(first.is_ok(), second.is_ok());
    assert!(offer(&db, submit.clone()).await.is_err());
    let waiting = panel(&db, &owner, true, json!({"action":"invitations"})).await?;
    assert_eq!(waiting["invitations"][0]["submitted"], true);
    assert!(waiting["invitations"][0].get("key").is_none());
    let choice = &panel(&db, &owner, true, options).await?["keys"][0];
    assert_eq!(choice["fingerprint"], fp);
    assert_eq!(
        panel(&db, &owner, true, json!({"action":"assignments"})).await?["assignments"],
        json!([])
    );
    let mut original = apply(choice);
    let mut other = original.clone();
    other["user"] = json!("different");
    assert!(
        prepare(&db, "local", "ssh-key-plan", &mut other)
            .await
            .is_err()
    );
    let mut stale = original.clone();
    stale["confirm"] = json!(false);
    assert!(
        prepare(&db, "local", "ssh-key-apply", &mut stale)
            .await
            .is_err()
    );
    let mut second = apply(choice);
    let (a, b) = tokio::join!(
        prepare(&db, "local", "ssh-key-apply", &mut original),
        prepare(&db, "local", "ssh-key-apply", &mut second)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let attempt = a.or(b)?;
    let pending = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    assert_eq!(pending["pending"].as_array().unwrap().len(), 1);
    assert_eq!(pending["pending"][0]["busy"], true);
    assert!(pending["pending"][0]["invited"] == true);
    assert!(!pending.to_string().contains(&key));
    assert!(!pending.to_string().contains(text(&entry, "token")?));
    finish(&db, attempt, None).await?;
    let after = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    assert_eq!(after["pending"][0]["busy"], false);
    assert_eq!(after["pending"][0]["assignment"], entry["id"]);
    assert_eq!(after["assignments"], json!([]));
    let another = panel(&db, &owner, true, invite.clone()).await?;
    panel(
        &db,
        &owner,
        true,
        json!({"action":"cancel","id":another["id"]}),
    )
    .await?;
    let mut cancelled = submit.clone();
    cancelled["token"] = another["token"].clone();
    assert!(offer(&db, cancelled).await.is_err());
    let timed = panel(&db, &owner, true, invite).await?;
    let row = format!("ssh-identity:{}", text(&timed, "id")?);
    let mut expired = db.load::<Identity>(&row).await?.unwrap();
    expired.invitation.as_mut().unwrap().deadline = now() - 1;
    db.save(&row, &expired).await?;
    assert!(
        offer(&db, json!({"action":"inspect","token":timed["token"]}))
            .await
            .is_err()
    );
    assert!(
        panel(&db, &owner, true, json!({"action":"invitations"})).await?["invitations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let token = text(&entry, "token")?.to_owned();
    let events = db.events(None, 200).await?;
    let offered = events
        .iter()
        .find(|row| row["presentation"]["key"] == "server.ssh_event.offered")
        .unwrap();
    let text = Text::from_server(&offered["presentation"]).unwrap();
    for (tag, fragment) in [
        ("en", "Verify the fingerprint"),
        ("ru", "Сверьте отпечаток"),
        ("de", "Prüfen Sie den Fingerabdruck"),
    ] {
        let body = text.render(crate::language::resolve("panel", tag));
        assert!(
            body.contains(fragment) && body.contains("deployer") && body.contains(&fp),
            "{body}"
        );
    }
    let logs = serde_json::to_string(&events)?;
    assert!(!logs.contains(&token) && !logs.contains(&key));
    db.run(move |c| {
        assert_eq!(
            c.query_row(
                "SELECT COUNT(*) FROM kv WHERE instr(v,?1)>0",
                [token],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        Ok(())
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn rotation_and_explicit_revoke_keep_the_binding_on_both_keys_until_revoked() -> Result<()> {
    let db = Store::open(std::path::Path::new(":memory:"))?;
    let owner = grant(None, "owner");
    let prior = add(&db, &owner, 5).await?;
    let key = add(&db, &owner, 4).await?;
    let old_id = Uuid::new_v4();
    let new_id = Uuid::new_v4();
    let mut data = apply(&key);
    data["action"] = json!("rotate");
    data["id"] = json!(old_id);
    // A hand-entered key cannot be retroactively assigned to a profile.
    for op in ["ssh-key-plan", "ssh-key-apply"] {
        assert!(prepare(&db, "local", op, &mut data.clone()).await.is_err());
    }
    let options = json!({"action":"options","node":"local","user":"deployer","previous":old_id});
    assert_eq!(
        panel(&db, &owner, true, options.clone()).await?["keys"],
        json!([])
    );
    let mut initial = apply(&prior);
    let attempt = prepare(&db, "local", "ssh-key-apply", &mut initial).await?;
    let original = applied(&initial, &prior, old_id);
    finish(&db, attempt, Some(&original)).await?;
    let id = Uuid::new_v4();
    db.save(
        &format!("member:{id}"),
        &json!({"id":id,"name":"other","role":"operator","password":"fixture"}),
    )
    .await?;
    let other = add(&db, &grant(Some(id), "other"), 8).await?;
    let mut mixed = data.clone();
    mixed["identity_id"] = other["id"].clone();
    mixed["identity_fingerprint"] = other["fingerprint"].clone();
    assert!(
        prepare(&db, "local", "ssh-key-apply", &mut mixed)
            .await
            .is_err()
    );
    let choices = panel(&db, &owner, true, options).await?;
    assert_eq!(choices["keys"].as_array().unwrap().len(), 2);
    assert!(!choices.to_string().contains("other"));
    let attempt = prepare(&db, "local", "ssh-key-apply", &mut data).await?;
    assert_eq!(data["assignment"], prior["id"]);
    let mut replacement = applied(&data, &key, new_id);
    replacement["replaces"] = json!(old_id);
    replacement["previous"] = original.clone();
    finish(&db, attempt, Some(&replacement)).await?;
    let rows = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    assert_eq!(rows["assignments"].as_array().unwrap().len(), 2);
    assert!(
        rows["assignments"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["assignment"] == prior["id"])
    );
    let mut revoke = json!({"action":"revoke","id":old_id,"user":"deployer","plan":"checked",
        "prepared":now(),"confirm":true,"verified_access":true,"request_id":Uuid::new_v4()});
    let attempt = prepare(&db, "local", "ssh-key-apply", &mut revoke).await?;
    let mut removed = original;
    removed["action"] = json!("revoke");
    finish(&db, attempt, Some(&removed)).await?;
    let rows = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    assert_eq!(rows["assignments"].as_array().unwrap().len(), 1);
    assert_eq!(rows["assignments"][0]["id"], json!(new_id));
    Ok(())
}

#[tokio::test]
async fn failed_assignment_write_survives_restart_without_a_key_or_second_dispatch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("attempt.sqlite");
    let db = Store::open(&file)?;
    let owner = grant(None, "owner");
    let key = add(&db, &owner, 14).await?;
    let mut body = apply(&key);
    let original = body.clone();
    let request = body["request_id"].clone();
    let attempt = prepare(&db, "local", "ssh-key-apply", &mut body).await?;
    let review_request = json!({"action":"dismiss","request_id":request,
        "confirm":true,"fingerprint":key["fingerprint"]});
    let agent = crate::node::Node::new(db.clone(), dir.path().to_owned(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    assert!(
        review(&agent, &fleet, &owner, review_request.clone())
            .await
            .is_err()
    );
    drop((agent, fleet));
    let response = applied(&body, &key, Uuid::new_v4());
    db.run(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER fail_binding BEFORE INSERT ON kv
            WHEN NEW.k GLOB 'ssh-binding:*' BEGIN SELECT RAISE(FAIL,'controlled'); END;",
        )?;
        Ok(())
    })
    .await?;
    assert!(finish(&db, attempt, Some(&response)).await.is_err());
    drop(db);
    let db = Store::open(&file)?;
    assert!(
        prepare(&db, "local", "ssh-key-apply", &mut original.clone())
            .await
            .is_err()
    );
    assert!(
        prepare(&db, "local", "ssh-key-apply", &mut apply(&key))
            .await
            .is_err()
    );
    let pending = db
        .load::<Value>(&format!("ssh-pending:{}", request.as_str().unwrap()))
        .await?
        .unwrap();
    let stored = pending.to_string();
    for field in [
        text(&body, "key")?,
        text(&body, "plan")?,
        "verified_access",
        "recovery",
        "sources",
    ] {
        assert!(!stored.contains(field));
    }
    let agent = crate::node::Node::new(db.clone(), dir.path().to_owned(), None);
    let fleet = crate::fleet::Fleet::new(db.clone());
    let check = json!({"action":"check","request_id":request});
    assert_eq!(
        review(&agent, &fleet, &owner, check.clone()).await?["state"],
        "unconfirmed"
    );
    let id = Uuid::new_v4();
    db.save(
        &format!("member:{id}"),
        &json!({"id":id,"name":"alex","role":"operator","password":"fixture"}),
    )
    .await?;
    let reader = grant(Some(id), "alex");
    assert!(
        review(&agent, &fleet, &reader, review_request.clone())
            .await
            .is_err()
    );
    assert_eq!(
        panel(&db, &reader, false, json!({"action":"list"})).await?["pending"],
        json!([])
    );
    for (name, value) in [
        ("fingerprint", json!("wrong")),
        ("confirm", json!(false)),
        ("user", json!("other")),
    ] {
        let mut wrong = review_request.clone();
        wrong[name] = value;
        assert!(review(&agent, &fleet, &owner, wrong).await.is_err());
    }
    assert_eq!(
        review(&agent, &fleet, &owner, review_request).await?["state"],
        "dismissed"
    );
    assert!(review(&agent, &fleet, &owner, check).await.is_err());
    assert!(
        prepare(&db, "local", "ssh-key-apply", &mut original.clone())
            .await
            .is_err()
    );
    let rows = panel(&db, &owner, true, json!({"action":"assignments"})).await?;
    assert_eq!(rows["pending"], json!([]));
    assert_eq!(rows["assignments"], json!([]));
    Ok(())
}

#[test]
fn rejects_options_private_data_and_trailing_wire_fields() -> Result<()> {
    let (public, _) = example(2)?;
    let mut bytes = STANDARD.decode(public.split_once(' ').unwrap().1)?;
    bytes.push(0);
    for input in [
        format!("command=bad {public}"),
        format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{public}"),
        format!("ssh-ed25519 {}", STANDARD.encode(bytes)),
        format!("{public}\n{public}"),
    ] {
        assert!(public_key(&input).is_err());
    }
    Ok(())
}
