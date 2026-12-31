use super::*;

#[test]
fn ready_catalogs_match_registry_and_share_plural_rules() {
    let registry: Value = serde_json::from_str(include_str!("../../i18n/registry.json")).unwrap();
    assert_eq!(registry["version"], VERSION);
    for locale in &REGISTRY.locales {
        let rules = Formatters::new(&locale.tag).unwrap();
        let mut categories = rules.plurals.categories().map(category).collect::<Vec<_>>();
        categories.sort_unstable();
        assert_eq!(registry["pluralCategories"][&locale.tag], json!(categories));
        for group in locale.groups.keys() {
            let name = format!("i18n/{VERSION}/locales/{}/{group}.json", locale.tag);
            let (mime, compressed, _) = crate::api::asset(&name).unwrap();
            assert!(compressed);
            assert_eq!(mime, "application/json; charset=utf-8");
        }
    }
    let fixtures: Value = serde_json::from_str(include_str!("../language_samples.json")).unwrap();
    for row in fixtures["vectors"].as_array().unwrap() {
        let locale = resolve("panel", row["tag"].as_str().unwrap());
        for (i, count) in fixtures["counts"].as_array().unwrap().iter().enumerate() {
            let branch = numeric(locale.locale, count, false).unwrap().1;
            assert_eq!(row["variants"][i], branch, "{} {count}", locale.tag());
            let text = locale.format("updates.available.count", &json!({"count":count}));
            assert!(!text.contains('{') && !text.contains("L-"));
        }
    }
    for sample in fixtures["rounded"].as_array().unwrap() {
        let lang = resolve("telegram", sample[0].as_str().unwrap());
        assert_eq!(
            lang.format("updates.available.count", &json!({"count":1.0005})),
            sample[1]
        );
    }
    for sample in fixtures["isolated"].as_array().unwrap() {
        let lang = resolve("telegram", sample[0].as_str().unwrap());
        assert_eq!(
            lang.format("updates.available.count", &json!({"count":12345.5})),
            sample[1]
        );
    }
    assert!(crate::api::asset(&format!("i18n/{VERSION}/locales/ru/review.json")).is_none());
    assert!(crate::api::asset("i18n/old/locales/en/shared.json").is_none());
}

#[test]
fn language_resolution_and_safe_interpolation_are_scoped() {
    assert_eq!(&available("panel")[..3], &["en", "ru", "de"]);
    assert_eq!(resolve("panel", "").reason, "default");
    assert_eq!(resolve("panel", "DE_de").tag(), "de");
    assert_eq!(resolve("telegram", "ru-ru").tag(), "ru");
    assert_eq!(resolve("mail", "unknown").tag(), "en");
    assert_eq!(resolve("panel", "../de").reason, "unsupported");
    assert_eq!(choice("discord", "de-AT"), Some("de"));
    assert_eq!(choice("discord", ""), None);
    assert_eq!(choice("discord", "und"), None);
    let lang = resolve("panel", "ru");
    assert_eq!(
        lang.format("language.saved", &json!({"language":"{language}<value>"})),
        "Язык интерфейса изменён на {language}<value>."
    );
    for (key, args) in [
        ("language.saved", json!({})),
        ("telegram.menu", json!({})),
        ("unknown.missing", json!({"code":"do-not-echo"})),
        ("updates.available.count", json!({"count":"1"})),
    ] {
        let display = lang.format(key, &args);
        assert!(display.contains("L-"));
        assert!(
            !display.contains(key) && !display.contains('{') && !display.contains("do-not-echo")
        );
    }
    assert!(numeric(lang.locale, &json!(0.9), true).is_none());
    assert!(numeric(lang.locale, &json!(9_007_199_254_740_992u64), false).is_none());
    assert_eq!(lang.format("action.cancel", &json!({})), "Отмена");
}

#[test]
fn concurrent_destination_formatters_do_not_inherit_the_request_language() {
    std::thread::scope(|scope| {
        for (tag, expected) in [
            ("en", "21 updates available"),
            ("de", "21 Updates verfügbar"),
            ("ru", "Доступно 21 обновление"),
        ] {
            scope.spawn(move || {
                for _ in 0..100 {
                    assert_eq!(
                        resolve("webhook", tag)
                            .format("updates.available.count", &json!({"count":21})),
                        expected
                    );
                }
            });
        }
    });
}

#[tokio::test]
async fn request_language_survives_yields_and_resets_outside_the_request() {
    assert_eq!(current().tag(), "en");
    let (one, two) = tokio::join!(
        resolve("panel", "ru").scope(async {
            tokio::task::yield_now().await;
            assert_eq!(current().tag(), "ru");
            resolve("panel", "de")
                .scope(async {
                    assert_eq!(current().tag(), "de");
                    assert_eq!(tokio::spawn(async { current().tag() }).await.unwrap(), "en");
                })
                .await;
            current().tag()
        }),
        resolve("panel", "").scope(async {
            use_profile("de");
            tokio::task::yield_now().await;
            current().tag()
        }),
    );
    assert_eq!((one, two), ("ru", "de"));
    assert_eq!(current().tag(), "en");
}

#[tokio::test]
async fn nested_causes_are_bounded_and_do_not_supply_control_hints_or_audit_arguments() {
    use crate::{problem, trace::Trace};
    let label = Text {
        key: "server.detail.release",
        args: json!({"error":problem::detail(&anyhow::anyhow!("sensitive-chain").context("public {target}"))}),
    };
    let reply = problem::executor_reply(&anyhow::Error::new(label.clone()));
    assert!(!reply.to_string().contains("sensitive-chain"));
    let error = problem::from_executor(&reply).unwrap();
    assert_eq!(problem::code(&error), "");
    let received = problem::presentation(&error).unwrap();
    for (tag, expected) in [
        (
            "en",
            "The previous release was restored. Original message · public {target}",
        ),
        (
            "ru",
            "Предыдущий релиз восстановлен. Исходное сообщение · public {target}",
        ),
        (
            "de",
            "Die vorherige Version wurde wiederhergestellt. Originalmeldung · public {target}",
        ),
    ] {
        assert_eq!(received.render(resolve("panel", tag)), expected);
    }
    Trace::default()
        .scope(async {
            Trace::failure("deploy", &error);
            let audit = Trace::current();
            assert_eq!(audit.reason_key.as_deref(), Some("server.trace.restored"));
            assert!(!serde_json::to_string(&audit).unwrap().contains("public"));
        })
        .await;
    let wrap = |child: Value| json!({"key":label.key,"args":{"error":child}});
    for value in [
        json!("literal"),
        json!({"key":"action.cancel","args":{}}),
        json!({"key":"server.trace.restored","args":{},"code":"backup_window_closed"}),
        json!({"key":"server.detail.original","args":{"text":label}}),
        json!({"key":"server.detail.missing","args":{}}),
    ] {
        assert!(Text::from_server(&wrap(value)).is_none());
    }
    let mut child = json!(Msg("server.trace.restored").presentation());
    for _ in 0..4 {
        child = wrap(child);
        assert!(Text::from_server(&child).is_some());
    }
    assert!(Text::from_server(&wrap(child)).is_none());
    let busy = json!(crate::problem::detail(&anyhow::Error::new(
        crate::problem::Busy::Node
    )));
    let blocked =
        problem::from_reply(&json!({"error":"blocked","presentation":wrap(busy)})).unwrap();
    assert_eq!(problem::code(&blocked), "");
}

#[test]
fn short_public_details_retain_only_the_permitted_prefix() {
    let source = Text::literal("я💾private-suffix");
    let err = anyhow::Error::new(source);
    let limited = crate::problem::short_detail(&err, 2);
    assert_eq!(limited.key, "server.detail.original");
    assert_eq!(limited.args, json!({"text":"я💾"}));
    assert!(
        !serde_json::to_string(&limited)
            .unwrap()
            .contains("private-suffix")
    );
    assert_eq!(
        crate::problem::short_detail(&err, 20).key,
        "server.value.literal"
    );
    for (tag, subset) in [
        (
            "ru",
            [
                "0 полей",
                "1 поле",
                "2 поля",
                "5 полей",
                "11 полей",
                "21 поле",
                "22 поля",
                "25 полей",
            ],
        ),
        (
            "en",
            [
                "0 settings",
                "1 setting.",
                "2 settings",
                "5 settings",
                "11 settings",
                "21 settings",
                "22 settings",
                "25 settings",
            ],
        ),
        (
            "de",
            [
                "0 Einstellungen",
                "1 Einstellung ",
                "2 Einstellungen",
                "5 Einstellungen",
                "11 Einstellungen",
                "21 Einstellungen",
                "22 Einstellungen",
                "25 Einstellungen",
            ],
        ),
    ] {
        for (number, expected) in [0, 1, 2, 5, 11, 21, 22, 25].into_iter().zip(subset) {
            let text=resolve("panel",tag).format("server.profile.interrupted",&json!({"name":"{name}","field":Msg("server.profile.metrics").presentation(),"reason":limited,"count":number}));
            assert!(
                text.contains(expected) && text.contains("{name}") && text.contains("я💾"),
                "{text}"
            );
        }
    }
}
