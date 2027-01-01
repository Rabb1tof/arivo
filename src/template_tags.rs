//! A tag is an instance preference. Only the executor's recipe supplies the
//! repositories, service names, variants and any mandatory digest pins.
use crate::{
    connections::registry, deploy::Config, language::Msg, template_update::repository, util::field,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

const INVALID: Msg = Msg("server.recipe_update.invalid_tag");
const FIXED: Msg = Msg("server.recipe_update.fixed_tag");
const LINKED: Msg = Msg("server.recipe_update.linked_tag");
const VARIANT: Msg = Msg("server.recipe_update.variant");
const MIGRATION: Msg = Msg("server.recipe_update.upgrade_path");

pub(crate) fn validate_tag(tag: &str) -> Result<()> {
    ensure!(
        tag.len() <= 128
            && tag
                .as_bytes()
                .first()
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            && tag
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        INVALID
    );
    Ok(())
}

// Keep the same stable version families as the catalog publisher. In
// particular, 17.12-alpine and 17.12.0-alpine are different tag streams.
#[derive(Clone, Copy)]
struct Release<'a> {
    number: (u64, u64, u64),
    prefixed: bool,
    patch: bool,
    variant: &'a str,
}

fn release(tag: &str) -> Option<Release<'_>> {
    fn component(part: &str) -> Option<u64> {
        if (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    }
    let (version, variant) = tag.split_once('-').unwrap_or((tag, ""));
    if !matches!(variant, "" | "alpine" | "apache" | "standalone") {
        let php = variant.strip_prefix("php")?.strip_suffix("-apache")?;
        let (major, minor) = php.split_once('.')?;
        component(major)?;
        component(minor)?;
    }
    if variant.is_empty() && tag.contains('-') {
        return None;
    }
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.');
    let major = component(parts.next()?)?;
    let minor = component(parts.next()?)?;
    let patch = parts.next();
    let number = (major, minor, component(patch.unwrap_or("0"))?);
    parts.next().is_none().then_some(Release {
        number,
        prefixed: version.starts_with('v'),
        patch: patch.is_some(),
        variant,
    })
}

pub(crate) fn known(tag: &str) -> bool {
    release(tag).is_some()
}

pub(crate) fn group(id: &str) -> &'static [&'static str] {
    match id {
        "n8n" => &["app", "runner"],
        "immich" => &["app", "immich-machine-learning"],
        _ => &["app"],
    }
}

// These recipes own a database or require a specific upgrade path for
// persistent application data, even when installed without a tag override.
pub(crate) fn protects_data(id: &str) -> bool {
    matches!(
        id,
        "postgres"
            | "mariadb"
            | "redis"
            | "nextcloud"
            | "immich"
            | "n8n"
            | "wordpress"
            | "umami"
            | "uptime-kuma"
    )
}

pub(crate) fn coupled(id: &str, service: &str) -> bool {
    group(id).contains(&service)
}

fn reference<'a>(model: &'a Value, service: &str) -> Option<(&'a str, &'a str)> {
    let image = field(&model["services"][service], "image");
    let repo = repository(image);
    let tag = image
        .split('@')
        .next()?
        .strip_prefix(repo)?
        .strip_prefix(':')?;
    (crate::deploy::image(image) && !repo.is_empty() && validate_tag(tag).is_ok())
        .then_some((repo, tag))
}

// On a standalone database the app image itself owns the persistent data.
// In particular, PostgreSQL 18 moved its versioned data under a parent mount.
fn storage_matches(id: &str, model: &Value, tag: &str) -> bool {
    !matches!(id, "postgres" | "mariadb" | "redis")
        || release(tag)
            .is_some_and(|v| database_mount(id, &model["services"]["app"], v.number.0).is_some())
}

pub(crate) fn database_mount(id: &str, service: &Value, major: u64) -> Option<&'static str> {
    let path = match id {
        "postgres" => {
            let env = &service["environment"];
            if env.get("PGDATA").is_some()
                || env.as_array().is_some_and(|entries| {
                    entries
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|s| s == "PGDATA" || s.starts_with("PGDATA="))
                })
            {
                return None;
            }
            if major >= 18 {
                "/var/lib/postgresql"
            } else {
                "/var/lib/postgresql/data"
            }
        }
        "mariadb" => "/var/lib/mysql",
        "redis" => "/data",
        _ => return None,
    };
    service["volumes"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|mount| {
            let (volume, target) = mount.strip_suffix(":rw").unwrap_or(mount).split_once(':')?;
            (!volume.is_empty() && target == path).then_some(path)
        })
}

pub(crate) fn catalog_only(id: &str) -> Option<&'static str> {
    match id {
        "" => Some("unsupported"),
        "plainstats" => Some("source"),
        "wg-easy" | "amneziawg" | "headscale" | "adguard-home" => Some("pinned"),
        _ if crate::templates::source(id).is_err() => Some("unsupported"),
        _ => None,
    }
}

// Catalog pins authenticate individual images, not the compatibility of the
// services. A signed pair still needs the same explicit release on both sides.
pub(crate) fn check_group(id: &str, model: &Value) -> Result<()> {
    if group(id).len() == 1 {
        return Ok(());
    }
    let (_, tag) = reference(model, "app").ok_or(LINKED)?;
    compatible(id, tag, tag)?;
    for service in group(id) {
        let row = &model["services"][service];
        ensure!(
            row.get("build").is_none()
                && reference(model, service).is_some_and(|(_, t)| t == tag)
                && field(row, "image")
                    .split_once('@')
                    .is_none_or(|(_, hash)| crate::versions::image_id(hash)),
            LINKED
        );
    }
    Ok(())
}

// The signed template supplies a complete group, even when the user has
// selected just one tag. A missing companion can never become an app-only update.
fn restriction(id: &str, model: &Value) -> Option<&'static str> {
    if let Some(reason) = catalog_only(id) {
        return Some(reason);
    }
    let Some((_, tag)) = reference(model, "app") else {
        return Some("unsupported");
    };
    if check_group(id, model).is_err() {
        return Some("linked");
    }
    if group(id)
        .iter()
        .any(|name| field(&model["services"][name], "image").contains('@'))
    {
        return Some("pinned");
    }
    if model["services"]["app"].get("build").is_some() {
        return Some("unsupported");
    }
    (!storage_matches(id, model, tag)).then_some("migration")
}

fn latest_limit(id: &str) -> &'static str {
    match id {
        "n8n" | "immich" => "linked",
        "postgres" | "mariadb" | "redis" => "database",
        "wordpress" => "variant",
        // Uptime Kuma's latest still targets v1. Nextcloud upgrades require
        // checking each major version and its final point release separately.
        "uptime-kuma" | "nextcloud" => "migration",
        "outline" => "no_latest",
        _ => "",
    }
}

pub(crate) fn metadata(id: &str, raw: &[u8], selected: Option<&str>) -> Result<Value> {
    let model: Value = serde_saphyr::from_slice(raw)?;
    let (repo, catalog) = reference(&model, "app").unwrap_or_default();
    let disabled = restriction(id, &model);
    let reason = disabled.unwrap_or_else(|| latest_limit(id));
    let mut meta = json!({
        "repository":repo, "catalog_tag":catalog, "selected_tag":selected.unwrap_or(catalog),
        "enabled":disabled.is_none(), "latest":reason.is_empty(),
        "services":group(id), "reason":reason
    });
    if disabled.is_none() && group(id).len() > 1 {
        for service in group(id) {
            meta["repositories"][service] = json!(reference(&model, service).ok_or(LINKED)?.0);
        }
    }
    Ok(meta)
}

fn compatible(id: &str, catalog: &str, tag: &str) -> Result<()> {
    validate_tag(tag)?;
    let old = release(catalog);
    let new = release(tag);
    match id {
        "n8n" | "immich" => {
            // A common alias can advance in one repository before the other.
            // Require a shared, full release tag for a multi-image change.
            ensure!(
                new.is_some_and(|v| v.patch
                    && v.variant.is_empty()
                    && (id != "n8n" || v.number >= (1, 111, 0))),
                LINKED
            );
        }
        "postgres" | "mariadb" | "redis" => {
            let (a, b) = old.zip(new).ok_or(MIGRATION)?;
            ensure!(a.variant == b.variant && a.patch == b.patch, VARIANT);
            ensure!(
                a.number.0 == b.number.0 && (id != "mariadb" || a.number.1 == b.number.1),
                MIGRATION
            );
        }
        "nextcloud" | "wordpress" => {
            let (a, b) = old.zip(new).ok_or(VARIANT)?;
            ensure!(
                a.variant == b.variant && b.variant.ends_with("apache"),
                VARIANT
            );
        }
        "uptime-kuma" => {
            let major = old
                .map(|v| v.number.0)
                .or_else(|| catalog.parse::<u64>().ok())
                .ok_or(MIGRATION)?;
            ensure!(
                new.is_some_and(|v| v.number.0 == major && v.variant.is_empty())
                    || tag == major.to_string(),
                MIGRATION
            );
        }
        "adminer" => ensure!(
            matches!(tag, "latest" | "standalone")
                || new.is_some_and(|v| matches!(v.variant, "" | "standalone")),
            VARIANT
        ),
        "outline" => ensure!(tag != "latest", VARIANT),
        "gitea" => ensure!(!tag.contains("rootless"), VARIANT),
        "filebrowser" => ensure!(!tag.contains("s6"), VARIANT),
        "open-webui" => ensure!(
            !tag.split('-')
                .any(|p| matches!(p, "cuda" | "rocm" | "ollama")),
            VARIANT
        ),
        _ => {}
    }
    Ok(())
}

pub(crate) fn apply(id: &str, model: &mut Value, tag: &str) -> Result<()> {
    if let Some(reason) = restriction(id, model) {
        return Err(match reason {
            "linked" => LINKED,
            "migration" => MIGRATION,
            _ => FIXED,
        }
        .into());
    }
    let (_, catalog) = reference(model, "app").ok_or(FIXED)?;
    compatible(id, catalog, tag)?;
    let mut images = Vec::new();
    for service in group(id) {
        let (repo, _) = reference(model, service).ok_or(LINKED)?;
        let image = format!("{repo}:{tag}");
        ensure!(crate::deploy::image(&image), INVALID);
        images.push((*service, image));
    }
    for (service, image) in images {
        model["services"][service]["image"] = json!(image);
    }
    Ok(())
}

pub(crate) fn transition(id: &str, before: &str, after: &str) -> Result<()> {
    compatible(id, before, after)?;
    if matches!(
        id,
        "postgres" | "mariadb" | "redis" | "nextcloud" | "immich"
    ) {
        let (a, b) = release(before).zip(release(after)).ok_or(MIGRATION)?;
        ensure!(b.number >= a.number, MIGRATION);
        // There is no trusted evidence of the final point release or of
        // completed background migrations in a container tag.
        ensure!(id != "nextcloud" || a.number.0 == b.number.0, MIGRATION);
    }
    Ok(())
}

pub(crate) fn candidates<'a>(
    id: &str,
    current: &str,
    tags: impl Iterator<Item = &'a str>,
) -> Value {
    let mut minor = None;
    let mut major = None;
    if let Some(now) = release(current) {
        for tag in tags {
            let Some(v) = release(tag) else { continue };
            if v.number <= now.number
                || v.prefixed != now.prefixed
                || v.patch != now.patch
                || v.variant != now.variant
                || transition(id, current, tag).is_err()
            {
                continue;
            }
            let slot = if v.number.0 == now.number.0 {
                &mut minor
            } else {
                &mut major
            };
            if slot.as_ref().is_none_or(|(old, _)| old < &v.number) {
                *slot = Some((v.number, tag));
            }
        }
    }
    json!({"tag":minor.map(|x|x.1), "major":major.map(|x|x.1), "incomplete":false})
}

fn shared_candidates(id: &str, current: &str, lists: &[BTreeSet<String>]) -> Value {
    if lists.len() != group(id).len() {
        return json!({"tag":null,"major":null,"incomplete":true});
    }
    let shared = lists[0]
        .iter()
        .filter(|tag| lists[1..].iter().all(|other| other.contains(*tag)));
    candidates(id, current, shared.map(String::as_str))
}

pub(crate) async fn discovery(root: &Path, cfg: &Config, model: &Value) -> Value {
    let id = cfg.template.as_str();
    let mut result = json!({"tag":null,"major":null,"incomplete":false});
    let Some((_, current)) = reference(model, "app") else {
        return result;
    };
    if !known(current) || restriction(id, model).is_some() {
        return result;
    }
    let mut lists = Vec::new();
    let mut incomplete = false;
    for name in group(id) {
        let image = field(&model["services"][name], "image");
        let link = cfg
            .connections
            .registries
            .get(registry::host(image))
            .map_or("", String::as_str);
        let Ok((tags, partial)) = registry::release_tags(root, image, &cfg.project, link).await
        else {
            result["incomplete"] = json!(true);
            return result;
        };
        incomplete |= partial;
        lists.push(tags);
    }
    result = shared_candidates(id, current, &lists);
    result["incomplete"] = json!(incomplete);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_release_pairs_still_require_the_same_version() -> Result<()> {
        for id in ["n8n", "immich"] {
            let mut model: Value = serde_saphyr::from_slice(crate::templates::source(id)?)?;
            let companion = group(id)[1];
            let mut paired = model.clone();
            for (service, digit) in [("app", "a"), (companion, "b")] {
                let (repo, tag) = reference(&model, service).unwrap();
                paired["services"][service]["image"] =
                    json!(format!("{repo}:{tag}@sha256:{}", digit.repeat(64)));
            }
            check_group(id, &paired)?;
            assert_eq!(restriction(id, &paired), Some("pinned"));
            let (repo, _) = reference(&model, companion).unwrap();
            paired["services"][companion]["image"] =
                json!(format!("{repo}:5.1.9@sha256:{}", "b".repeat(64)));
            assert!(check_group(id, &paired).is_err());
            model["services"][companion] = Value::Null;
            assert!(check_group(id, &model).is_err());
        }
        Ok(())
    }

    #[test]
    fn every_official_template_has_an_explicit_group_and_default() -> Result<()> {
        let rows = crate::templates::list()?;
        assert_eq!(rows.as_array().unwrap().len(), 24);
        for row in rows.as_array().unwrap() {
            let id = field(row, "id");
            let raw = crate::templates::source(id)?;
            let original: Value = serde_saphyr::from_slice(raw)?;
            let mut selected = original.clone();
            let meta = metadata(id, raw, None)?;
            let (choice, expected): (&str, &[&str]) = match id {
                "plainstats" | "wg-easy" | "amneziawg" | "headscale" | "adguard-home" => ("", &[]),
                "n8n" => ("2.50.20", &["app", "runner"]),
                "immich" => ("v4.0.2", &["app", "immich-machine-learning"]),
                "wordpress" => ("7.2.1-php8.5-apache", &["app"]),
                "nextcloud" => ("35.0.5-apache", &["app"]),
                "postgres" => ("17.13-alpine", &["app"]),
                "mariadb" => ("11.8.11", &["app"]),
                "redis" => ("8.8.7-alpine", &["app"]),
                "uptime-kuma" => ("2.5.14", &["app"]),
                "outline" => ("v1.13.1", &["app"]),
                "3x-ui" | "adminer" | "filebrowser" | "gitea" | "gost" | "it-tools"
                | "open-webui" | "telemt" | "umami" | "vaultwarden" => ("latest", &["app"]),
                _ => panic!("Classify the service group for {id}"),
            };
            assert_eq!(meta["selected_tag"], meta["catalog_tag"]);
            assert_eq!(row["template_images"], meta);
            assert_eq!(meta["enabled"], !expected.is_empty(), "{id}");
            assert_eq!(meta["latest"], choice == "latest", "{id}");
            if expected.is_empty() {
                assert!(apply(id, &mut selected, "1.2.3").is_err());
                assert_eq!(selected, original);
                continue;
            }
            assert_eq!(meta["services"], json!(expected));
            let current = field(&meta, "catalog_tag");
            assert_eq!(reference(&original, "app").unwrap().1, current);
            apply(id, &mut selected, choice)?;
            let mut wanted = original.clone();
            for name in expected {
                let repo = reference(&original, name).unwrap().0;
                wanted["services"][name]["image"] = json!(format!("{repo}:{choice}"));
            }
            assert_eq!(selected, wanted, "{id}");
            assert_eq!(metadata(id, raw, Some(choice))?["selected_tag"], choice);
            assert_eq!(metadata(id, raw, None)?["selected_tag"], current);
        }
        Ok(())
    }

    #[test]
    fn reject_invalid_or_incompatible_choices_before_modifying_the_model() -> Result<()> {
        for tag in [
            "",
            "-1",
            ".a",
            "foo:bar",
            "other/repo",
            "image@sha256:a",
            "v1\n",
            "☃",
            &"a".repeat(129),
        ] {
            assert!(validate_tag(tag).is_err(), "{tag}");
        }
        validate_tag(&"_".repeat(128))?;
        for (id, tag) in [
            ("n8n", "latest"),
            ("n8n", "1.110.9"),
            ("immich", "v4.1.0-cuda"),
            ("postgres", "18.0-alpine"),
            ("postgres", "17.13"),
            ("postgres", "latest"),
            ("redis", "9.0.0-alpine"),
            ("mariadb", "11.9.0"),
            ("nextcloud", "35.0.5-fpm"),
            ("wordpress", "7.2.1-php8.6-apache"),
            ("uptime-kuma", "latest"),
            ("outline", "latest"),
            ("adminer", "6.3.2-fastcgi"),
            ("gitea", "28.5.5-rootless"),
            ("filebrowser", "s6"),
            ("open-webui", "main-cuda"),
        ] {
            let mut model: Value = serde_saphyr::from_slice(crate::templates::source(id)?)?;
            let prior = model.clone();
            assert!(apply(id, &mut model, tag).is_err(), "{id} {tag}");
            assert_eq!(model, prior);
        }
        for service in [
            Value::Null,
            json!({"image":"n8nio/runners:2.1.0"}),
            json!({"image":format!("n8nio/runners:2.2.0@sha256:{}", "a".repeat(64))}),
        ] {
            let mut model =
                json!({"services":{"app":{"image":"n8nio/n8n:2.2.0"},"runner":service}});
            let prior = model.clone();
            assert!(apply("n8n", &mut model, "2.3.0").is_err());
            assert_eq!(model, prior);
        }
        for (id, before, after) in [
            ("postgres", "17.12-alpine", "17.10-alpine"),
            ("mariadb", "latest", "11.8.11"),
            ("nextcloud", "35.0.4-apache", "37.0.0-apache"),
            ("immich", "v4.0.1", "v4.0.0"),
        ] {
            assert!(transition(id, before, after).is_err());
        }
        transition("uptime-kuma", "2", "2.5.14")?;
        Ok(())
    }

    #[test]
    fn only_offer_later_versions_in_the_same_tag_stream() {
        let check =
            |id: &str, current: &str, tags: &[&str]| candidates(id, current, tags.iter().copied());
        assert_eq!(
            check(
                "it-tools",
                "1.2.3",
                &[
                    "v1.3.0",
                    "1.2.4",
                    "1.3.0-alpha",
                    "1.2.10",
                    "1.3",
                    "1.3.1-alpine",
                    "2.0.0"
                ]
            ),
            json!({"tag":"1.2.10","major":"2.0.0","incomplete":false})
        );
        assert_eq!(
            check(
                "postgres",
                "17.12-alpine",
                &["17.13-alpine", "17.14.0-alpine", "17.15", "18.0-alpine"]
            ),
            json!({"tag":"17.13-alpine","major":null,"incomplete":false})
        );
        assert_eq!(
            check(
                "wordpress",
                "7.2.0-php8.5-apache",
                &["7.2.1-php8.5-apache", "7.2.3-php8.6-apache"]
            )["tag"],
            "7.2.1-php8.5-apache"
        );
        for tag in [
            "latest",
            "main",
            "2024.10.22-7ca5933",
            "1.2.3-rc.1",
            "1.2.3-",
            "1.02.3",
            "1.2.3.4",
        ] {
            assert!(!known(tag));
            assert!(check("it-tools", tag, &["9999.1.0"])["major"].is_null());
        }
    }

    #[test]
    fn a_matching_tag_is_required_for_every_release_member() {
        for id in ["n8n", "immich"] {
            let mut lists = vec![BTreeSet::from([
                "2.3.0".into(),
                "2.4.0".into(),
                "3.0.0".into(),
            ])];
            assert_eq!(
                shared_candidates(id, "2.2.0", &lists),
                json!({"tag":null,"major":null,"incomplete":true})
            );
            lists.push(BTreeSet::from([
                "2.3.0".into(),
                "2.5.0".into(),
                "3.0.0".into(),
            ]));
            assert_eq!(
                shared_candidates(id, "2.2.0", &lists),
                json!({"tag":"2.3.0","major":"3.0.0","incomplete":false})
            );
        }
    }

    #[test]
    fn postgres_data_mount_must_match_the_installed_major() -> Result<()> {
        let mut model = json!({"services":{"app":{"image":"postgres:18.1-alpine","volumes":["db:/var/lib/postgresql/data"]}}});
        assert!(apply("postgres", &mut model, "18.2-alpine").is_err());
        model["services"]["app"]["volumes"] = json!(["db:/var/lib/postgresql:rw"]);
        for overrides in [json!({"PGDATA":"/outside"}), json!(["PGDATA=/outside"])] {
            let mut custom = model.clone();
            custom["services"]["app"]["environment"] = overrides;
            assert!(apply("postgres", &mut custom, "18.2-alpine").is_err());
        }
        apply("postgres", &mut model, "18.2-alpine")?;
        assert_eq!(model["services"]["app"]["image"], "postgres:18.2-alpine");
        Ok(())
    }

    #[tokio::test]
    async fn opaque_and_pinned_selections_need_no_registry_round_trip() -> Result<()> {
        let mut cfg: Config = serde_json::from_value(
            json!({"project":"p","instance":"prod","method":"compose","template":"it-tools"}),
        )?;
        for (template, image) in [
            ("it-tools", "company/app:latest"),
            ("wg-easy", "company/app:1.2.3"),
            ("it-tools", "company/app:1.2.3@sha256:abc"),
            ("n8n", "company/app:2.1.0"),
        ] {
            cfg.template = template.into();
            let model = json!({"services":{"app":{"image":image}}});
            assert_eq!(
                discovery(Path::new("/nonexistent"), &cfg, &model).await,
                json!({"tag":null,"major":null,"incomplete":false})
            );
        }
        Ok(())
    }
}
