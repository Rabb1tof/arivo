//! Independent, signed catalog. Both the index and individual documents are
//! signed. A deployment keeps just its own verifiable document, never a link
//! to a mutable on-disk YAML file.
use crate::{
    deploy::Config,
    node::Node,
    now, templates,
    util::{digest, field, text},
};
use anyhow::{Result, bail, ensure};
use ed25519_dalek::{Signature, VerifyingKey, pkcs8::DecodePublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

const KEY: &str = include_str!("../packaging/release.pub");
const INDEX: &str = "https://api.github.com/repos/Rabb1tof/arivo/releases?per_page=50";
const LIMIT: usize = 480 * 1024;
const ACTIVE: &str = "recipes:active";
const PRIOR: &str = "recipes:previous";
const NEXT: &str = "recipes:candidate";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    pub payload: String,
    pub signature: String,
}
impl Signed {
    fn verify(&self, key: &VerifyingKey) -> Result<()> {
        let sig = data_encoding::BASE64
            .decode(self.signature.as_bytes())
            .map_err(|e| crate::language::Msg("server.apps.signature_format").because(e))?;
        key.verify_strict(
            self.payload.as_bytes(),
            &Signature::from_slice(&sig)
                .map_err(|e| crate::language::Msg("server.apps.signature_format").because(e))?,
        )
        .map_err(|e| crate::language::Msg("server.apps.signature").because(e))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    format: String,
    revision: u64,
    label: String,
    minimum: String,
    entries: Vec<Signed>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    format: String,
    pub id: String,
    pub yaml: String,
    minimum: String,
    platforms: Vec<String>,
}
fn compatible(minimum: &str) -> Result<()> {
    let required = semver::Version::parse(minimum)?;
    ensure!(
        semver::Version::parse(env!("CARGO_PKG_VERSION"))? >= required,
        crate::language::Text {
            key: "server.checks.schema",
            args: serde_json::json!({"required": required.to_string()})
        }
    );
    Ok(())
}
fn document(proof: &Signed, key: &VerifyingKey) -> Result<Document> {
    ensure!(
        proof.payload.len() <= 112 * 1024,
        crate::language::Msg("server.apps.description_size")
    );
    proof.verify(key)?;
    let doc: Document = serde_json::from_str(&proof.payload)?;
    ensure!(
        doc.format == "arivo.recipe.v1"
            && doc.yaml.len() <= 96 * 1024
            && !doc.id.is_empty()
            && doc.id.len() <= 40
            && doc
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && (doc.id == "3x-ui" || crate::deploy::slug(&doc.id)),
        crate::language::Msg("server.apps.description")
    );
    compatible(&doc.minimum)?;
    ensure!(
        doc.platforms
            .iter()
            .any(|arch| arch == std::env::consts::ARCH),
        crate::language::Msg("server.apps.template_arch")
    );
    templates::validate_document(&doc.id, doc.yaml.as_bytes())?;
    Ok(doc)
}

pub fn bytes(cfg: &Config) -> Result<std::borrow::Cow<'_, [u8]>> {
    if let Some(source) = &cfg.installed_source {
        ensure!(
            cfg.recipe.is_none() && !cfg.template.is_empty() && cfg.template_hash == digest(source),
            crate::language::Msg("server.deploy.installed_revision")
        );
        return Ok(std::borrow::Cow::Borrowed(source));
    }
    if let Some(proof) = &cfg.recipe {
        let doc = document(proof, &VerifyingKey::from_public_key_pem(KEY)?)?;
        ensure!(
            doc.id == cfg.template,
            crate::language::Msg("server.apps.signature_target")
        );
        Ok(std::borrow::Cow::Owned(doc.yaml.into_bytes()))
    } else {
        Ok(std::borrow::Cow::Borrowed(templates::source(
            &cfg.template,
        )?))
    }
}
pub fn meta(cfg: &Config) -> Result<templates::Recipe> {
    templates::metadata(&bytes(cfg)?)
}

/// Recover a former built-in version only from the executor's private release.
/// A signed catalog document still has to verify with the embedded public key.
pub(crate) fn use_installed(cfg: &mut Config, source: &[u8]) -> Result<()> {
    let matched = !cfg.template_hash.is_empty() && cfg.template_hash == digest(source);
    ensure!(
        cfg.template_hash.is_empty() || matched,
        crate::language::Msg("server.deploy.installed_revision")
    );
    if cfg.recipe.is_none() && matched {
        cfg.installed_source = Some(source.to_vec());
    } else {
        ensure!(
            bytes(cfg)?.as_ref() == source,
            crate::language::Msg("server.deploy.installed_revision")
        );
    }
    Ok(())
}

fn parse(envelope: &Signed, key: &VerifyingKey) -> Result<Bundle> {
    ensure!(
        envelope.payload.len() <= LIMIT,
        crate::language::Msg("server.apps.catalog_size")
    );
    envelope.verify(key)?;
    let catalog: Bundle = serde_json::from_str(&envelope.payload)?;
    ensure!(
        catalog.format == "arivo.catalog.v1"
            && catalog.revision > 0
            && !catalog.entries.is_empty()
            && catalog.entries.len() <= 128,
        crate::language::Msg("server.apps.catalog_unsupported")
    );
    compatible(&catalog.minimum)?;
    ensure!(
        !catalog.label.is_empty()
            && catalog.label.len() < 64
            && catalog
                .label
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b".-_".contains(&v)),
        crate::language::Msg("server.apps.catalog_version")
    );
    let mut ids = BTreeSet::new();
    for proof in &catalog.entries {
        proof.verify(key)?;
        let item: Document = serde_json::from_str(&proof.payload)?;
        ensure!(
            ids.insert(item.id.clone()),
            crate::language::Msg("server.apps.duplicate")
        );
        ensure!(
            item.format == "arivo.recipe.v1"
                && !item.platforms.is_empty()
                && item
                    .platforms
                    .iter()
                    .all(|v| matches!(v.as_str(), "x86_64" | "aarch64")),
            crate::language::Msg("server.apps.format")
        );
        if item.platforms.iter().any(|a| a == std::env::consts::ARCH) {
            document(proof, key)?;
        }
    }
    Ok(catalog)
}

fn overlay(bundle: &Bundle, key: &VerifyingKey) -> Result<Vec<Value>> {
    let mut items = templates::list()?
        .as_array()
        .ok_or(crate::language::Msg("server.apps.recipes"))?
        .clone();
    for proof in &bundle.entries {
        let data: Document = serde_json::from_str(&proof.payload)?;
        if !data.platforms.iter().any(|a| a == std::env::consts::ARCH) {
            continue;
        }
        let doc = document(proof, key)?;
        let mut row = json!(templates::metadata(doc.yaml.as_bytes())?);
        row["id"] = json!(doc.id);
        row["hash"] = json!(digest(&doc.yaml));
        row["template_images"] =
            crate::template_tags::metadata(&doc.id, doc.yaml.as_bytes(), None)?;
        row["catalog"] = json!(bundle.label);
        row["recipe"] = json!(proof);
        if doc.id == "plainstats" {
            row["repo"] = json!(templates::PLAINSTATS_REPO);
            row["branch"] = json!(format!("v{}", field(&row, "version")));
        }
        if let Some(current) = items.iter_mut().find(|r| r["id"] == doc.id) {
            *current = row
        } else {
            items.push(row)
        }
    }
    ensure!(
        serde_json::to_vec(&items)?.len() < 800 * 1024,
        crate::language::Msg("server.apps.oversized")
    );
    Ok(items)
}
pub async fn available(node: &Node) -> Result<Value> {
    let key = VerifyingKey::from_public_key_pem(KEY)?;
    for slot in [ACTIVE, PRIOR] {
        if let Ok(Some(blob)) = node.db.load::<Signed>(slot).await
            && let Ok(bundle) = parse(&blob, &key)
            && let Ok(items) = overlay(&bundle, &key)
        {
            return Ok(Value::Array(items));
        }
    }
    templates::list()
}
pub async fn selected(node: &Node, id: &str) -> Result<Value> {
    available(node)
        .await?
        .as_array()
        .and_then(|list| list.iter().find(|r| r["id"] == id).cloned())
        .ok_or_else(|| crate::language::Msg("server.apps.server_template").into())
}
pub fn applied(cfg: &Config) -> Result<Value> {
    let stored = bytes(cfg)?;
    let mut row = json!(templates::metadata(&stored)?);
    row["id"] = json!(cfg.template);
    row["hash"] = json!(digest(&stored));
    if cfg.template_hash.is_empty() || cfg.template_hash == row["hash"] {
        row["template_images"] =
            crate::template_tags::metadata(&cfg.template, &stored, cfg.image_tag.as_deref())?;
    }
    if !cfg.template_hash.is_empty() && row["hash"] == cfg.template_hash {
        row["data_volumes"] = json!(
            serde_saphyr::from_slice::<Value>(&stored)
                .ok()
                .and_then(|v| v["volumes"].as_object().map(|volumes| volumes
                    .keys()
                    .filter(|n| crate::util::ident(n).is_ok())
                    .cloned()
                    .collect::<Vec<_>>()))
                .unwrap_or_default()
        );
    }
    if let Some(proof) = &cfg.recipe {
        row["recipe"] = json!(proof);
    }
    if !cfg.repo.is_empty() {
        row["repo"] = json!(cfg.repo);
        row["branch"] = json!(cfg.branch);
    }
    Ok(row)
}

#[derive(Clone, Copy)]
pub(crate) enum Download {
    Releases,
    Catalog,
}

// Fetching a release or asset is idempotent. Only repeat transient reads,
// never a validation, activation, policy denial or rate limit.
pub(crate) async fn download(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    source: Download,
) -> Result<Vec<u8>> {
    let transfer = || async {
        let mut reply = client.get(url).send().await?.error_for_status()?;
        let mut body = Vec::new();
        while let Some(chunk) = reply.chunk().await? {
            ensure!(
                body.len() + chunk.len() <= limit,
                match source {
                    Download::Catalog => crate::language::Msg("server.apps.catalog_response"),
                    Download::Releases => crate::language::Msg("server.apps.release_size"),
                }
            );
            body.extend_from_slice(&chunk);
        }
        Ok::<_, anyhow::Error>(body)
    };
    let mut result = transfer().await;
    for delay in [300, 900] {
        let Some(error) = result
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<reqwest::Error>())
        else {
            break;
        };
        if !error.is_connect()
            && !error.is_timeout()
            && !error.is_body()
            && !error
                .status()
                .is_some_and(|s| matches!(s.as_u16(), 502..=504))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
        result = transfer().await;
    }
    result.map_err(|error| {
        let Some(e) = error.downcast_ref::<reqwest::Error>() else {
            return error;
        };
        if let Some(code) = e.status() {
            return crate::language::Text {
                key: match source {
                    Download::Catalog => "server.apps.catalog_http",
                    Download::Releases => "server.apps.release_http",
                },
                args: json!({"status":code.as_u16().to_string()}),
            }
            .into();
        }
        crate::language::Msg(match (source, e.is_timeout()) {
            (Download::Catalog, true) => "server.apps.github_timeout",
            (Download::Catalog, false) => "server.apps.catalog_connect",
            (Download::Releases, true) => "server.apps.release_timeout",
            (Download::Releases, false) => "server.apps.release_connect",
        })
        .into()
    })
}
const LEGACY_CATALOG: &str = "arivo-catalog.json";
const NETWORK_CATALOG: &str = "arivo-catalog-network.json";

fn release(index: &Value, preview: bool) -> Option<(&str, &str, &str)> {
    index
        .as_array()?
        .iter()
        .filter_map(|row| {
            let tag = field(row, "tag_name");
            if (!tag.starts_with("catalog-") && !tag.starts_with('v'))
                || tag.len() > 90
                || !tag
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
                || row["draft"] == true
                || (!preview && row["prerelease"] == true)
            {
                return None;
            }
            let assets = row["assets"].as_array()?;
            // Older releases and a release still uploading its assets may
            // advertise only the legacy file. Never fall back on a bad proof.
            let (name, asset) = [NETWORK_CATALOG, LEGACY_CATALOG]
                .into_iter()
                .find_map(|name| {
                    assets
                        .iter()
                        .find(|a| {
                            a["name"] == name
                                && a.get("state").is_none_or(|state| state == "uploaded")
                        })
                        .map(|a| (name, a))
                })?;
            // Catalog revisions use the source commit time. A delayed or
            // retried build can publish an older revision after a newer one.
            let published = field(row, "published_at");
            let commit = row["created_at"].as_str().unwrap_or(published);
            Some(((commit, published), tag, name, field(asset, "digest")))
        })
        .max_by_key(|r| r.0)
        .map(|(_, tag, name, hash)| (tag, name, hash))
}
async fn latest(
    client: &reqwest::Client,
    index: &str,
    base: &str,
    cached: [Option<Signed>; 2],
) -> Result<Signed> {
    let rows: Value = serde_json::from_slice(
        &download(client, index, 2 * 1024 * 1024, Download::Releases).await?,
    )?;
    let (tag, name, asset) = release(&rows, env!("CARGO_PKG_VERSION").contains('-'))
        .ok_or(crate::language::Msg("server.apps.unpublished"))?;
    let expected = asset.strip_prefix("sha256:");
    // A cached envelope still goes through stage(), including the index
    // and recipe signatures, compatibility and monotonic revision checks.
    if let Some(expected) = expected {
        for saved in cached.into_iter().flatten() {
            if digest(serde_json::to_vec(&saved)?) == expected {
                return Ok(saved);
            }
        }
    }
    let url = format!("{base}/{tag}/{name}");
    let bytes = download(client, &url, LIMIT + 128 * 1024, Download::Catalog).await?;
    ensure!(
        expected.is_none_or(|value| value == digest(&bytes)),
        crate::language::Msg("server.apps.catalog_digest")
    );
    Ok(serde_json::from_slice(&bytes)?)
}

fn embedded_label(version: &str) -> crate::language::Text {
    crate::language::Text {
        key: "server.catalog.embedded",
        args: json!({"version":version}),
    }
}

// Only the built-in catalog has revision zero. Never interpret a signed
// label or user text as a locale key. The v1 label stays stable internally
// for update history and previously saved reminder identities.
pub(crate) fn present(action: &str, status: &mut Value) {
    if action != "catalog-status" {
        return;
    }
    let Some(active) = status.get_mut("active") else {
        return;
    };
    let label = &active["labels"]["label"];
    let version = if label["key"] == "server.catalog.embedded" {
        label["args"]["version"].as_str()
    } else if label.is_null() {
        // Only a v1 built-in catalog can have this exact marker.
        field(active, "label").strip_prefix("Встроенный · ")
    } else {
        None
    };
    if active["revision"] == 0
        && let Some(version) = version.filter(|value| semver::Version::parse(value).is_ok())
    {
        let label = embedded_label(version);
        active["label"] = json!(label.to_string());
        active["labels"] = json!({"label":label});
    }
    if let Some(raw) = status["warning"].as_str().filter(|s| !s.is_empty()) {
        let message = crate::language::Text::from_server(&status["labels"]["warning"])
            .filter(|t| t.key == "server.catalog.fallback")
            .unwrap_or_else(|| crate::language::Text::original(raw));
        status["warning"] = json!(message.to_string());
        status["labels"] = json!({"warning":message});
    }
}

async fn status(node: &Node) -> Result<Value> {
    let key = VerifyingKey::from_public_key_pem(KEY)?;
    let version = env!("CARGO_PKG_VERSION");
    let mut result = json!({"checked":node.db.load::<i64>("recipes:checked").await?,
        "active":{"label":format!("Встроенный · {version}"),"revision":0,"labels":{"label":embedded_label(version)}}});
    for (name, slot) in [("active", ACTIVE), ("available", NEXT), ("previous", PRIOR)] {
        let loaded = node.db.load::<Signed>(slot).await;
        if matches!(loaded, Ok(None)) {
            continue;
        }
        if let Ok(Some(payload)) = loaded
            && let Ok(bundle) = parse(&payload, &key)
            && overlay(&bundle, &key).is_ok()
        {
            let description = json!({"label":bundle.label,"revision":bundle.revision,"count":bundle.entries.len(),"hash":digest(&payload.payload)});
            if name == "previous" && result["active"]["revision"] == 0 {
                result["active"] = description;
            } else {
                result[name] = description;
            }
        } else {
            let warning = crate::language::Msg("server.catalog.fallback");
            result["warning"] = json!(warning.english());
            result["labels"] = json!({"warning":warning.presentation()});
        }
    }
    Ok(result)
}
async fn stage(node: &Node, candidate: &Signed, key: &VerifyingKey) -> Result<Value> {
    let bundle = parse(candidate, key)?;
    let package = overlay(&bundle, key)?;
    let mut changes = Vec::new();
    let existing = available(node).await?;
    let old: BTreeMap<_, _> = existing
        .as_array()
        .ok_or(crate::language::Msg("server.apps.no_templates"))?
        .iter()
        .map(|r| (field(r, "id"), field(r, "hash")))
        .collect();
    for row in package {
        let id = field(&row, "id");
        if old.get(id).copied() != Some(field(&row, "hash")) {
            changes.push(id.to_owned());
        }
    }
    let highest = node
        .db
        .load::<u64>("recipes:highest")
        .await?
        .unwrap_or_default();
    if bundle.revision > highest {
        if let Ok(Some(prior)) = node.db.load::<Signed>(NEXT).await
            && let Ok(next) = parse(&prior, key)
        {
            ensure!(
                next.revision <= bundle.revision,
                crate::language::Msg("server.apps.catalog_newer")
            );
        }
        node.db.save(NEXT, candidate).await?;
        node.db.save("recipes:changes", &changes).await?;
    }
    node.db.save("recipes:checked", &now()).await?;
    Ok(
        json!({"label":bundle.label,"revision":bundle.revision,"changes":changes,"available":bundle.revision>highest}),
    )
}
async fn publish(node: &Node, key: &VerifyingKey, hash: &str) -> Result<Value> {
    let candidate = node
        .db
        .load::<Signed>(NEXT)
        .await?
        .ok_or(crate::language::Msg("server.apps.catalog_first"))?;
    ensure!(
        digest(&candidate.payload) == hash,
        crate::language::Msg("server.apps.catalog_refresh")
    );
    let bundle = parse(&candidate, key)?;
    let _ = overlay(&bundle, key)?;
    let verifier = *key;
    node.db
        .run(move |c| {
            let tx = c.transaction()?;
            let current = crate::store::get::<u64>(&tx, "recipes:highest")?.unwrap_or_default();
            ensure!(
                bundle.revision > current,
                crate::language::Msg("server.apps.installed")
            );
            if let Ok(Some(known)) = crate::store::get::<Signed>(&tx, ACTIVE)
                && parse(&known, &verifier).is_ok()
            {
                crate::store::put(&tx, PRIOR, &known)?;
            }
            let pending = crate::store::get::<Signed>(&tx, NEXT)?
                .ok_or(crate::language::Msg("server.apps.update_expired"))?;
            ensure!(
                candidate.payload == pending.payload && candidate.signature == pending.signature,
                crate::language::Msg("server.apps.catalog_changed")
            );
            crate::store::put(&tx, ACTIVE, &candidate)?;
            crate::store::put(&tx, "recipes:highest", &bundle.revision)?;
            tx.execute("DELETE FROM kv WHERE k='recipes:candidate'", [])?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    let detail = crate::language::Text {
        key: "server.catalog.applied",
        args: json!({"label":bundle.label}),
    };
    let audit = crate::store::Store::announcement_writer(
        crate::store::UpdatePage::Templates,
        None,
        &detail,
    );
    node.db.run(move |db| audit(db)).await?;
    Ok(json!({"applied":true,"version":bundle.label}))
}

pub(crate) async fn historical(
    node: &Node,
    item: &crate::deploy::Deployment,
    cfg: &mut Config,
) -> Result<Option<String>> {
    let old = &item.config;
    if old.recipe.is_some()
        || old.template_hash.is_empty()
        || old.template.is_empty()
        || digest(templates::source(&old.template)?) == old.template_hash
    {
        return Ok(None);
    }
    let changed = crate::language::Msg("server.deploy.installed_revision");
    ensure!(
        cfg.id() == old.id() && cfg.template == old.template && cfg.recipe.is_none(),
        changed
    );
    let reply = node
        .broker
        .run(crate::broker::Task::InstalledRecipe {
            id: old.id(),
            fingerprint: item.fingerprint()?,
        })
        .await?;
    let source = text(&reply, "source")?;
    let id = text(&reply, "app_digest")?;
    ensure!(
        source.len() <= 256 * 1024 && crate::versions::image_id(id),
        changed
    );
    cfg.template_hash.clone_from(&old.template_hash);
    use_installed(cfg, source.as_bytes())?;
    Ok(Some(id.into()))
}

pub async fn call(node: &Node, op: &str, data: &Value) -> Result<Value> {
    if op == "templates" {
        return available(node).await;
    }
    if op == "installed-recipe" {
        let item = node.deployment(text(data, "id")?).await?;
        let mut cfg = item.config.clone();
        let image = historical(node, &item, &mut cfg).await?;
        let mut description = applied(&cfg)?;
        if let Some(id) = image {
            description["template_images"]["app_digest"] = json!(id);
        }
        description["release"] = json!(item.runtime.release);
        return Ok(description);
    }
    if op == "catalog-status" {
        let mut info = status(node).await?;
        if !info["available"].is_null() {
            info["changes"] = json!(
                node.db
                    .load::<Vec<String>>("recipes:changes")
                    .await?
                    .unwrap_or_default()
            );
        }
        return Ok(info);
    }
    let _slot = node
        .checks
        .try_acquire()
        .map_err(|e| crate::language::Msg("server.ops.checking").because(e))?;
    let key = VerifyingKey::from_public_key_pem(KEY)?;
    match op {
        "catalog-check" => {
            let candidate = match data.get("package") {
                Some(package) => serde_json::from_value(package.clone())
                    .map_err(|e| crate::language::Msg("server.apps.catalog_file").because(e))?,
                None => {
                    let client = reqwest::Client::builder()
                        .user_agent("Arivo catalog")
                        .https_only(true)
                        .connect_timeout(Duration::from_secs(7))
                        .timeout(Duration::from_secs(20))
                        .build()?;
                    let fetch = latest(
                        &client,
                        INDEX,
                        "https://github.com/Rabb1tof/arivo/releases/download",
                        [
                            node.db.load(NEXT).await.ok().flatten(),
                            node.db.load(ACTIVE).await.ok().flatten(),
                        ],
                    );
                    tokio::time::timeout(Duration::from_secs(50), fetch)
                        .await
                        .map_err(|e| {
                            crate::language::Msg("server.apps.github_timeout").because(e)
                        })??
                }
            };
            stage(node, &candidate, &key).await
        }
        "catalog-apply" => publish(node, &key, text(data, "hash")?).await,
        _ => bail!(crate::language::Msg("server.apps.catalog_action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use ed25519_dalek::{Signer, SigningKey};
    fn signed(key: &SigningKey, value: Value) -> Signed {
        let payload = value.to_string();
        Signed {
            signature: data_encoding::BASE64.encode(&key.sign(payload.as_bytes()).to_bytes()),
            payload,
        }
    }
    fn bundle(key: &SigningKey, yaml: &str, revision: u64) -> Signed {
        let doc = signed(
            key,
            json!({"format":"arivo.recipe.v1","id":"demo","yaml":yaml,"minimum":"0.4.0","platforms":["x86_64","aarch64"]}),
        );
        signed(
            key,
            json!({"format":"arivo.catalog.v1","minimum":"0.4.0","label":"catalog-test","revision":revision,"entries":[doc]}),
        )
    }
    #[tokio::test]
    async fn status_only_localizes_the_builtin_version_and_keeps_external_labels() {
        let signed = json!({"label":"External-label.2","revision":2,"hash":"reviewed","count":1});
        let original = json!({"active":{"label":"Встроенный · 0.18.1-rc.2","revision":0},"available":signed,
            "previous":signed,"warning":"stale","labels":{"warning":crate::language::Msg("server.catalog.fallback").presentation()}});
        for (tag, caption, warning) in [
            ("en", "Built-in", "last verified catalog"),
            ("ru", "Встроенный", "последний проверенный каталог"),
            ("de", "Integriert", "letzten geprüften Katalog"),
        ] {
            let mut view = original.clone();
            crate::language::resolve("panel", tag)
                .scope(async { present("catalog-status", &mut view) })
                .await;
            assert_eq!(view["active"]["label"], format!("{caption} · 0.18.1-rc.2"));
            assert_eq!(view["active"]["revision"], 0);
            assert!(field(&view, "warning").contains(warning));
            assert_eq!(view["available"], signed);
            assert_eq!(view["previous"], signed);
            let mut active = json!({"active":signed});
            crate::language::resolve("panel", tag)
                .scope(async { present("catalog-status", &mut active) })
                .await;
            assert_eq!(active["active"], signed);
        }
    }

    #[tokio::test]
    async fn unsigned_incompatible_or_stale_documents_cannot_replace_a_verified_catalog()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let node = Node::new(
            crate::store::Store::open(&dir.path().join("db"))?,
            dir.path().into(),
            None,
        );
        let key = SigningKey::from_bytes(&rand::random());
        let public = key.verifying_key();
        let body = std::str::from_utf8(templates::source("uptime-kuma")?)?;
        let pkg = bundle(&key, body, 12);
        let added = overlay(&parse(&pkg, &public)?, &public)?;
        assert!(added.iter().any(|r| r["id"] == "demo"));
        assert!(parse(&pkg, &VerifyingKey::from_public_key_pem(KEY)?).is_err());
        let mut changed = pkg.clone();
        changed.payload.push(' ');
        assert!(parse(&changed, &public).is_err());
        assert!(compatible("999.0.0").is_err());
        assert!(
            parse(
                &bundle(
                    &key,
                    &body.replace("image:", "privileged: true\n    image:"),
                    13
                ),
                &public
            )
            .is_err()
        );
        let review = stage(&node, &pkg, &public).await?;
        assert_eq!(review["available"], true);
        assert!(publish(&node, &public, "changed").await.is_err());
        publish(&node, &public, &digest(&pkg.payload)).await?;
        assert_eq!(
            stage(&node, &bundle(&key, body, 11), &public).await?["available"],
            false
        );
        assert_eq!(node.db.load::<u64>("recipes:highest").await?, Some(12));
        assert!(status(&node).await?["warning"].is_string());
        assert_eq!(available(&node).await?, templates::list()?);
        node.db.save(ACTIVE, &json!({"truncated":true})).await?;
        assert_eq!(available(&node).await?, templates::list()?);
        assert!(status(&node).await?["warning"].is_string());
        assert!(node.deployments().await?.is_empty());
        Ok(())
    }
    #[test]
    #[ignore = "requires a catalog signed with a disposable key"]
    fn packaged_catalog_is_accepted() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var("ARIVO_CATALOG_FIXTURE")?);
        let key =
            VerifyingKey::from_public_key_pem(&std::fs::read_to_string(path.join("public"))?)?;
        let index: Signed = serde_json::from_slice(&std::fs::read(path.join("catalog.json"))?)?;
        let bundle = parse(&index, &key)?;
        assert_eq!(bundle.label, "catalog-test");
        let legacy = overlay(&bundle, &key)?;
        assert_eq!(bundle.minimum, "0.7.0-rc.1");
        for item in templates::list()?.as_array().unwrap() {
            if item["amd64"] == true && cfg!(target_arch = "aarch64") {
                continue;
            }
            let id = text(item, "id")?;
            let candidate = legacy
                .iter()
                .find(|r| r["id"] == id)
                .context("Missing legacy entry")?;
            assert_eq!(candidate["hash"], item["hash"]);
            if matches!(id, "headscale" | "adguard-home") {
                assert!(candidate.get("catalog").is_none());
            } else {
                assert_eq!(candidate["catalog"], "catalog-test");
            }
        }
        let network: Signed = serde_json::from_slice(&std::fs::read(path.join("network.json"))?)?;
        network.verify(&key)?;
        let expanded: Bundle = serde_json::from_str(&network.payload)?;
        assert_eq!(expanded.minimum, "0.16.0-rc.1");
        assert_eq!(expanded.revision, bundle.revision + 1);
        assert_eq!(expanded.entries.len(), bundle.entries.len() + 2);
        for proof in &expanded.entries {
            proof.verify(&key)?;
            let doc: Document = serde_json::from_str(&proof.payload)?;
            if matches!(doc.id.as_str(), "headscale" | "adguard-home") {
                assert_eq!(doc.minimum, expanded.minimum);
                templates::validate_document(&doc.id, doc.yaml.as_bytes())?;
            }
        }
        // Also run this signing fixture from a checkout before the release
        // bump, which must continue rejecting a newer executor requirement.
        if compatible(&expanded.minimum).is_err() {
            assert!(parse(&network, &key).is_err());
            return Ok(());
        }
        let rows = overlay(&parse(&network, &key)?, &key)?;
        for original in [&legacy, &rows] {
            let mut view = Value::Array(original.clone());
            templates::present(&mut view, crate::language::resolve("panel", "de"));
            for (translated, raw) in view.as_array().unwrap().iter().zip(original) {
                assert_eq!(translated["recipe"], raw["recipe"]);
                assert_eq!(translated["hash"], raw["hash"]);
                if let Some(value) = translated.get("recipe") {
                    let proof: Signed = serde_json::from_value(value.clone())?;
                    proof.verify(&key)?;
                    let doc: Document = serde_json::from_str(&proof.payload)?;
                    assert_eq!(translated["hash"], digest(doc.yaml.as_bytes()));
                }
            }
        }
        for item in templates::list()?.as_array().unwrap() {
            let id = text(item, "id")?;
            if item["amd64"] == true && cfg!(target_arch = "aarch64") {
                continue;
            }
            let candidate = rows
                .iter()
                .find(|r| r["id"] == id)
                .context("Missing template")?;
            ensure!(
                candidate["hash"] == item["hash"] && candidate["catalog"] == "catalog-test",
                "Mismatched recipe {id}"
            );
        }
        Ok(())
    }

    #[test]
    fn builtin_recipes_meet_catalog_restrictions() -> Result<()> {
        for item in templates::list()?.as_array().unwrap() {
            let id = text(item, "id")?;
            if item["amd64"] == true && cfg!(target_arch = "aarch64") {
                continue;
            }
            templates::validate_document(id, templates::source(id)?)
                .with_context(|| format!("Rejected built-in {id}"))?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_separate_signed_release_is_downloaded_and_checked_before_use() -> Result<()> {
        use axum::{Json, Router, routing::get};
        let signer = SigningKey::from_bytes(&rand::random());
        let package = bundle(
            &signer,
            std::str::from_utf8(templates::source("uptime-kuma")?)?,
            23,
        );
        let hash = format!("sha256:{}", digest(serde_json::to_vec(&package)?));
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let requests = reads.clone();
        let router = Router::new()
            .route("/releases",get(move ||async move{
                Json(json!([{"tag_name":"catalog-23","assets":[{"name":"arivo-catalog.json","digest":hash}]}]))
            }))
            .route("/catalog-23/arivo-catalog.json",get(move ||async move{
                requests.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
                Json(package)
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let worker = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let client = reqwest::Client::builder().no_proxy().build()?;
        let index = format!("{base}/releases");
        let fetched = latest(&client, &index, &base, [None, None]).await?;
        assert_eq!(parse(&fetched, &signer.verifying_key())?.revision, 23);
        let saved = latest(&client, &index, &base, [None, Some(fetched.clone())]).await?;
        assert_eq!(parse(&saved, &signer.verifying_key())?.revision, 23);
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        let mut tampered = saved;
        tampered.payload.push(' ');
        let recovered = latest(&client, &index, &base, [Some(tampered), None]).await?;
        assert_eq!(parse(&recovered, &signer.verifying_key())?.revision, 23);
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
        worker.abort();
        Ok(())
    }

    #[tokio::test]
    async fn catalog_retries_transient_reads_only_and_preserves_size_limit() -> Result<()> {
        use axum::{Router, http::StatusCode, routing::get};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let router = Router::new().route(
            "/{case}",
            get(
                move |axum::extract::Path(case): axum::extract::Path<String>| async move {
                    let tries = count.fetch_add(1, Ordering::SeqCst);
                    match case.as_str() {
                        "transient" if tries == 0 => (StatusCode::SERVICE_UNAVAILABLE, "temporary"),
                        "denied" => (StatusCode::FORBIDDEN, "private denial"),
                        "limit" => (StatusCode::TOO_MANY_REQUESTS, "rate limit"),
                        _ => (StatusCode::OK, "content"),
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let worker = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let client = reqwest::Client::builder().no_proxy().build()?;
        assert_eq!(
            download(
                &client,
                &format!("{base}/transient"),
                32,
                Download::Releases
            )
            .await?,
            b"content"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        for source in [Download::Catalog, Download::Releases] {
            for (path, status) in [
                ("denied", Some("403")),
                ("limit", Some("429")),
                ("size", None),
            ] {
                let before = calls.load(Ordering::SeqCst);
                let error = download(&client, &format!("{base}/{path}"), 3, source)
                    .await
                    .unwrap_err();
                let key = match (source, status) {
                    (Download::Catalog, Some(_)) => "server.apps.catalog_http",
                    (Download::Catalog, None) => "server.apps.catalog_response",
                    (Download::Releases, Some(_)) => "server.apps.release_http",
                    (Download::Releases, None) => "server.apps.release_size",
                };
                for tag in ["en", "de", "ru"] {
                    crate::language::resolve("panel", tag)
                        .scope(async {
                            let body = crate::problem::payload(&error, 400);
                            assert_eq!(body["presentation"]["key"], key);
                            let text = body["error"].as_str().unwrap();
                            if let Some(code) = status {
                                assert!(
                                    text.contains(&format!("HTTP {code}"))
                                        && text.contains("GitHub")
                                );
                            } else {
                                assert!(
                                    text.contains(match (source, tag) {
                                        (Download::Catalog, "ru") => "Слишком большой",
                                        (Download::Catalog, "de") => "zu groß",
                                        (Download::Catalog, _) => "too large",
                                        (Download::Releases, "ru") => "размер",
                                        (Download::Releases, "de") => "Downloadgröße",
                                        (Download::Releases, _) => "download limit",
                                    }),
                                    "{text}"
                                );
                            }
                            assert!(
                                !body.to_string().contains("private denial")
                                    && !body.to_string().contains(&base)
                            );
                        })
                        .await;
                }
                assert_eq!(calls.load(Ordering::SeqCst), before + 1);
            }
        }
        worker.abort();
        Ok(())
    }

    #[test]
    fn catalog_order_tracks_signed_revision_even_if_an_older_build_finishes_later() {
        let releases = json!([
            {"tag_name":"v0.11.0-rc.1","prerelease":true,
             "created_at":"2026-12-27T11:11:47Z","published_at":"2026-12-27T12:45:21Z",
             "assets":[{"name":"arivo-catalog.json","state":"uploaded"}]},
            {"tag_name":"v0.11.1-rc.1","prerelease":true,
             "created_at":"2026-12-27T11:56:30Z","published_at":"2026-12-27T12:39:15Z",
             "assets":[{"name":"arivo-catalog.json","state":"uploaded"}]},
            {"tag_name":"catalog-3","prerelease":false,
             "created_at":"2026-12-26T14:00:00Z","published_at":"2026-12-26T15:00:00Z",
             "assets":[{"name":"arivo-catalog.json","state":"uploaded"}]},
        ]);
        assert_eq!(release(&releases, true).unwrap().0, "v0.11.1-rc.1");
        assert_eq!(release(&releases, false).unwrap().0, "catalog-3");
        let mut pending = releases.clone();
        pending[1]["assets"][0]["state"] = json!("starter");
        assert_eq!(release(&pending, true).unwrap().0, "v0.11.0-rc.1");
        let mut updated = releases;
        updated[2]["created_at"] = json!("2026-12-27T12:00:00Z");
        updated[2]["published_at"] = json!("2026-12-27T12:01:00Z");
        assert_eq!(release(&updated, true).unwrap().0, "catalog-3");
    }

    #[test]
    fn only_a_published_catalog_asset_can_be_used() {
        let index = json!([{"tag_name":"v0.7.0-rc.1","prerelease":true,"assets":[{"name":"arivo-catalog.json"}]},
            {"tag_name":"../attacker","assets":[{"name":"arivo-catalog.json"}]}]);
        assert!(release(&index, false).is_none());
        assert_eq!(
            release(&index, true),
            Some(("v0.7.0-rc.1", LEGACY_CATALOG, ""))
        );
        for tag in ["v0.16.0-rc.1", "catalog-20261227"] {
            let partial = json!([{"tag_name":tag,"assets":[{"name":LEGACY_CATALOG,"digest":"legacy","state":"uploaded"},{"name":NETWORK_CATALOG,"state":"new"}]}]);
            assert_eq!(
                release(&partial, true),
                Some((tag, LEGACY_CATALOG, "legacy"))
            );
            let both = json!([{"tag_name":tag,"assets":[{"name":LEGACY_CATALOG,"digest":"legacy"},{"name":NETWORK_CATALOG,"digest":"complete"}]}]);
            assert_eq!(
                release(&both, true),
                Some((tag, NETWORK_CATALOG, "complete"))
            );
        }
    }
}
