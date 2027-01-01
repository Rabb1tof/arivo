//! The panel default is independent from legacy and explicit grants.
use super::*;
use Feature::*;

#[test]
fn older_binary_cannot_accept_new_names_but_the_unchanged_policy_remains_compatible() -> Result<()>
{
    let old = semver::Version::parse("0.18.1-rc.2")?;
    let previous = semver::Version::parse("0.19.0-rc.1")?;
    let current = semver::Version::parse("0.20.0-rc.1")?;
    let mut saved = Profile::Apps.selected();
    assert!(accepts_permissions(&old, saved.iter().copied()));
    let mut additions = BTreeSet::new();
    for feature in Feature::value_variants() {
        let existed = saved.contains(feature);
        saved.insert(*feature);
        if !accepts_permissions(&old, saved.iter().copied()) {
            additions.insert(*feature);
        }
        assert_eq!(
            accepts_permissions(&previous, saved.iter().copied()),
            *feature != RouteTargets
        );
        assert!(accepts_permissions(&current, saved.iter().copied()));
        if !existed {
            saved.remove(feature);
        }
    }
    assert_eq!(
        additions,
        BTreeSet::from([
            ComposeLink,
            AppDeploy,
            AppLogs,
            AppBackups,
            Monitoring,
            RouteTargets
        ])
    );
    assert_eq!(saved, Profile::Apps.selected());
    assert!(accepts_permissions(&old, Profile::Observe.selected()));
    assert!(!accepts_permissions(&old, Profile::Basic.selected()));
    assert!(rollback_guard("0.20.0-0.ci")?.is_none());
    assert!(rollback_guard("invalid").is_err());
    Ok(())
}

fn fresh(args: Choice, existing: bool, agent: bool) -> Result<Limits> {
    let initial = initial_policy(&args, existing, agent);
    args.apply(initial)
}

#[tokio::test]
async fn enter_and_non_interactive_have_the_same_scope_only_on_a_fresh_panel() -> Result<()> {
    crate::language::resolve("cli", "")
        .scope(async {
            let expected =
                BTreeSet::from([AppDeploy, Connections, AppLogs, AppBackups, Monitoring]);
            let defaults = Choice::default();
            let mut prompt = vec![];
            let entered = choose(
                &mut &b"\n"[..],
                &mut prompt,
                initial_policy(&defaults, false, false),
            )?;
            assert_eq!(entered.enabled, expected);
            assert_eq!(fresh(defaults.clone(), false, false)?.enabled, expected);
            assert_eq!(Profile::Basic.selected(), expected);
            let text = String::from_utf8(prompt)?;
            for line in [
                "Basic profile",
                "manual backups",
                "monitor services",
                "Separate permissions",
                "Observation only",
            ] {
                assert!(text.contains(line));
            }
            for (existing, agent) in [(true, false), (true, true), (false, true)] {
                let start = initial_policy(&defaults, existing, agent);
                assert!(
                    choose(&mut &b"\n"[..], &mut vec![], start)?
                        .enabled
                        .is_empty()
                );
                assert!(fresh(defaults.clone(), existing, agent)?.enabled.is_empty());
            }
            assert!(
                choose(&mut &b"0\n\n"[..], &mut vec![], entered.clone())?
                    .enabled
                    .is_empty()
            );
            assert_eq!(
                choose(&mut &b"b\n\n"[..], &mut vec![], Limits::observe())?.enabled,
                expected
            );
            assert!(
                fresh(
                    Choice {
                        profile: Some(Profile::Observe),
                        ..Choice::default()
                    },
                    false,
                    false
                )?
                .enabled
                .is_empty()
            );
            assert_eq!(
                fresh(
                    Choice {
                        enable: vec![Packages],
                        ..Choice::default()
                    },
                    false,
                    false
                )?
                .enabled,
                BTreeSet::from([Packages])
            );
            assert!(
                fresh(
                    Choice {
                        disable: vec![Packages],
                        ..Choice::default()
                    },
                    false,
                    false
                )?
                .enabled
                .is_empty()
            );
            for schema in 1..=3 {
                let mut old = entered.clone();
                old.schema = schema;
                let old = upgrade_schema(old)?;
                assert_eq!(old.enabled, BTreeSet::from([Connections]));
                assert!(old.review);
            }
            Ok(())
        })
        .await
}

#[test]
fn narrow_grants_do_not_imply_the_full_group_and_explicit_disables_take_effect() -> Result<()> {
    for (narrow, full) in [
        (AppDeploy, Apps),
        (AppLogs, Logs),
        (AppBackups, Backups),
        (Monitoring, Services),
    ] {
        let mut limited = Limits::observe();
        limited.enabled.insert(narrow);
        limited.require(narrow)?;
        check(&json!(limited), narrow)?;
        assert!(limited.require(full).is_err());
        assert!(!allowed(&json!(limited), full));
        let mut prior = Limits::observe();
        prior.enabled.insert(full);
        prior.require(narrow)?;
        assert!(allowed(&json!(prior), narrow));
        for profile in [Profile::Basic, Profile::Apps, Profile::Manual, Profile::All] {
            let limited = Choice {
                profile: Some(profile),
                disable: vec![full],
                ..Choice::default()
            }
            .apply(Limits::observe())?;
            assert!(limited.require(full).is_err() && limited.require(narrow).is_err());
        }
        let narrowed = Choice {
            disable: vec![full],
            enable: vec![narrow],
            ..Choice::default()
        }
        .apply(prior)?;
        assert_eq!(narrowed.enabled, BTreeSet::from([narrow]));
        assert!(
            Choice {
                disable: vec![narrow],
                enable: vec![full],
                ..Choice::default()
            }
            .apply(Limits::observe())
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn interactive_exclusions_use_the_effective_selection_shown_before_the_edit() -> Result<()> {
    let offered = Feature::value_variants();
    let number = |f: Feature| offered.iter().position(|v| *v == f).unwrap() + 1;
    let input = format!("a\nc\n{} {}\n\n", number(Logs), number(AppLogs));
    let selected = choose(&mut input.as_bytes(), &mut vec![], Limits::observe())?;
    assert!(!selected.grants(Logs) && !selected.grants(AppLogs));
    let mut previous = Limits::observe();
    previous.enabled.insert(Services);
    let mut text = vec![];
    list(&mut text, &previous)?;
    assert!(String::from_utf8(text)?.contains(&format!("[x] {}", Monitoring.title())));
    let input = format!("{}\n{}\n\n", number(Services), number(Monitoring));
    let changed = choose(&mut input.as_bytes(), &mut vec![], previous)?;
    assert_eq!(changed.enabled, BTreeSet::from([Monitoring]));
    Ok(())
}

#[test]
fn routing_grants_need_local_consent_and_do_not_authorize_service_control() -> Result<()> {
    let task = |action: &str, change: Value| Task::Network {
        action: action.to_owned(),
        data: json!({"change":change}),
    };
    let mut policy = Limits::observe();
    policy.gate(&task("traefik-routes", json!({})))?;
    assert!(
        policy
            .gate(&task("traefik-dashboard-set", json!({})))
            .is_err()
    );
    let grant =
        json!({"op":"grant","target":"systemd:external.service","protocol":"tcp","port":9443});
    let save = json!({"op":"save","rule":{"target":"grant:abc","enabled":true}});
    for action in ["traefik-plan", "traefik-apply"] {
        for change in [&grant, &save] {
            for enabled in [
                vec![],
                vec![Network],
                vec![Services],
                vec![Network, Services],
                vec![RouteTargets],
            ] {
                policy.enabled = enabled.into_iter().collect();
                assert!(policy.gate(&task(action, change.clone())).is_err());
            }
            policy.enabled = BTreeSet::from([Network, RouteTargets]);
            policy.gate(&task(action, change.clone()))?;
            assert!(policy.require(Services).is_err());
            policy.disable(RouteTargets);
            policy.gate(&task(action, json!({"op":"revoke","id":"abc"})))?;
            policy.gate(&task(
                action,
                json!({"op":"save","rule":{"target":"grant:abc","enabled":false}}),
            ))?;
        }
    }
    Ok(())
}

#[test]
fn basic_admits_managed_operations_but_no_publication_deletion_or_automation() -> Result<()> {
    let policy = fresh(Choice::default(), false, false)?;
    for feature in Feature::value_variants() {
        assert_eq!(
            policy.require(*feature).is_ok(),
            Profile::Basic.selected().contains(feature),
            "{}",
            feature.key()
        );
    }
    let deploy = |extra: Value, automatic: bool| {
        let mut payload = json!({"op":"deploy","config":{"project":"test","instance":"prod","method":"docker","source":"app"}});
        if automatic {
            payload["automatic_from"] = json!("test:prod");
        }
        payload["config"]
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value::<Task>(payload)
    };
    policy.gate(&deploy(json!({}), false)?)?;
    assert!(policy.gate(&deploy(json!({}), true)?).is_err());
    let mut automatic = policy.clone();
    automatic.enabled.insert(AutoDeploy);
    automatic.gate(&deploy(json!({}), true)?)?;
    assert!(automatic.require(Apps).is_err());
    assert!(
        automatic
            .gate(&deploy(json!({"publish":8020}), true)?)
            .is_err()
    );
    check(&json!(automatic), AutoDeploy)?;
    automatic.disable(AppDeploy);
    assert!(automatic.gate(&deploy(json!({}), true)?).is_err());
    assert!(check(&json!(automatic), AutoDeploy).is_err());
    for extra in [
        json!({"domains":["example.org"]}),
        json!({"publish":8020}),
        json!({"direct_public":true}),
    ] {
        assert!(
            policy
                .gate(&deploy(extra, false)?)
                .unwrap_err()
                .to_string()
                .contains("network")
        );
    }
    use crate::deploy::Change;
    for action in [
        Change::Start,
        Change::Restart,
        Change::Stop,
        Change::Reconcile,
        Change::Rollback,
        Change::Remove,
    ] {
        assert_eq!(
            policy
                .gate(&Task::Lifecycle {
                    id: "test:prod".into(),
                    action
                })
                .is_ok(),
            action != Change::Remove
        );
    }
    policy.gate(&Task::SourceAccess {
        action: "save".into(),
        data: Value::Null,
    })?;
    let backup = |action: &str, data: Value| Task::Backup {
        action: action.into(),
        data,
        protect_index: true,
    };
    for op in [
        "backup-save",
        "backup-status",
        "backup-refresh",
        "backup-create",
        "backup-verify",
    ] {
        policy.gate(&backup(op, json!({})))?;
    }
    for op in [
        "backup-discard",
        "backup-trim",
        "backup-verify-kept",
        "future-operation",
    ] {
        assert!(policy.gate(&backup(op, json!({}))).is_err());
    }
    assert!(
        policy
            .gate(&backup("backup-verify", json!({"keep":true})))
            .is_err()
    );
    assert!(
        policy
            .gate(&backup("backup-create", json!({"start_before":42})))
            .is_err()
    );
    let node = json!({"snapshot":{"privileges":policy}});
    for op in [
        "remove-instance",
        "unit-apply",
        "service-control",
        "service-restart",
        "package-install",
        "server-reboot",
        "ssh-apply",
        "ports-apply",
        "backup-discard",
        "dependency-branch",
        "bind-domains",
    ] {
        let op = crate::permission::lookup("node", op).unwrap();
        assert!(!advertised(&node, op), "{}", op.name);
    }
    for op in [
        "deploy",
        "service-config",
        "template-apply",
        "backup-create",
        "service-log-read",
    ] {
        assert!(
            advertised(&node, crate::permission::lookup("node", op).unwrap()),
            "{op}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn selected_language_never_changes_permissions_or_confirmation_keys() -> Result<()> {
    for (tag, all, observe, danger) in [
        (
            "en",
            "Allow everything",
            "Observation only",
            "permanent write access",
        ),
        (
            "ru",
            "Разрешить всё",
            "Только наблюдение",
            "бессрочные ключи с правом записи",
        ),
        (
            "de",
            "Alles erlauben",
            "Nur beobachten",
            "unbefristetem Schreibzugriff",
        ),
    ] {
        crate::language::resolve("cli", tag)
            .scope(async {
                let mut out = vec![];
                let selected = choose(&mut &b"a\nc\n0\n\n"[..], &mut out, Limits::observe())?;
                assert!(selected.enabled.is_empty());
                let text = String::from_utf8(out)?;
                for label in [
                    all,
                    observe,
                    danger,
                    "--enable app-logs",
                    "--enable ssh",
                    "90",
                ] {
                    assert!(text.contains(label), "{tag} · {label}");
                }
                assert!(text.contains(&crate::language::Msg("cli.policy.writes").to_string()));
                assert!(!text.contains("L-"));
                let denied = selected.require(Ssh).unwrap_err();
                let message = crate::problem::presentation(&denied).unwrap();
                assert!(
                    message
                        .to_string()
                        .contains("sudo arivo settings --enable ssh")
                );
                assert!(message.to_string().contains(&Ssh.title().to_string()));
                assert!(!message.to_string().contains("L-"));
                assert!(choose(&mut &b"q\n"[..], &mut vec![], Limits::observe()).is_err());
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}
