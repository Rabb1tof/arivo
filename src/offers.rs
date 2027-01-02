//! Match update offers to the checked deployment and to one exact stream of versions.
use super::{BTreeMap, Component, Inventory, Reminder, Result, Value, digest, field, now};
use crate::software::{app_version, template_app_version};
use anyhow::ensure;
use serde::Serialize;

pub(super) fn fresh(checked: i64) -> bool {
    (now() - 172800..=now() + 120).contains(&checked)
}

fn app_row(row: &Component) -> bool {
    matches!(row.kind.as_str(), "app" | "image" | "template")
}

fn deployments(apps: &Value) -> Result<BTreeMap<&str, String>> {
    apps.as_array()
        .ok_or(crate::language::Msg("server.automation.app_list"))?
        .iter()
        .map(|app| {
            let id = field(app, "id");
            // Include the immutable release plus inputs that can change without a new release.
            let key = digest(serde_json::to_vec(&(
                id,
                &app["runtime"]["release"],
                &app["runtime"]["revision"],
                &app["version"],
                &app["repo"],
                &app["branch"],
                &app["template"],
                &app["template_hash"],
                &app["connections"],
                &app["method"],
                &app["image"],
            ))?);
            // A tag-only change keeps the same running release. Invalidate
            // the old offers without invalidating unmodified legacy receipts.
            let key = if let Some(tag) = app["image_tag"].as_str() {
                digest(serde_json::to_vec(&(key, tag))?)
            } else {
                key
            };
            Ok((id, key))
        })
        .collect()
}

pub(super) fn mark_apps(inv: &mut Inventory, apps: &Value) -> Result<()> {
    let identities = deployments(apps)?;
    inv.apps_checked = now();
    for row in inv.rows.iter_mut().filter(|r| app_row(r)) {
        row.checked = Some(inv.apps_checked);
        if let Some(key) = identities.get(row.project.as_str()) {
            row.deployment.clone_from(key);
        }
    }
    Ok(())
}

// update-center is a read. Reconcile only the returned snapshot, leaving
// the saved scan and its per-version delivery receipts intact.
pub(super) fn reconcile_templates(inv: &mut Inventory, apps: &Value) -> Result<()> {
    let identities = deployments(apps)?;
    let current = apps
        .as_array()
        .into_iter()
        .flatten()
        .map(|app| (field(app, "id"), app))
        .collect::<BTreeMap<_, _>>();
    let changed = inv
        .rows
        .iter()
        .filter(|row| {
            row.template_image_tags && identities.get(row.project.as_str()) != Some(&row.deployment)
        })
        .map(|r| r.project.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut relink = !changed.is_empty();
    inv.rows.retain_mut(|row| {
        if !app_row(row) {
            return true;
        }
        // A saved scan can still contain the recipe version on an app row
        // even when the release, tag and available offers have not changed.
        if !changed.contains(&row.project) {
            if row.kind == "app"
                && let Some(app) = current.get(row.project.as_str())
                && let Some(version) = template_app_version(app, true)
                && row.version != version
            {
                row.set_app_version(version);
                relink = true;
            }
            return true;
        }
        let Some(app) = current.get(row.project.as_str()) else {
            return false;
        };
        if row.kind == "image" {
            let meta = &app["template_images"];
            let repo = field(meta, "repository");
            let tag = field(meta, "selected_tag");
            let image = format!("{repo}:{tag}");
            if !row.template_image_tags
                || meta["enabled"] != true
                || !crate::deploy::image(&image)
                || image.contains('@')
                || crate::template_tags::validate_tag(tag).is_err()
            {
                return false;
            }
            row.source = image;
            row.version = field(meta, "app_digest").to_owned();
            if !crate::versions::image_id(&row.version) {
                row.version.clear();
            }
        } else if row.kind == "template" {
            if app["template"] != row.name {
                return false;
            }
            row.version = field(app, "version").to_owned();
        } else {
            row.set_app_version(app_version(app, true));
        }
        row.deployment.clone_from(&identities[row.project.as_str()]);
        row.checked = Some(0);
        row.status = "unknown".into();
        row.restart = false;
        row.available.clear();
        row.next_tag.clear();
        row.major.clear();
        row.tags_incomplete = false;
        row.digest_incomplete = false;
        row.image_offer_service.clear();
        row.image_offer_current.clear();
        row.describe(crate::language::Msg("server.versions.not_checked"));
        true
    });
    if relink {
        super::apply_links(inv);
    }
    Ok(())
}

pub(super) fn reuse_apps(inv: &mut Inventory, apps: &Value, previous: Inventory) -> Result<()> {
    let identities = deployments(apps)?;
    inv.apps_checked = previous.apps_checked;
    // Without a release identity (legacy snapshot, external container) a partial scan
    // cannot establish that the previously checked image is still installed.
    let mut matched = previous
        .rows
        .into_iter()
        .filter(|r| {
            app_row(r)
                && !r.project.is_empty()
                && r.arch == inv.arch
                && identities.get(r.project.as_str()) == Some(&r.deployment)
                && r.checked.is_some_and(fresh)
        })
        .map(|r| (r.key(), r))
        .collect::<BTreeMap<_, _>>();
    for row in inv.rows.iter_mut().filter(|r| app_row(r)) {
        if let Some(mut saved) = matched.remove(&row.key()) {
            if row.independent_app_version {
                saved.set_app_version(&row.version);
            }
            *row = saved;
        } else {
            row.checked = Some(0);
            if let Some(key) = identities.get(row.project.as_str()) {
                row.deployment.clone_from(key);
            }
            row.describe(crate::language::Msg("server.versions.not_checked"));
        }
    }
    inv.rows
        .extend(matched.into_values().filter(|r| r.kind == "image"));
    Ok(())
}

#[derive(Serialize)]
pub(super) struct Offer<'a> {
    pub kind: &'static str,
    pub version: &'a str,
    pub label: crate::language::Msg,
    pub snoozed: bool,
    #[serde(skip)]
    pub id: String,
}

// A service mirrors its source's offers, but persists neither the image
// reference nor the companion's current ID. Resolve both in the same scan.
pub(super) fn linked_images(inv: &Inventory) -> BTreeMap<String, &Component> {
    if !inv
        .rows
        .iter()
        .any(|row| row.kind == "service" && row.link.starts_with("image:"))
    {
        return BTreeMap::new();
    }
    inv.rows
        .iter()
        .filter(|row| row.kind == "image")
        .map(|row| (row.key(), row))
        .collect()
}

impl Offer<'_> {
    pub fn public(&self, row: &Component) -> Value {
        let mut view = serde_json::json!(self);
        view["labels"] = serde_json::json!({"label":self.label.presentation()});
        if self.kind == "direct"
            && let Some(text) = row.labels.get("available")
        {
            view["labels"]["version"] = serde_json::json!(text);
            view["display"] = serde_json::json!({"version":text.to_string()});
        }
        view
    }

    pub fn summary(
        &self,
        target: &Component,
        images: &BTreeMap<String, &Component>,
    ) -> crate::language::Text {
        use crate::language::{Msg, Text};
        let row = images
            .get(&target.link)
            .copied()
            .filter(|image| {
                target.kind == "service"
                    && target.version == image.version
                    && target.available == image.available
                    && target.next_tag == image.next_tag
                    && target.major == image.major
                    && target.checked == image.checked
            })
            .unwrap_or(target);
        let version = if self.kind == "direct" {
            row.value("available", self.version)
        } else {
            Text::literal(self.version)
        };
        let mut kind = self.label.presentation();
        let mut name = row.value("name", &row.name);
        let mut current = row.value("version", &row.version);
        match row.kind.as_str() {
            "image" => {
                // Show the tag, never the source URL or private registry. Tag
                // offers compare two tags. A rebuild compares two image IDs.
                let tag = row
                    .source
                    .rsplit_once(':')
                    .map(|(_, tag)| tag)
                    .filter(|tag| {
                        !row.source.contains('@') && crate::template_tags::validate_tag(tag).is_ok()
                    });
                let mut service = row.name.as_str();
                if self.kind == "direct" {
                    if let Some(tag) = tag {
                        kind = Text {
                            key: "server.versions.rebuilt",
                            args: serde_json::json!({"tag":tag}),
                        };
                    }
                    if row.template_image_tags && !row.image_offer_service.is_empty() {
                        service = &row.image_offer_service;
                        // Old scans retained only the primary image ID. The
                        // shared tag is still known for the companion.
                        current = if row.image_offer_current.is_empty() {
                            kind = Msg("server.versions.content").into();
                            tag.map(Text::literal)
                                .unwrap_or_else(|| Msg("server.versions.no_version").into())
                        } else {
                            Text::literal(&row.image_offer_current)
                        };
                    }
                } else if let Some(tag) = tag {
                    current = Text::literal(tag);
                }
                name = Text::literal(
                    [
                        if target.kind == "service" {
                            target.name.as_str()
                        } else {
                            ""
                        },
                        &row.project,
                        service,
                    ]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
                );
            }
            "service" if row.link.starts_with("image:") => {
                // A missing or mismatched source in an older snapshot cannot
                // prove which tag or companion supplied the current value.
                current = Msg("server.versions.no_version").into();
            }
            "template" => {
                if !row.project.is_empty() {
                    name = Text::literal(format!("{} · {}", row.project, row.name));
                }
                if self.kind == "direct" {
                    kind = Msg("server.versions.recipe").into();
                }
            }
            "package" => {
                if !row.arch.is_empty() {
                    name = Text::literal(format!("{}:{}", row.name, row.arch));
                }
                kind = Msg(if row.important {
                    "server.versions.important_package"
                } else {
                    "server.versions.package"
                })
                .into();
            }
            "app" if row.source == "Git" => kind = Text::literal("Git"),
            _ => {}
        }
        Text {
            key: "server.versions.offer",
            args: serde_json::json!({"name":name,"kind":kind,"current":current,"version":version}),
        }
    }
}

pub(super) fn offers<'a>(row: &'a Component, prefs: &BTreeMap<String, Reminder>) -> Vec<Offer<'a>> {
    let key = row.key();
    let direct = if row.kind == "image" {
        "server.versions.content"
    } else {
        "server.versions.version"
    };
    [
        ("direct", row.available.as_str(), direct),
        ("tag", row.next_tag.as_str(), "server.versions.compatible"),
        ("major", row.major.as_str(), "server.versions.major"),
    ]
    .into_iter()
    .filter(|(_, version, _)| !version.is_empty())
    .map(|(kind, version, label)| {
        let id = format!("{kind}|{key}");
        let snoozed = prefs
            .get(&id)
            .or_else(|| prefs.get(&key))
            .is_some_and(|r| r.version == version && r.until > now());
        Offer {
            kind,
            version,
            label: crate::language::Msg(label),
            snoozed,
            id,
        }
    })
    .collect()
}

pub(super) fn select<'a>(row: &'a Component, data: &Value) -> Result<Offer<'a>> {
    let which = field(data, "offer");
    let list = offers(row, &BTreeMap::new());
    let mut choices = list
        .into_iter()
        .filter(|o| data["version"] == o.version && (which.is_empty() || which == o.kind));
    let choice = choices
        .next()
        .ok_or(crate::language::Msg("server.automation.version_list"))?;
    ensure!(
        choices.next().is_none(),
        crate::language::Msg("server.automation.update")
    );
    Ok(choice)
}

pub(super) fn rule_offers<'a>(
    inv: &'a Inventory,
    prefs: &BTreeMap<String, Reminder>,
    summary: &mut super::UpdateSummary,
) -> BTreeMap<String, &'a str> {
    let mut selected = BTreeMap::new();
    let images = linked_images(inv);
    for row in &inv.rows {
        if !fresh(row.checked.unwrap_or(inv.checked))
            || matches!(row.status.as_str(), "unknown" | "error" | "observed")
        {
            continue;
        }
        for offer in offers(row, prefs).into_iter().filter(|o| !o.snoozed) {
            summary.add(row.important, || offer.summary(row, &images));
            selected.insert(offer.id, offer.version);
        }
    }
    selected
}

#[cfg(test)]
pub(super) fn actionable<'a>(
    inv: &'a Inventory,
    prefs: &BTreeMap<String, Reminder>,
) -> BTreeMap<String, &'a str> {
    rule_offers(inv, prefs, &mut super::UpdateSummary::default())
}

#[cfg(test)]
mod tests {
    use super::super::{Store, notifications};
    use super::*;
    use serde_json::json;

    #[test]
    fn old_app_captions_cannot_hide_recipe_and_image_offers_or_be_reused_as_app_versions()
    -> Result<()> {
        let id = "tools:prod";
        let mut apps = json!([{"id":id,"template":"it-tools","image_tag":"1.0.3","version":"7.0.0",
            "runtime":{"release":"initial"},"template_images":{"enabled":true,"repository":"team/tools",
            "selected_tag":"1.0.3","app_digest":format!("sha256:{}", "a".repeat(64))}}]);
        let inventory = |apps: &Value| {
            Inventory::build(
                &json!({"id":"local","template_image_tags":true}),
                super::super::Scan::default(),
                &json!({}),
                apps,
            )
        };
        let mut inv = inventory(&apps)?;
        let mut image = Component::new(
            "image",
            "app",
            field(&apps[0]["template_images"], "app_digest"),
            "team/tools:1.0.3",
        );
        image.project = id.into();
        image.template_image_tags = true;
        image.next_tag = "1.0.4".into();
        image.status = "new-tag".into();
        inv.rows.push(image);
        let app = inv.rows.iter().position(|row| row.kind == "app").unwrap();
        let template = inv
            .rows
            .iter()
            .position(|row| row.kind == "template")
            .unwrap();
        inv.rows[template].candidate("7.0.1");
        mark_apps(&mut inv, &apps)?;
        let saved = json!(inv);
        let prefs = BTreeMap::new();
        let expected = actionable(&inv, &prefs);
        assert_eq!(expected.len(), 2);
        let legacy = || -> Result<Inventory> {
            let mut inv: Inventory = serde_json::from_value(saved.clone())?;
            inv.rows[app].version = "7.0.0".into();
            inv.rows[app].independent_app_version = false;
            inv.rows[app].status = "observed".into();
            Ok(inv)
        };
        let mut offline = legacy()?;
        let mut linked = Component::new("service", "worker", "7.0.0", "systemd");
        linked.link = offline.rows[app].key();
        offline.rows.push(linked);
        let offline: Inventory = serde_json::from_value(json!(offline))?;
        assert!(offline.rows[app].version.is_empty());
        assert!(offline.rows.last().unwrap().version.is_empty());
        assert_eq!(actionable(&offline, &prefs), expected);
        let mut reused = inventory(&apps)?;
        reuse_apps(&mut reused, &apps, legacy()?)?;
        let mut reconciled = legacy()?;
        reconcile_templates(&mut reconciled, &apps)?;
        for view in [&reused, &reconciled] {
            assert_eq!(view.rows[app].version, "");
            assert_eq!(view.rows[app].status, "unknown");
            assert_eq!(view.rows[template].version, "7.0.0");
            assert_eq!(actionable(view, &prefs), expected);
        }
        apps[0]["template_images"]["app_version"] = json!("1.0.3");
        reconcile_templates(&mut reconciled, &apps)?;
        assert_eq!(reconciled.rows[app].version, "1.0.3");
        let stored: Inventory = serde_json::from_value(json!(reconciled))?;
        assert_eq!(stored.rows[app].version, "1.0.3");
        assert_eq!(actionable(&reconciled, &prefs), expected);
        apps[0]["image_tag"] = json!("1.0.4");
        apps[0]["template_images"] = Value::Null;
        reconcile_templates(&mut reconciled, &apps)?;
        assert!(reconciled.rows[app].version.is_empty());
        assert_eq!(reconciled.rows[template].version, "7.0.0");
        assert!(actionable(&reconciled, &prefs).is_empty());
        // A previous built-in with no explicit choice still has a recipe
        // version. Neither a package-only scan nor a read can reuse it.
        apps[0].as_object_mut().unwrap().remove("image_tag");
        apps[0]["template_hash"] = json!("previous");
        let mut old = legacy()?;
        mark_apps(&mut old, &apps)?;
        let mut partial = inventory(&apps)?;
        reuse_apps(&mut partial, &apps, old)?;
        let mut reconciled = legacy()?;
        mark_apps(&mut reconciled, &apps)?;
        reconcile_templates(&mut reconciled, &apps)?;
        for view in [&partial, &reconciled] {
            assert!(view.rows[app].version.is_empty());
            assert_eq!(view.rows[template].version, "7.0.0");
        }
        Ok(())
    }

    #[test]
    fn center_drops_only_the_old_instances_offers_after_selection_or_deployment() -> Result<()> {
        let image = |digit: &str| format!("sha256:{}", digit.repeat(64));
        let app = |id: &str| {
            json!({"id":id,"template":"it-tools","image_tag":"latest",
            "runtime":{"release":"initial"},
            "template_images":{"repository":"company/app","selected_tag":"latest","enabled":true,"app_digest":image("a")}})
        };
        let initial = json!([app("alpha:prod"), app("beta:prod")]);
        let mut inv = Inventory::default();
        for id in ["alpha:prod", "beta:prod"] {
            let mut row = Component::new("image", "app", &image("a"), "company/app:latest");
            row.template_image_tags = true;
            row.project = id.into();
            row.candidate(&image("b"));
            row.next_tag = "1.2.4".into();
            row.major = "2.0.0".into();
            inv.rows.push(row);
        }
        mark_apps(&mut inv, &initial)?;
        let beta = json!(inv.rows[1]);
        for deploy in [false, true] {
            let mut apps = initial.clone();
            if deploy {
                apps[0]["runtime"]["release"] = json!("next");
                apps[0]["template_images"]["app_digest"] = json!(image("b"));
            } else {
                apps[0]["image_tag"] = json!("1.2.3");
                apps[0]["template_images"]["selected_tag"] = json!("1.2.3");
            }
            let mut displayed: Inventory = serde_json::from_value(json!(inv))?;
            reconcile_templates(&mut displayed, &apps)?;
            let changed = &displayed.rows[0];
            assert!(offers(changed, &BTreeMap::new()).is_empty());
            assert_eq!(changed.checked, Some(0));
            assert_eq!(
                changed.source,
                if deploy {
                    "company/app:latest"
                } else {
                    "company/app:1.2.3"
                }
            );
            assert_eq!(changed.version, image(if deploy { "b" } else { "a" }));
            assert_eq!(json!(displayed.rows[1]), beta);
        }
        reconcile_templates(&mut inv, &json!([app("beta:prod")]))?;
        assert_eq!(inv.rows.len(), 1);
        assert_eq!(json!(inv.rows[0]), beta);
        Ok(())
    }

    #[tokio::test]
    async fn captions_do_not_change_reminders_and_each_channel_gets_the_full_target() -> Result<()>
    {
        use super::super::{catalog_component, update_summary};
        use crate::language::{Msg, Text, resolve};
        let original = catalog_component(
            &json!({"active":{"label":"Встроенный · 1.2.3","revision":0},"available":{"label":"Пример 2","revision":77}}),
        );
        let key = original.key();
        assert_eq!(key, "catalog:Каталог шаблонов::#77");
        let mut row = Component::new("template", "demo α", "1.2.3", "Git");
        row.candidate("Редакция 0123456789ab");
        row.labels.set(
            "available",
            Text {
                key: "server.versions.revision",
                args: json!({"hash":"0123456789ab"}),
            },
        );
        row.describe(Msg("server.versions.commit"));
        row.additional(Msg("server.versions.new_tag"));
        let selected = json!({"offer":"direct","version":row.available});
        let offer = select(&row, &selected)?;
        let mut inv = Inventory {
            node: "local".into(),
            checked: now(),
            rows: vec![row.clone()],
            ..Default::default()
        };
        let mut entries = BTreeMap::new();
        for n in 0..10 {
            entries.insert(
                n.to_string(),
                (offer.summary(&row, &BTreeMap::new()), n == 9),
            );
        }
        let summary = update_summary("hub", &entries.keys().cloned().collect(), &entries).unwrap();
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let node = crate::node::Node::new(db.clone(), std::path::PathBuf::new(), None);
        let notify = crate::notify::Notifications::default();
        db.save("channels",&json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true},"discord":{"enabled":true}},"rules":{"local":{"routes":{"updates":["mail","webhook","discord"]}}}})).await?;
        let before = notify.call(&node, "channels", json!({})).await?;
        for (tag, channel) in [("de", "mail"), ("ru", "discord")] {
            notify.call(&node,"channel-set",json!({"channel":channel,"config":{"language":tag,"language_revision":before["channels"][channel]["language_revision"]}})).await?;
        }
        notifications(&db, &notify, &inv, "hub").await?;
        inv.rows[0].describe(Msg("server.versions.unlisted"));
        notifications(&db, &notify, &inv, "hub").await?;
        let deliveries = notify.call(&node, "deliveries", json!({})).await?;
        let letters = deliveries.as_array().unwrap();
        assert_eq!(letters.len(), 3);
        let detection = db.events(Some("update".into()), 1).await?.remove(0);
        let at = crate::util::utc_stamp(detection["ts"].as_i64().unwrap());
        for (tag, title, revision, important) in [
            (
                "en",
                "Template catalog",
                "Revision 0123456789ab",
                "important",
            ),
            ("de", "Vorlagenkatalog", "Revision 0123456789ab", "wichtige"),
            ("ru", "Каталог шаблонов", "Редакция 0123456789ab", "важные"),
        ] {
            let lang = resolve("panel", tag);
            lang.scope(async {
                let mut view = json!(original);
                original.display(&mut view);
                assert_eq!(view["display"]["name"], title);
                assert_ne!(view["display"]["version"], Value::Null);
                assert_eq!(original.key(), key);
                let read = offer.public(&row);
                assert_eq!(read["display"]["version"], revision);
                assert_eq!(read["version"], selected["version"]);
                assert_eq!(select(&row, &selected).unwrap().id, offer.id);
                let body = Text::from_server(&json!(summary)).unwrap().render(lang);
                assert!(
                    body.contains(important)
                        && body.contains("10")
                        && body.matches(revision).count() == 8,
                    "{body}"
                );
                let sent = letters.iter().find(|row| row["language"] == tag).unwrap();
                assert!(field(sent, "message").contains(revision));
                let stamp = match tag {
                    "de" => "Erkannt",
                    "ru" => "Обнаружено",
                    _ => "Detected",
                };
                assert_eq!(
                    field(sent, "message").lines().nth(1).unwrap(),
                    format!("{stamp}  {}", at.render(lang))
                );
            })
            .await;
        }
        let huge = BTreeMap::from([("one".into(), (Text::literal("я".repeat(1800)), true))]);
        let compact = update_summary("hub", &huge.keys().cloned().collect(), &huge).unwrap();
        assert_eq!(compact.key, "server.versions.compact_important");
        Ok(())
    }

    fn application(name: &str) -> Component {
        let mut row = Component::new("app", name, "1.2.3", "Git");
        row.project = name.into();
        row
    }

    #[test]
    fn package_scan_only_keeps_unmodified_verified_deployments_with_original_time() -> Result<()> {
        let apps =
            json!([{"id":"gone"},{"id":"new","runtime":{"release":"1"}},{"id":"ok"},{"id":"old"}]);
        let mut saved = Inventory {
            rows: ["gone", "new", "ok", "old"]
                .into_iter()
                .map(application)
                .collect(),
            ..Default::default()
        };
        mark_apps(&mut saved, &apps)?;
        for row in &mut saved.rows {
            row.candidate("2.0.0");
            row.checked = Some(now() - if row.name == "old" { 49 * 3600 } else { 3600 });
        }
        let original = saved.rows[2].checked;
        let mut current = Inventory {
            checked: now(),
            rows: ["new", "ok", "old"].into_iter().map(application).collect(),
            ..Default::default()
        };
        reuse_apps(
            &mut current,
            &json!([{"id":"new","runtime":{"release":"2"}},{"id":"ok"},{"id":"old"}]),
            saved,
        )?;
        assert_eq!(current.rows.len(), 3);
        assert!(current.rows[0].available.is_empty());
        assert_eq!(current.rows[1].checked, original);
        assert!(current.rows[2].available.is_empty());
        assert_eq!(actionable(&current, &BTreeMap::new()).len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn snooze_and_notification_belong_to_the_checked_repository_and_service() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = crate::notify::Notifications::default();
        let mut row = Component::new("image", "app", "sha256:1", "acme/project:1.0");
        row.project = "shop:prod".into();
        row.service = "web".into();
        row.major = "2.0.0".into();
        row.status = "major".into();
        let id = select(&row, &json!({"version":"2.0.0","offer":"major"}))?.id;
        let prefs = BTreeMap::from([
            (
                id,
                Reminder {
                    version: "2.0.0".into(),
                    until: i64::MAX,
                },
            ),
            (
                "major|image:app::shop:prod".into(),
                Reminder {
                    version: "2.0.0".into(),
                    until: i64::MAX,
                },
            ),
        ]);
        db.save("reminders:local", &prefs).await?;
        let mut inv = Inventory {
            checked: now(),
            node: "local".into(),
            rows: vec![row],
            ..Default::default()
        };
        inv.rows[0].source = "docker.io/acme/project:1.1".into();
        inv.rows[0].deployment = "new-launch".into();
        assert!(actionable(&inv, &prefs).is_empty());
        notifications(&db, &notify, &inv, "local").await?;
        inv.rows[0].service = "other".into();
        assert_eq!(actionable(&inv, &prefs).len(), 1);
        inv.rows[0].service = "web".into();
        inv.rows[0].source = "registry.example:5000/acme/project:1.1".into();
        assert_eq!(actionable(&inv, &prefs).len(), 1);
        for _ in 0..2 {
            notifications(&db, &notify, &inv, "local").await?;
        }
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 1);
        inv.rows[0].source = "index.docker.io/acme/project@sha256:123".into();
        assert!(actionable(&inv, &prefs).is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn detected_version_waits_only_for_the_original_full_recipient() -> Result<()> {
        let notify = crate::notify::Notifications::default();
        for (used, replace) in [(63, false), (64, false), (64, true)] {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("updates.db");
            let db = Store::open(&path)?;
            let mut row = Component::new("image", "app", "sha256:1", "example:1.0");
            row.next_tag = "1.1".into();
            row.status = "available".into();
            let mut inv = Inventory {
                checked: now(),
                node: "local".into(),
                rows: vec![row],
                ..Default::default()
            };
            db.save("channels",&json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true,"secret":"https://example.invalid/a"}},
                "rules":{"local":{"routes":{"updates":["mail","webhook"]}}}})).await?;
            db.run(move |db|{
                for _ in 0..used{
                    db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(1,'webhook','local','old','waiting',1,0)",[])?;
                }
                Ok(())
            }).await?;
            notifications(&db, &notify, &inv, "Test box").await?;
            assert_eq!(
                db.load::<String>("available-sent:local").await?.is_some(),
                used == 63
            );
            drop(db);
            let db = Store::open(&path)?;
            if replace {
                let node = crate::node::Node::new(db.clone(), tmp.path().into(), None);
                for address in ["b", "a"] {
                    notify.call(&node,"channel-set",json!({"channel":"webhook","config":{"enabled":true,"secret":format!("https://example.invalid/{address}")}})).await?;
                }
            }
            db.run(|db| {
                db.execute(
                    "UPDATE deliveries SET state='sent' WHERE message='old' AND state='waiting'",
                    [],
                )?;
                Ok(())
            })
            .await?;
            for _ in 0..2 {
                notifications(&db, &notify, &inv, "Test box").await?;
            }
            inv.rows[0].next_tag = "1.2".into();
            notifications(&db, &notify, &inv, "Test box").await?;
            assert_eq!(db.events(Some("update".into()), 20).await?.len(), 2);
            db.run(move |db|{
                for dest in ["webhook","mail"] {
                    for version in ["1.1","1.2"] {
                        let n=db.query_row("SELECT COUNT(*) FROM deliveries WHERE channel=?1 AND instr(message,?2)>0",
                            rusqlite::params![dest,version],|row|row.get::<_,i64>(0))?;
                        assert_eq!(n,i64::from(!replace || dest=="mail" || version=="1.2"),"{dest}/{version}");
                    }
                }
                Ok(())
            }).await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn mixed_source_times_do_not_get_one_detection_timestamp() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = crate::notify::Notifications::default();
        db.save(
            "channels",
            &json!({"channels":{"mail":{"enabled":true}},
            "rules":{"local":{"routes":{"updates":["mail"]}}}}),
        )
        .await?;
        let mut inv = Inventory {
            node: "local".into(),
            checked: now() - 60,
            rows: vec![
                application("alpha"),
                Component::new("package", "tool", "1.0", "APT"),
            ],
            ..Default::default()
        };
        inv.rows[0].checked = Some(inv.checked - 3600);
        inv.rows[0].candidate("7.4.1");
        inv.rows[1].candidate("2.0");
        notifications(&db, &notify, &inv, "Test box").await?;
        inv.rows[0].checked = Some(inv.checked);
        inv.rows[0].candidate("7.4.2");
        inv.rows[1].candidate("2.1");
        notifications(&db, &notify, &inv, "Test box").await?;
        let events = db.events(Some("update".into()), 10).await?;
        assert_eq!(events.len(), 2);
        let rows = db
            .run(|db| {
                let mut query = db.prepare("SELECT message FROM deliveries ORDER BY id")?;
                Ok(query
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await?;
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("7.4.1") && rows[0].contains("2.0"));
        assert_eq!(rows[0], events[1]["message"]);
        assert!(!rows[0].contains("Detected"));
        let time = crate::util::utc_stamp(events[0]["ts"].as_i64().unwrap()).english();
        assert_eq!(
            rows[1],
            field(&events[0], "message").replacen('\n', &format!("\nDetected  {time}\n"), 1)
        );
        Ok(())
    }

    #[tokio::test]
    async fn pending_updates_survive_a_sibling_appearing_or_disappearing_and_restart() -> Result<()>
    {
        let notify = crate::notify::Notifications::default();
        for scenario in ["withdraw", "add", "temporarily-stale", "fresh-only"] {
            let tmp = tempfile::tempdir()?;
            let path = tmp.path().join("updates.db");
            let db = Store::open(&path)?;
            let mut inv = Inventory {
                checked: now(),
                node: "local".into(),
                rows: vec![application("alpha"), application("bravo")],
                ..Default::default()
            };
            inv.rows[0].candidate("7.4.1");
            if scenario == "withdraw" {
                inv.rows[1].candidate("8.3.2");
            }
            db.save(
                "channels",
                &json!({"channels":{"mail":{"enabled":true},"webhook":{"enabled":true}},
                "rules":{"local":{"routes":{"updates":["mail","webhook"]}}}}),
            )
            .await?;
            db.run(|db|{
                for _ in 0..64 {
                    db.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(1,'webhook','local','old','waiting',1,0)",[])?;
                }
                Ok(())
            }).await?;
            notifications(&db, &notify, &inv, "Test box").await?;
            if scenario == "withdraw" {
                inv.rows.pop();
            } else {
                inv.rows[1].candidate("8.3.2");
                if matches!(scenario, "temporarily-stale" | "fresh-only") {
                    inv.rows[0].status = "error".into();
                }
            }
            if scenario == "fresh-only" {
                db.run(|db| {
                    db.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
                    Ok(())
                })
                .await?;
            }
            notifications(&db, &notify, &inv, "Test box").await?;
            if scenario == "fresh-only" {
                let pending: super::super::Seen =
                    db.load("available-versions:local").await?.unwrap();
                let waiting = &pending.pending["webhook"].offers;
                assert_eq!(waiting.len(), 1);
                assert_eq!(pending.versions[waiting.first().unwrap()], "7.4.1");
                db.run(|db| {
                    let mut query = db
                        .prepare("SELECT message FROM deliveries WHERE instr(message,'8.3.2')>0")?;
                    let rows = query
                        .query_map([], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    assert_eq!(rows.len(), 2);
                    assert_eq!(rows[0], rows[1]);
                    assert!(!rows[0].contains("7.4.1"));
                    assert!(rows[0].contains("Detected  "));
                    Ok(())
                })
                .await?;
            }
            drop(db);
            let db = Store::open(&path)?;
            db.run(|db| {
                db.execute("UPDATE deliveries SET state='sent' WHERE message='old'", [])?;
                Ok(())
            })
            .await?;
            notifications(&db, &notify, &inv, "Test box").await?;
            inv.rows[0].candidate("7.4.1");
            for _ in 0..2 {
                notifications(&db, &notify, &inv, "Test box").await?;
            }
            let audits = db.events(Some("update".into()), 20).await?;
            assert_eq!(audits.len(), if scenario == "withdraw" { 1 } else { 2 });
            assert_eq!(
                audits
                    .iter()
                    .filter(|row| row["message"].as_str().unwrap().contains("7.4.1"))
                    .count(),
                1
            );
            db.run(move |db|{
                for channel in ["mail","webhook"] {
                    let count=|version:&str|db.query_row("SELECT COUNT(*) FROM deliveries WHERE channel=?1 AND instr(message,?2)>0",
                        rusqlite::params![channel,version],|row|row.get::<_,i64>(0));
                    assert_eq!(count("7.4.1")?,1,"{scenario} {channel}");
                    assert_eq!(count("8.3.2")?,i64::from(channel=="mail" || scenario!="withdraw"),"{scenario} {channel}");
                    let expected = match (channel, scenario) {
                        ("mail", "withdraw") | ("webhook", "fresh-only") => 1,
                        ("mail", _) => 2,
                        _ => 0,
                    };
                    assert_eq!(count("Detected  ")?,expected,"{scenario} {channel}");
                }
                Ok(())
            }).await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn ignoring_major_still_reports_digest_and_compatible_tag_once() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let notify = crate::notify::Notifications::default();
        let mut row = Component::new("image", "app", "sha256:1", "example:1.2.3");
        row.major = "2.0.0".into();
        row.status = "major".into();
        let choice = select(&row, &json!({"offer":"major","version":"2.0.0"}))?;
        let prefs = BTreeMap::from([(
            choice.id,
            Reminder {
                version: "2.0.0".into(),
                until: i64::MAX,
            },
        )]);
        db.save("reminders:local", &prefs).await?;
        let mut inv = Inventory {
            checked: now(),
            node: "local".into(),
            rows: vec![row],
            ..Default::default()
        };
        notifications(&db, &notify, &inv, "local").await?;
        assert!(db.events(Some("update".into()), 12).await?.is_empty());
        inv.rows[0].next_tag = "1.2.4".into();
        notifications(&db, &notify, &inv, "local").await?;
        inv.rows[0].candidate("sha256:2");
        assert_eq!(actionable(&inv, &prefs).len(), 2);
        for _ in 0..2 {
            notifications(&db, &notify, &inv, "local").await?;
        }
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 2);
        let seen: super::super::Seen = db.load("available-versions:local").await?.unwrap();
        assert_eq!(seen.versions.len(), 2);
        assert!(select(&inv.rows[0], &json!({"version":"2.0.0","offer":"tag"})).is_err());
        inv.rows[0].checked = Some(now() - 49 * 3600);
        inv.rows[0].next_tag = "1.2.5".into();
        notifications(&db, &notify, &inv, "local").await?;
        assert!(actionable(&inv, &prefs).is_empty());
        assert_eq!(db.events(Some("update".into()), 12).await?.len(), 2);
        Ok(())
    }
}
