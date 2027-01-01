use super::*;
use crate::permission::{Rule, Target, lookup};

fn snapshot(id: &str, created: i64, checked: i64) -> Snapshot {
    Snapshot {
        id: id.into(),
        release: "a".repeat(32),
        fingerprint: digest("private"),
        created,
        checked,
        verification: (checked > 0).then_some(Verification {
            archive: created,
            services: created,
            data: checked,
            ..Default::default()
        }),
        snapshot: digest(format!("{id}-{created}")),
        ..Default::default()
    }
}

fn grant(op: &Op, project: &str, instance: &str) -> Policy {
    Policy {
        targets: vec![Target {
            node: "local".into(),
            project: project.into(),
            instance: instance.into(),
        }],
        operations: vec![op.id()],
        ..Default::default()
    }
}

#[test]
fn only_an_unscoped_live_compose_instance_supplies_application_evidence() -> Result<()> {
    use crate::deploy::{Deployment, Runtime};
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let id = "shop:prod";
    let mut request = json!({"id":id});
    let mut query = Query::parse(&request)?;
    query.for_instance(root)?;
    assert!(query.application.is_none());
    let app = Deployment {
        config: serde_json::from_value(
            json!({"project":"shop","instance":"prod","method":"compose","service":"web","source":"compose.yml"}),
        )?,
        runtime: Runtime {
            release: "b".repeat(32),
            lineage: "a".repeat(32),
            ..Default::default()
        },
    };
    let dir = runtime::state_dir(root, id);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("active.json"), serde_json::to_vec(&app)?)?;
    query.for_instance(root)?;
    let proof = query.application.unwrap();
    assert_eq!(proof.release, app.runtime.release);
    assert_eq!(proof.lineage, app.runtime.lineage());
    assert_eq!(proof.fingerprint, app.fingerprint()?);
    let op = lookup("node", "backup-status").unwrap();
    let reader = grant(op, "shop", "prod");
    let mut scoped = Query::restrict(&mut request, "local", op, [&reader].into_iter())?;
    assert!(scoped.allowed());
    scoped.for_instance(root)?;
    assert!(scoped.application.is_none());
    Ok(())
}

#[test]
fn receipt_lookup_is_bound_to_the_exact_instance_and_reader() -> Result<()> {
    let rows = (1..=140)
        .map(|n| snapshot("archive:prod", n, 0))
        .collect::<Vec<_>>();
    let wanted = &rows[139].snapshot;
    let query = json!({"id":"archive:prod","snapshot":wanted,"limit":1});
    let mut reply = json!({});
    Query::parse(&query)?.page(&mut reply, &rows, 3)?;
    assert_eq!(reply["items"][0]["snapshot"], *wanted);
    assert_eq!(reply["total"], 1);
    let mut other = query.clone();
    other["id"] = json!("another:prod");
    Query::parse(&other)?.page(&mut reply, &rows, 3)?;
    assert_eq!(reply["total"], 0);
    assert!(Query::parse(&json!({"snapshot":wanted})).is_err());
    assert!(Query::parse(&json!({"id":"archive:prod","snapshot":"invalid"})).is_err());
    let op = lookup("node", "backup-status").unwrap();
    let grant = grant(op, "another", "prod");
    let mut forbidden = query;
    assert!(!Query::restrict(&mut forbidden, "local", op, [&grant].into_iter())?.allowed());
    Ok(())
}

#[test]
fn archived_instance_after_450_newer_copies_is_visible_to_its_reader_and_owner() -> Result<()> {
    let mut rows: Vec<_> = (0..450)
        .map(|n| snapshot(&format!("other{}:prod", n / 90), 1000 - n, 0))
        .collect();
    let id = "archived:prod";
    rows.extend([snapshot(id, 3, 0), snapshot(id, 2, 0), snapshot(id, 1, 7)]);
    let op = lookup("node", "backup-status").unwrap();
    let policy = grant(op, "archived", "prod");
    let mut request = json!({"limit":2,"_backup_scope":{"all":true}});
    let controller = Query::restrict(&mut request, "local", op, [&policy].into_iter())?;
    let executor = Query::parse(&request)?;
    let mut reply = json!({"trials":[{"id":"other0:prod"},{"id":id}]});
    executor.page(&mut reply, &rows, 1)?;
    reply["unreadable_snapshot"] = json!(digest("other snapshot"));
    reply["partial_index"] = json!(true);
    reply["protection"] = json!({"id":"other0:prod","tested":{"snapshot":digest("hidden")}});
    reply["items"][0]["keep_allowed"] = json!(true);
    controller.check_response(&mut reply, |id| policy.permits("local", id))?;
    assert!(reply.get("unreadable_snapshot").is_none());
    assert!(reply.get("partial_index").is_none());
    assert!(reply.get("protection").is_none());
    assert!(reply["items"][0].get("keep_allowed").is_none());
    assert_eq!(reply["items"][0]["id"], id);
    assert_eq!(reply["items"].as_array().unwrap().len(), 2);
    assert_eq!(reply["total"], 3);
    assert_eq!(reply["next_offset"], 2);
    assert_eq!(
        reply["instances"],
        json!([{"id":id,"count":3,"latest":3,"checked":7,"protected":true}])
    );
    assert_eq!(reply["trials"], json!([{"id":id}]));
    assert!(!reply.to_string().contains("other"));
    assert!(!reply.to_string().contains(&digest("private")));

    let mut result = json!({});
    Query::parse(&json!({"id":id,"limit":2,"offset":2}))?.page(&mut result, &rows, 1)?;
    assert_eq!(result["instances"].as_array().unwrap().len(), 6);
    assert_eq!(result["items"][0]["created"], 1);
    assert_eq!(result["items"][0]["protected"], true);
    assert_eq!(result["offset"], 2);
    assert_eq!(result["total"], 3);
    assert!(result["next_offset"].is_null());
    let mut denied = json!({"id":"other0:prod"});
    assert!(!Query::restrict(&mut denied, "local", op, [&policy].into_iter())?.allowed());
    assert!(Query::parse(&denied)?.page(&mut result, &rows, 1).is_err());
    Ok(())
}

#[test]
fn separate_grants_and_older_agents_never_reveal_hidden_trials_or_totals() -> Result<()> {
    let op = lookup("node", "backup-status").unwrap();
    let mut scoped = grant(op, "shop", "");
    scoped.rules.push(Rule {
        operation: op.id(),
        node: "local".into(),
        resource: "shop:secret".into(),
        mode: Mode::Deny,
    });
    let exact = grant(op, "team", "test");
    let mut deny_default = grant(op, "", "");
    deny_default.rules = vec![
        Rule {
            operation: op.id(),
            node: "local".into(),
            resource: String::new(),
            mode: Mode::Deny,
        },
        Rule {
            operation: op.id(),
            node: "local".into(),
            resource: "demo:one".into(),
            mode: Mode::Allow,
        },
    ];
    let roles = [&scoped, &exact, &deny_default];
    let mut data = json!({"id":"shop:prod"});
    let query = Query::restrict(&mut data, "local", op, roles.into_iter())?;
    let ids = [
        "shop:secret",
        "shop:prod",
        "team:test",
        "team:secret",
        "demo:one",
        "demo:secret",
    ];
    let rows: Vec<_> = ids.iter().map(|id| snapshot(id, 5, 0)).collect();
    let mut value = json!({"executor":true,"trials":ids.iter().map(|id|json!({"id":id})).collect::<Vec<_>>(),
        "items":rows.iter().map(Snapshot::public).collect::<Vec<_>>()});
    query.check_response(&mut value, |id| {
        roles
            .iter()
            .any(|p| p.permits("local", id) && p.mode_for(op, "local", id) == Mode::Allow)
    })?;
    assert_eq!(value["incomplete"], true);
    assert_eq!(value["total"], 1);
    assert_eq!(value["items"][0]["id"], "shop:prod");
    assert_eq!(value["instances"].as_array().unwrap().len(), 3);
    assert_eq!(value["trials"].as_array().unwrap().len(), 3);
    assert!(!value.to_string().contains("secret"));

    // Even an agent claiming to have applied the scope gets rechecked.
    let mut bad = json!({"executor":true,"scoped":true,"trials":[{"id":"shop:secret"}],
        "items":[rows[0].public()],"instances":[{"id":"shop:secret"}],"total":450,"next_offset":20});
    query.check_response(&mut bad, |_| true)?;
    assert_eq!(bad["total"], 0);
    assert!(bad["next_offset"].is_null());
    assert!(!bad.to_string().contains("secret"));

    let allow_exception = grant(op, "shop", "secret");
    let mut request = json!({"id":"shop:secret"});
    assert!(
        Query::restrict(
            &mut request,
            "local",
            op,
            [&scoped, &allow_exception].into_iter()
        )?
        .allowed()
    );
    Ok(())
}

#[test]
fn pages_bound_response_size_and_preserve_summary_continuations() -> Result<()> {
    for invalid in [
        json!({"limit":0}),
        json!({"limit":101}),
        json!({"offset":-1}),
        json!({"instances_offset":false}),
        json!({"id":"invalid"}),
    ] {
        assert!(Query::parse(&invalid).is_err());
    }
    let mut result = json!({});
    let rows: Vec<_> = (0..=SUMMARY_PAGE)
        .map(|n| snapshot(&format!("p{n:04}:prod"), 1, 0))
        .collect();
    Query::parse(&json!({}))?.page(&mut result, &rows, 1)?;
    assert_eq!(result["next_instances_offset"], SUMMARY_PAGE);
    assert_eq!(result["next_offset"], 50);
    Query::parse(&json!({"instances_offset":SUMMARY_PAGE}))?.page(&mut result, &rows, 1)?;
    assert_eq!(result["instances"].as_array().unwrap().len(), 1);
    assert_eq!(
        result["instances"][0]["id"],
        format!("p{SUMMARY_PAGE:04}:prod")
    );
    assert!(result["next_instances_offset"].is_null());

    let large: Vec<_> = (1..=90)
        .rev()
        .map(|n| Snapshot {
            exports: vec!["x".repeat(64); 500],
            ..snapshot("shop:prod", n, 0)
        })
        .collect();
    Query::parse(&json!({"limit":100}))?.page(&mut result, &large, 1)?;
    let next = result["next_offset"].as_u64().unwrap();
    assert!(next > 0 && next < 90);
    assert!(serde_json::to_vec(&result)?.len() < crate::broker::MAX_PACKET);
    Query::parse(&json!({"limit":100,"offset":next}))?.page(&mut result, &large, 1)?;
    assert_eq!(result["items"][0]["created"], 90 - next);
    Ok(())
}

#[test]
fn application_proof_keeps_the_exact_snapshot_across_pages_and_excludes_other_lineages()
-> Result<()> {
    let id = "shop:prod";
    let mut query = Query::parse(&json!({"id":id,"limit":1}))?;
    query.application = Some(Instance {
        lineage: "a".repeat(32),
        release: "b".repeat(32),
        fingerprint: digest("current"),
        basis: Some(digest("fresh")),
    });
    let mut newest = snapshot(id, 150, 0);
    newest.lineage = "a".repeat(32);
    newest.release = "b".repeat(32);
    newest.volumes = vec!["same".into()];
    newest.verification = Some(Verification {
        archive: 151,
        services: 152,
        data: 0,
        basis: digest("fresh"),
    });
    let mut old = snapshot(id, 140, 145);
    old.lineage = newest.lineage.clone();
    old.volumes.clone_from(&newest.volumes);
    let mut other = snapshot(id, 160, 161);
    other.lineage = "e".repeat(32);
    let rows = vec![other, newest.clone(), old.clone()];
    let mut reply = json!({"partial_index":true,"destination":"c".repeat(64)});
    query.page(&mut reply, &rows, 5)?;
    let proof = &reply["protection"];
    assert_eq!(proof["latest"]["snapshot"], newest.snapshot);
    assert_eq!(proof["latest"]["checked"], 0);
    assert_eq!(proof["tested"]["snapshot"], old.snapshot);
    assert_eq!(proof["tested"]["matches_release"], false);
    assert_eq!(proof["incomplete"], true);
    assert!(!proof.to_string().contains(&digest("fresh")));
    newest.checked = 155;
    newest.verification.as_mut().unwrap().data = 155;
    let mut reply = json!({"destination":"d".repeat(64)});
    query.page(&mut reply, &[newest.clone(), old.clone()], 5)?;
    assert_eq!(reply["protection"]["latest"]["matches_release"], true);
    assert_eq!(reply["protection"]["tested"]["snapshot"], newest.snapshot);
    assert_eq!(reply["protection"]["incomplete"], false);
    newest.checked = crate::now() + 600;
    newest.verification.as_mut().unwrap().data = newest.checked;
    query.page(&mut reply, &[newest.clone(), old.clone()], 5)?;
    assert_eq!(reply["protection"]["latest"]["checked"], 0);
    assert_eq!(reply["protection"]["latest"]["recheck"], true);
    assert_eq!(reply["protection"]["tested"]["snapshot"], old.snapshot);
    newest.history_known = Some(false);
    newest.checked = 155;
    newest.verification.as_mut().unwrap().data = 155;
    query.page(&mut reply, &[newest, old.clone()], 5)?;
    assert_eq!(reply["protection"]["tested"]["snapshot"], old.snapshot);
    assert_eq!(reply["instances"][0]["checked"], old.checked);
    query.check_response(&mut reply, |_| true)?;
    assert!(reply.get("protection").is_none());
    Ok(())
}
