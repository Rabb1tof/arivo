//! Personal templates are detached launch drafts, never trusted catalog entries.
//! Project values, connection IDs, host bindings and generated privileges are
//! absent from the draft, its receipt, the panel DB and API responses.
use crate::{
    broker::Task,
    code_profiles, compose,
    deploy::{self, Config, Deployment, Method},
    fleet::Fleet,
    language::{Labels, Msg, Text},
    node::Node,
    runtime,
    util::{digest, field, safe_file, text},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

const PREFIX: &str = "personal:";
const MAX_TEMPLATES: usize = 64;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    format: String,
    config: Config,
    fields: BTreeMap<String, String>,
    services: Vec<String>,
    volumes: Vec<String>,
    registries: Vec<String>,
    git_access: bool,
    require_start: bool,
    require_build: bool,
    domain: bool,
    derived: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    id: Uuid,
    name: String,
    node: String,
    origin: String,
    release: String,
    created: i64,
    plan: String,
    recipe: Draft,
}

fn image(value: &str) -> bool {
    deploy::image(value)
        && !value.starts_with("sha256:")
        && value
            .split_once('@')
            .is_none_or(|(_, hash)| crate::versions::image_id(hash))
}
fn variable(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 120
        && !key.as_bytes()[0].is_ascii_digit()
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
// These exact source labels are part of the v1 ticket. Never serialize
// translated fields into a draft or infer a purpose from arbitrary prose.
fn purpose(key: &str) -> &'static str {
    purpose_v1(key).0
}
fn purpose_v1(key: &str) -> (&'static str, Msg) {
    let upper = key.to_ascii_uppercase();
    if upper.contains("PASSWORD") {
        ("Пароль", Msg("server.trace.password"))
    } else if upper.contains("TOKEN") {
        ("Токен", Msg("server.personal.token"))
    } else if upper.contains("SECRET") || upper.ends_with("_KEY") {
        ("Секретный ключ", Msg("server.personal.secret"))
    } else if upper.ends_with("_URL") {
        ("Адрес подключения", Msg("server.personal.address"))
    } else if upper == "TZ" {
        ("Часовой пояс", Msg("server.review_field.zone"))
    } else {
        ("Значение приложения", Msg("server.personal.value"))
    }
}

fn field_caption(key: &str, raw: &str) -> Option<Text> {
    if !variable(key) {
        return None;
    }
    let (source, label) = purpose_v1(key);
    if raw == source {
        return Some(label.into());
    }
    // An alias is a generated name from free_key. A service name and its
    // variable are user data and never go through a language lookup.
    let (name, value) = raw.split_once(" · ")?;
    if !variable(name) {
        return None;
    }
    let (_, suffix) = key.rsplit_once('_')?;
    let index = suffix.parse::<usize>().ok()?;
    if index < 2 || index.to_string() != suffix {
        return None;
    }
    let expected = format!("{}_{suffix}", &name[..name.len().min(119 - suffix.len())]);
    let (source, label) = purpose_v1(name);
    if key != expected || value != source {
        return None;
    }
    Some(Text {
        key: "server.personal.alias",
        args: json!({"name":name,"purpose":label.presentation()}),
    })
}

fn present_fields(view: &mut Value) {
    let recipe = &view["recipe"];
    if recipe["format"] != "arivo.personal.v1" {
        return;
    }
    let Some(fields) = recipe["fields"].as_object().filter(|v| v.len() <= 128) else {
        return;
    };
    let mut labels = Labels::default();
    let mut display = json!({});
    for (name, raw) in fields {
        if let Some(text) = raw.as_str().and_then(|value| field_caption(name, value)) {
            display[name] = json!(text.to_string());
            labels.set(name, text);
        }
    }
    view["field_labels"] = json!(labels);
    view["display"] = json!({"fields":display});
}

fn present_metadata(item: &mut Value) {
    if !item.is_object() {
        return;
    }
    let mut keys = json!({});
    for (field, key) in crate::templates::PERSONAL_METADATA {
        if item[field] == key.english() {
            item[field] = json!(key);
            keys[field] = json!(key.0);
        }
    }
    item["metadata_keys"] = keys;
}

pub(crate) fn present(action: &str, value: &mut Value) {
    match action {
        "personal-preview" => {
            if let Some(fields) = value.as_object_mut() {
                fields.remove("field_labels");
                fields.remove("display");
            }
            present_fields(value);
        }
        "personal-templates" => {
            for item in value
                .get_mut("items")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                present_metadata(item);
            }
        }
        "personal-save" | "personal-template" => {
            present_metadata(value);
            if action == "personal-template" {
                present_fields(value);
            }
        }
        _ => {}
    }
}

fn environment_keys(env: &Value) -> Result<BTreeMap<String, Option<String>>> {
    let mut values = BTreeMap::new();
    if let Some(map) = env.as_object() {
        for (k, v) in map {
            values.insert(k.clone(), v.as_str().unwrap_or_default());
        }
    } else {
        for row in env
            .as_array()
            .ok_or(crate::language::Msg("server.apps.environment_type"))?
        {
            let raw = row
                .as_str()
                .ok_or(crate::language::Msg("server.apps.compose_vars"))?;
            let (k, v) = raw.split_once('=').unwrap_or((raw, ""));
            values.insert(k.into(), v);
        }
    }
    let mut keys = BTreeMap::new();
    for (name, original) in values {
        ensure!(
            variable(&name),
            crate::language::Msg("server.apps.variable_name")
        );
        // Preserve a plain interpolation but drop every default and message.
        // Each former literal becomes an independent, empty input.
        let reference = original
            .strip_prefix("${")
            .and_then(|v| v.strip_suffix('}'))
            .filter(|s| !s.contains(['{', '}']))
            .and_then(|s| s.split([':', '?', '-']).next())
            .filter(|s| variable(s));
        ensure!(
            reference.is_some() || !original.contains('$'),
            crate::language::Msg("server.apps.complex")
        );
        keys.insert(name, reference.map(str::to_owned));
    }
    Ok(keys)
}

fn free_key(base: &str, used: &mut BTreeSet<String>) -> Result<String> {
    ensure!(
        base.is_ascii(),
        crate::language::Msg("server.apps.variable_name")
    );
    let mut candidate = base[..base.len().min(120)].to_owned();
    let mut index = 1;
    while !used.insert(candidate.clone()) {
        index += 1;
        let suffix = format!("_{index}");
        candidate = format!("{}{}", &base[..base.len().min(120 - suffix.len())], suffix);
    }
    ensure!(
        variable(&candidate),
        crate::language::Msg("server.apps.variable_name")
    );
    Ok(candidate)
}

fn scrub_environments(
    services: &serde_json::Map<String, Value>,
    primary: &str,
    fields: &mut BTreeMap<String, String>,
) -> Result<BTreeMap<String, Value>> {
    // Discover every reference first, including references in later services
    // and expressions with defaults. Only variable names cross this boundary.
    let mut inputs = BTreeMap::new();
    let mut references = BTreeSet::new();
    for (name, row) in services {
        if let Some(environment) = row.get("environment") {
            let keys = environment_keys(environment)?;
            references.extend(keys.values().flatten().cloned());
            inputs.insert(name.as_str(), keys);
        }
    }
    let mut used = fields
        .keys()
        .chain(&references)
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut aliases = BTreeMap::new();
    if let Some(keys) = inputs.get(primary) {
        // Compose overlays panel inputs onto same-named variables of the
        // main service. Keep those names for their destinations and move
        // conflicting references to a single, independent input.
        used.extend(keys.keys().cloned());
        for (name, source) in keys {
            if references.contains(name) && source.as_ref() != Some(name) {
                let alias = free_key(name, &mut used)?;
                let label = fields.remove(name).unwrap_or_else(|| purpose(name).into());
                fields.insert(alias.clone(), format!("{name} · {label}"));
                aliases.insert(name.clone(), alias);
            }
        }
    }
    let mut result = BTreeMap::new();
    for (service, variables) in inputs {
        let mut safe = json!({});
        for (name, source) in variables {
            let key = if let Some(source) = source {
                aliases.get(&source).cloned().unwrap_or(source)
            } else if service == primary {
                name.clone()
            } else {
                let mut base = format!(
                    "{}_{}",
                    service.replace(['.', '-'], "_").to_ascii_uppercase(),
                    name
                );
                if base.starts_with(|c: char| c.is_ascii_digit()) {
                    base.insert(0, '_')
                }
                free_key(&base, &mut used)?
            };
            fields
                .entry(key.clone())
                .or_insert_with(|| format!("{service} · {name}"));
            ensure!(
                fields.len() <= 128,
                crate::language::Msg("server.deploy.variables")
            );
            safe[&name] = json!(format!("${{{key}:?}}"));
        }
        result.insert(service.into(), safe);
    }
    Ok(result)
}

fn scrub_inline(
    source: &[u8],
    primary: &str,
    fields: &mut BTreeMap<String, String>,
) -> Result<Value> {
    let doc: Value = serde_saphyr::from_slice(source)
        .map_err(|e| crate::language::Msg("server.deploy.compose_read").because(e))?;
    let services = doc["services"]
        .as_object()
        .ok_or(crate::language::Msg("server.apps.compose_services"))?;
    let mut environments = scrub_environments(services, primary, fields)?;
    let mut safe = json!({"services":{}});
    for group in ["networks", "volumes"] {
        if let Some(names) = doc[group].as_object() {
            for name in names.keys() {
                crate::util::ident(name)?;
                safe[group][name] = json!({});
            }
        }
    }
    for (name, row) in services {
        crate::util::ident(name)?;
        let mut service = json!({});
        for (k, v) in row
            .as_object()
            .ok_or(crate::language::Msg("server.apps.service"))?
        {
            let allowed = match k.as_str() {
                "environment" => {
                    service[k] = environments
                        .remove(name)
                        .ok_or(crate::language::Msg("server.apps.compose_vars"))?;
                    continue;
                }
                "ports" | "container_name" => continue,
                "image" => v.as_str().is_some_and(image),
                "init" | "read_only" | "tty" | "stdin_open" => v.is_boolean(),
                "restart" => matches!(
                    v.as_str(),
                    Some("no" | "always" | "unless-stopped" | "on-failure")
                ),
                "pull_policy" => matches!(
                    v.as_str(),
                    Some("always" | "never" | "missing" | "if_not_present")
                ),
                "networks" => v.as_array().is_some_and(|rows| {
                    rows.iter()
                        .all(|s| s.as_str().is_some_and(|n| safe["networks"][n].is_object()))
                }),
                "volumes" => v.as_array().is_some_and(|rows| {
                    rows.iter().all(|value| {
                        let Some((volume, path)) = value.as_str().and_then(|s| s.split_once(':'))
                        else {
                            return false;
                        };
                        let path = path
                            .split(':')
                            .next()
                            .unwrap_or_default()
                            .trim_start_matches('/');
                        safe["volumes"][volume].is_object() && safe_file(path).is_ok()
                    })
                }),
                "expose" => v.as_array().is_some_and(|list| {
                    list.iter().all(|p| {
                        p.as_str().is_some_and(|s| s.parse::<u16>().is_ok())
                            || p.as_u64().is_some_and(|n| n <= 65535)
                    })
                }),
                "depends_on" => v.as_array().is_some_and(|list| {
                    list.iter()
                        .all(|s| s.as_str().is_some_and(|k| services.contains_key(k)))
                }),
                "cap_drop" => v
                    .as_array()
                    .is_some_and(|list| list.iter().all(|s| s == "ALL")),
                "stop_grace_period" => v.as_str().is_some_and(|s| {
                    s.len() <= 12 && s.bytes().all(|c| c.is_ascii_digit() || b"hms".contains(&c))
                }),
                "cpus" => v.is_number(),
                "logging" => crate::containers::logs::compose(Some(v), Default::default()).is_ok(),
                _ => false,
            };
            ensure!(allowed, crate::language::Msg("server.apps.inline"));
            service[k] = v.clone();
        }
        safe["services"][name] = service;
    }
    Ok(safe)
}

fn compose_draft(recipe: &mut Draft, old: &Config, bytes: &[u8]) -> Result<()> {
    let plan = compose::plan(bytes, old, "source")
        .map_err(|e| crate::language::Msg("server.apps.source_review").because(e))?;
    recipe.volumes = plan.model["volumes"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys().cloned())
        .collect();
    recipe.services = plan.model["services"]
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys().cloned())
        .collect();
    if old.template.is_empty() && old.compose_yaml.is_empty() {
        return Ok(());
    }
    let cfg = &mut recipe.config;
    cfg.source = "compose.yaml".into();
    let raw = if old.template.is_empty() {
        scrub_inline(bytes, &plan.selected, &mut recipe.fields)?
    } else {
        // Only the original public signed document, never the resolved model
        // or the environment used to launch the source instance.
        let mut raw: Value = serde_saphyr::from_slice(bytes)
            .map_err(|e| crate::language::Msg("server.apps.template_file").because(e))?;
        raw.as_object_mut()
            .ok_or(crate::language::Msg("server.apps.check_template"))?
            .retain(|k, _| matches!(k.as_str(), "services" | "networks" | "volumes"));
        for service in raw["services"]
            .as_object_mut()
            .ok_or(crate::language::Msg("server.apps.services"))?
            .values_mut()
        {
            if let Some(obj) = service.as_object_mut() {
                obj.remove("ports");
                obj.remove("container_name");
            }
        }
        recipe.domain = crate::recipes::meta(old)?.domain;
        raw
    };
    cfg.compose_yaml = serde_json::to_string_pretty(&raw)?;
    let checked = compose::plan(cfg.compose_yaml.as_bytes(), cfg, "personal")
        .map_err(|e| Msg("server.apps.privileged").because(e))?;
    ensure!(
        checked.builds.is_empty(),
        crate::language::Msg("server.apps.ready_images")
    );
    for key in checked.missing {
        if !old.template.is_empty() && matches!(key.as_str(), "ARIVO_DOMAIN" | "ARIVO_LOCAL_HTTP") {
            recipe.domain |= key == "ARIVO_DOMAIN";
            recipe.derived.push(key);
        } else {
            ensure!(
                variable(&key),
                crate::language::Msg("server.apps.template_variables")
            );
            recipe
                .fields
                .entry(key.clone())
                .or_insert_with(|| purpose(&key).into());
        }
    }
    Ok(())
}

fn proposal(item: &Deployment, source: Option<&[u8]>) -> Result<Draft> {
    let old = &item.config;
    ensure!(
        !matches!(
            old.template.as_str(),
            "wg-easy"
                | "adguard-home"
                | "headscale"
                | "amneziawg"
                | "telemt"
                | "gost"
                | "3x-ui"
                | "outline"
                | "plainstats"
                | "adminer"
        ),
        crate::language::Msg("server.apps.special")
    );
    let mut project = old.project.chars().take(34).collect::<String>();
    project = format!("{}-copy", project.trim_end_matches('-'));
    let mut cfg: Config = serde_json::from_value(json!({
        "method":old.method,"project":project,"instance":"prod","repo":old.repo,
        "source":old.source,"port":old.port,"cpu":old.cpu,"memory":old.memory,"restart":old.restart,
    }))?;
    cfg.log_rotation = old.log_rotation;
    if !old.repo.is_empty() {
        cfg.branch = old.branch.clone();
        cfg.directory = old.directory.clone();
    } else if old.method == Method::Docker {
        ensure!(
            image(&old.source),
            crate::language::Msg("server.apps.image_link")
        );
    }
    if old.method == Method::Compose {
        cfg.service = old.service.clone();
    }
    if matches!(
        old.health.as_str(),
        "/" | "/health" | "/ready" | "/status" | "/healthz" | "/api/health"
    ) {
        cfg.health = old.health.clone();
    }
    if code_profiles::reusable(&old.start) {
        cfg.start = old.start.clone();
    }
    if code_profiles::reusable(&old.build) {
        cfg.build = old.build.clone();
    }
    let mut recipe = Draft {
        format: "arivo.personal.v1".into(),
        require_start: cfg.start != old.start,
        require_build: cfg.build != old.build,
        registries: old.connections.registries.keys().cloned().collect(),
        git_access: !old.connections.git.is_empty(),
        fields: old
            .env
            .keys()
            .map(|name| (name.clone(), purpose(name).into()))
            .collect(),
        services: vec![],
        volumes: vec![],
        derived: vec![],
        domain: false,
        config: cfg,
    };
    if old.method == Method::Compose {
        if !old.template.is_empty() {
            compose_draft(&mut recipe, old, &crate::recipes::bytes(old)?)?;
        } else if !old.compose_yaml.is_empty() {
            compose_draft(&mut recipe, old, old.compose_yaml.as_bytes())?;
        } else if let Some(bytes) = source {
            compose_draft(&mut recipe, old, bytes)?;
        }
    }
    validate(&recipe)?;
    Ok(recipe)
}

fn validate(recipe: &Draft) -> Result<()> {
    let mut check = recipe.config.clone();
    if recipe.require_start {
        check.start = "false".into();
    }
    check.validate()?;
    ensure!(
        recipe.fields.len() <= 128
            && recipe.fields.keys().all(|k| variable(k))
            && serde_json::to_vec(recipe)?.len() <= 320 * 1024,
        crate::language::Msg("server.apps.template_limit")
    );
    let config = &recipe.config;
    ensure!(
        recipe.format == "arivo.personal.v1"
            && config.env.is_empty()
            && config.connections.is_empty()
            && config.domains.is_empty()
            && config.ports.is_empty()
            && config.paths.is_empty()
            && config.publish == 0
            && config.bind == 0
            && !config.direct_public
            && !config.direct
            && config.template.is_empty()
            && config.recipe.is_none()
            && code_profiles::reusable(&config.start)
            && code_profiles::reusable(&config.build),
        crate::language::Msg("server.apps.not_portable")
    );
    if !config.compose_yaml.is_empty() {
        compose::plan(config.compose_yaml.as_bytes(), config, "review")
            .map_err(|e| crate::language::Msg("server.apps.compose_limits").because(e))?;
    }
    Ok(())
}

fn ticket(id: &str, release: &str, recipe: &Draft) -> Result<String> {
    Ok(digest(serde_json::to_vec(&(id, release, recipe))?))
}

fn preview(item: &Deployment, release: &str, source: Option<&[u8]>) -> Result<Value> {
    ensure!(
        item.runtime.release == release,
        crate::language::Msg("server.apps.release_changed")
    );
    let id = item.config.id();
    let recipe = proposal(item, source)?;
    Ok(json!({"id":id,"release":release,"plan":ticket(&id,release,&recipe)?,"recipe":recipe}))
}

pub(crate) fn executor(root: &Path, id: &str, release: &str) -> Result<Value> {
    let _lock = runtime::lock(root)?;
    let item = runtime::active(root, id)?;
    let cfg = &item.config;
    let source = if cfg.method == Method::Compose
        && cfg.compose_yaml.is_empty()
        && cfg.template.is_empty()
    {
        let path = runtime::control_dir(root, &item).join("compose-source.yaml");
        Some(
            runtime::read_limited(&path, 256 * 1024)
                .map_err(|e| crate::language::Msg("server.apps.missing_compose").because(e))?,
        )
    } else {
        None
    };
    preview(&item, release, source.as_deref())
}
pub(crate) async fn source(node: &Node, data: &Value) -> Result<Value> {
    let id = text(data, "id")?;
    let release = text(data, "release")?;
    if node.broker.enabled() {
        return node
            .broker
            .run(Task::PersonalPreview {
                id: id.into(),
                release: release.into(),
            })
            .await;
    }
    preview(&node.deployment(id).await?, release, None)
}

impl Saved {
    fn summary(&self) -> Value {
        let metadata = crate::templates::personal(
            &self.name,
            &self.recipe.config,
            self.recipe.fields.keys().cloned().collect(),
            self.recipe.domain,
        );
        let mut summary = json!(metadata);
        summary["id"] = json!(self.id);
        summary["created"] = json!(self.created);
        summary["node"] = json!(self.node);
        summary["origin"] = json!(self.origin);
        summary["plan"] = json!(self.plan);
        summary["hash"] = json!(self.plan);
        summary["method"] = json!(self.recipe.config.method);
        summary["git"] = json!(!self.recipe.config.repo.is_empty());
        summary["volumes"] = json!(self.recipe.volumes.len());
        summary
    }
}
async fn save(node: &Node, fleet: &Fleet, data: &Value) -> Result<Value> {
    let server = text(data, "node")?;
    let name = text(data, "name")?.trim();
    ensure!(
        (1..=64).contains(&name.chars().count())
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-()".contains(c)),
        crate::language::Msg("server.apps.name")
    );
    ensure!(
        data["confirm"] == true
            && data.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "id" | "node" | "release" | "name" | "plan" | "confirm"
            ))),
        crate::language::Msg("server.apps.save")
    );
    let origin = text(data, "id")?;
    let release = text(data, "release")?;
    let request = json!({"id":origin,"release":release});
    let mut result = if server == "local" {
        source(node, &request).await?
    } else {
        fleet.call(server, "personal-preview", &request).await?
    };
    let recipe: Draft = serde_json::from_value(result["recipe"].take())
        .map_err(|e| crate::language::Msg("server.apps.personal_agent").because(e))?;
    let plan = ticket(origin, release, &recipe)?;
    ensure!(
        result["id"] == origin
            && result["release"] == release
            && data["plan"] == plan
            && result["plan"] == plan,
        crate::language::Msg("server.apps.template_changed")
    );
    validate(&recipe)?;
    let saved = Saved {
        id: Uuid::new_v4(),
        name: name.into(),
        node: server.into(),
        created: crate::now(),
        origin: origin.into(),
        release: release.into(),
        plan,
        recipe,
    };
    let row = node
        .db
        .run(move |db| {
            let tx = db.transaction()?;
            let existing: Vec<Saved> = {
                let mut query = tx.prepare("SELECT v FROM kv WHERE k LIKE 'personal:%'")?;
                query
                    .query_map([], |r| r.get::<_, String>(0))?
                    .map(|r| Ok(serde_json::from_str(&r?)?))
                    .collect::<Result<_>>()?
            };
            if let Some(old) = existing
                .iter()
                .find(|r| r.name.to_lowercase() == saved.name.to_lowercase())
            {
                ensure!(
                    old.plan == saved.plan && old.node == saved.node,
                    crate::language::Msg("server.apps.name_conflict")
                );
                return Ok(old.summary());
            }
            ensure!(
                existing.len() < MAX_TEMPLATES,
                crate::language::Msg("server.apps.personal_limit")
            );
            tx.execute(
                "INSERT INTO kv(k,v) VALUES(?1,?2)",
                rusqlite::params![
                    format!("{PREFIX}{}", saved.id),
                    serde_json::to_string(&saved)?
                ],
            )?;
            tx.commit()?;
            Ok(saved.summary())
        })
        .await?;
    node.db
        .record_text(
            "project",
            None,
            Text {
                key: "server.personal.saved",
                args: json!({"name":name}),
            },
        )
        .await?;
    Ok(row)
}

async fn saved(node: &Node, data: &Value) -> Result<Option<Saved>> {
    let id = Uuid::parse_str(text(data, "id")?)
        .map_err(|e| crate::language::Msg("server.apps.personal").because(e))?;
    let server = field(data, "node");
    Ok(node
        .db
        .load::<Saved>(&format!("{PREFIX}{id}"))
        .await?
        .filter(|r| r.id == id && (server.is_empty() || r.node == server)))
}

// An instance can be removed or redeployed after the template was saved.
// Only the immutable origin on the panel is authoritative for delegated access.
pub(crate) async fn saved_origin(node: &Node, data: &Value) -> Result<Option<String>> {
    Ok(saved(node, data).await?.map(|row| row.origin))
}

pub(crate) async fn panel(node: &Node, fleet: &Fleet, op: &str, data: &Value) -> Result<Value> {
    if op == "personal-save" {
        return save(node, fleet, data).await;
    }
    // Authenticated API/MCP calls always specify their permitted source node.
    // Owners can also browse all their templates and use them elsewhere.
    let server = field(data, "node");
    if op == "personal-templates" {
        let mut items = node.db.list::<Saved>(PREFIX).await?;
        items.sort_by_key(|r| std::cmp::Reverse(r.created));
        return Ok(
            json!({"items":items.iter().filter(|r|server.is_empty()||r.node==server).map(Saved::summary).collect::<Vec<_>>()}),
        );
    }
    let saved = saved(node, data)
        .await?
        .ok_or(crate::language::Msg("server.apps.missing"))?;
    if op == "personal-template" {
        ensure!(
            ticket(&saved.origin, &saved.release, &saved.recipe)? == saved.plan,
            crate::language::Msg("server.apps.personal_changed")
        );
        validate(&saved.recipe)?;
        let mut detail = saved.summary();
        detail["recipe"] = json!(saved.recipe);
        return Ok(detail);
    }
    ensure!(
        op == "personal-delete" && data["confirm"] == true && data["plan"] == saved.plan,
        crate::language::Msg("server.apps.remove")
    );
    node.db.delete(&format!("{PREFIX}{}", saved.id)).await?;
    node.db
        .record_text(
            "project",
            None,
            Text {
                key: "server.personal.deleted",
                args: json!({"name":saved.name}),
            },
        )
        .await?;
    Ok(json!({"removed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn item(method: Method) -> Result<Deployment> {
        let config = serde_json::from_value(
            json!({"project":"store","instance":"prod","method":method,"service":"web",
            "source":"compose.yaml","port":8080,"memory":256,"cpu":0.5,"restart":"on-failure",
            "domains":["private.example.test"],"publish":18080,"bind":13000,
            "env":{"TOKEN":"private-token","PASSWORD":"private-password"},"health":"/check?token=private-value"}),
        )?;
        Ok(Deployment {
            config,
            runtime: crate::deploy::Runtime {
                release: "1".repeat(32),
                ..Default::default()
            },
        })
    }

    #[tokio::test]
    async fn v1_recipe_purposes_render_without_changing_user_data_or_ticket() -> Result<()> {
        let mut old = item(Method::Docker)?;
        old.config.source = "registry.example.test/team/app:1".into();
        old.config.env = BTreeMap::from([
            ("PASSWORD".into(), "hidden-password".into()),
            ("TOKEN".into(), "hidden-token".into()),
            ("DB_URL".into(), "hidden-address".into()),
            ("TZ".into(), "hidden-zone".into()),
            ("PRIVATE_KEY".into(), "hidden-key".into()),
            ("VALUE".into(), "hidden-value".into()),
        ]);
        let original = proposal(&old, None)?;
        assert_eq!(
            json!(original.fields),
            json!({"PASSWORD":"Пароль","TOKEN":"Токен","DB_URL":"Адрес подключения",
            "TZ":"Часовой пояс","PRIVATE_KEY":"Секретный ключ","VALUE":"Значение приложения"})
        );
        let id = old.config.id();
        let release = old.runtime.release.clone();
        let v1 = ticket(&id, &release, &original)?;
        let before = serde_json::to_vec(&original)?;
        let db = crate::store::Store::open(Path::new(":memory:"))?;
        let root = tempfile::tempdir()?;
        let node = Node::new(db.clone(), root.path().into(), None);
        let fleet = Fleet::new(db.clone());
        let saved = Saved {
            id: Uuid::new_v4(),
            name: "Токен".into(),
            node: "local".into(),
            origin: id.clone(),
            release: release.clone(),
            created: crate::now(),
            plan: v1.clone(),
            recipe: original,
        };
        let key = format!("{PREFIX}{}", saved.id);
        db.save(&key, &saved).await?;
        let stored = serde_json::to_vec(&saved)?;
        for (tag, password, zone, token, category) in [
            ("en", "Password", "Time zone", "Token", "My templates"),
            ("ru", "Пароль", "Часовой пояс", "Токен", "Мои"),
            ("de", "Passwort", "Zeitzone", "Token", "Meine Vorlagen"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let mut detail =
                        panel(&node, &fleet, "personal-template", &json!({"id":saved.id})).await?;
                    let mut draft = preview(&old, &release, None)?;
                    present("personal-template", &mut detail);
                    present("personal-preview", &mut draft);
                    assert_eq!(detail["category"], category);
                    assert_eq!(detail["name"], "Токен");
                    assert_eq!(detail["metadata_keys"]["notice"], "server.personal.notice");
                    for view in [detail, draft] {
                        assert_eq!(view["plan"], v1);
                        assert_eq!(view["display"]["fields"]["PASSWORD"], password);
                        assert_eq!(view["display"]["fields"]["TZ"], zone);
                        assert_eq!(view["display"]["fields"]["TOKEN"], token);
                        assert_eq!(
                            view["field_labels"]["PRIVATE_KEY"]["key"],
                            "server.personal.secret"
                        );
                        assert!(!view.to_string().contains("hidden-"));
                        let wire: Draft = serde_json::from_value(view["recipe"].clone())?;
                        assert_eq!(serde_json::to_vec(&wire)?, before);
                        validate(&wire)?;
                        assert_eq!(ticket(&id, &release, &wire)?, v1);
                    }
                    assert_eq!(
                        serde_json::to_vec(&db.load::<Saved>(&key).await?.unwrap())?,
                        stored
                    );
                    Ok::<_, anyhow::Error>(())
                })
                .await?;
        }
        let mut alias = json!({"recipe":{"format":"arivo.personal.v1","fields":{
            "TOKEN_2":"TOKEN · Токен","TOKEN_FOO":"TOKEN · Токен","REAL":"web · TOKEN",
            "CUSTOM":"Токен","OTHER":"user text","__proto__":"user text"
        }}});
        let untouched = alias["recipe"].clone();
        present("personal-preview", &mut alias);
        assert_eq!(alias["recipe"], untouched);
        assert_eq!(
            alias["display"]["fields"],
            json!({"TOKEN_2":"TOKEN · Token"})
        );
        assert_eq!(alias["field_labels"].as_object().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn reusable_rotation_copies_only_validated_local_settings() -> Result<()> {
        let mut old = item(Method::Compose)?;
        let policy = crate::containers::logs::Rotation {
            size_mib: 42,
            files: 4,
        };
        old.config.log_rotation = Some(policy);
        old.config.compose_yaml="services:\n  web:\n    image: site:stable\n    logging:\n      driver: local\n      options:\n        max-size: 4m\n".into();
        let data = preview(&old, &old.runtime.release, None)?;
        assert_eq!(data["recipe"]["config"]["log_rotation"], json!(policy));
        let cfg: Config = serde_json::from_value(data["recipe"]["config"].clone())?;
        let rendered = compose::plan(cfg.compose_yaml.as_bytes(), &cfg, "personal")?;
        assert_eq!(
            rendered.model["services"]["web"]["logging"],
            json!({"driver":"local","options":{"max-size":"4m","max-file":"4"}})
        );
        old.config.compose_yaml = old
            .config
            .compose_yaml
            .replace("max-size: 4m", "env: SECRET");
        assert!(preview(&old, &old.runtime.release, None).is_err());
        Ok(())
    }

    #[test]
    fn removes_interpolation_defaults_literals_public_ports_and_unrelated_extensions() -> Result<()>
    {
        let mut old = item(Method::Compose)?;
        old.config.compose_yaml = r#"services:
  web:
    image: site:test
    environment:
      TOKEN: ${TOKEN:-private-default}
      LABEL: private-label
      URL: https://user:private-pass@db.invalid
    volumes: [cache:/data]
    ports: ['8900:8080']
    depends_on: [database]
  database:
    image: db:test
    environment: ['DB_PASS=private-db', 'DB_USER=${USER:?}']
volumes:
  cache: {}
x-note: private-note
"#
        .into();
        let data = preview(&old, &old.runtime.release, None)?;
        let result = &data["recipe"];
        assert!(!result.to_string().contains("private"));
        assert!(!result.to_string().contains("8900"));
        assert_eq!(result["volumes"], json!(["cache"]));
        assert_eq!(result["config"]["publish"], 0);
        assert_eq!(result["config"]["bind"], 0);
        assert_eq!(result["config"]["domains"], json!([]));
        assert_eq!(result["config"]["env"], json!({}));
        assert_eq!(result["config"]["cpu"], 0.5);
        assert_eq!(result["config"]["memory"], 256);
        assert!(result["fields"]["DATABASE_DB_PASS"].is_string());
        assert!(result["fields"]["TOKEN"].is_string());
        let mut cfg: Config = serde_json::from_value(result["config"].clone())?;
        assert_ne!(cfg.id(), old.config.id());
        let source = cfg.compose_yaml.clone();
        let missing = compose::plan(source.as_bytes(), &cfg, "new")?.missing;
        assert!(missing.iter().any(|v| v == "TOKEN"));
        for key in missing {
            cfg.env.insert(key, "fresh".into());
        }
        assert!(
            compose::plan(source.as_bytes(), &cfg, "new")?
                .missing
                .is_empty()
        );
        let old_ticket = data["plan"].clone();
        old.config.cpu = 0.25;
        assert_ne!(
            preview(&old, &old.runtime.release, None)?["plan"],
            old_ticket
        );
        assert!(preview(&old, "stale", None).is_err());
        assert_eq!(old.config.env["TOKEN"], "private-token");
        Ok(())
    }

    #[test]
    fn inline_literals_keep_separate_inputs_from_current_and_later_references() -> Result<()> {
        let mut old = item(Method::Compose)?;
        old.config.env = BTreeMap::from([
            ("TOKEN".into(), "fixture-a".into()),
            ("TOKEN_2".into(), "fixture-b".into()),
            ("DB_VALUE_2".into(), "fixture-c".into()),
        ]);
        old.config.compose_yaml = r#"services:
  db:
    image: backend:test
    environment: ['VALUE=fixture-d', 'SHARED=${TOKEN}']
  web:
    image: frontend:test
    environment:
      TOKEN: fixture-e
      OTHER: ${TOKEN}
      DB_VALUE_4: ${DISPLAY}
  worker:
    image: worker:test
    environment:
      REUSE: ${TOKEN:?fixture-f}
      REF: ${DB_VALUE:-fixture-g}
      TAKEN: ${DB_VALUE_3}
      LATER: ${TOKEN_3}
"#
        .into();
        let draft = proposal(&old, None)?;
        assert!(!json!(draft).to_string().contains("fixture-"));
        let doc: Value = serde_json::from_str(&draft.config.compose_yaml)?;
        let env = |name: &str| &doc["services"][name]["environment"];
        assert_ne!(env("web")["TOKEN"], env("web")["OTHER"]);
        assert_eq!(env("web")["OTHER"], env("worker")["REUSE"]);
        assert_eq!(env("web")["OTHER"], env("db")["SHARED"]);
        assert_ne!(env("db")["VALUE"], env("worker")["REF"]);
        assert_eq!(env("web")["OTHER"], "${TOKEN_4:?}");
        assert_eq!(env("db")["VALUE"], "${DB_VALUE_5:?}");
        assert_eq!(env("worker")["REF"], "${DB_VALUE:?}");
        let mut cfg = draft.config;
        for key in draft.fields.keys() {
            cfg.env.insert(key.clone(), format!("input-{key}"));
        }
        let plan = compose::plan(cfg.compose_yaml.as_bytes(), &cfg, "new")?;
        assert!(plan.missing.is_empty());
        let services = &plan.model["services"];
        assert_eq!(services["web"]["environment"]["TOKEN"], "input-TOKEN");
        assert_eq!(services["web"]["environment"]["OTHER"], "${TOKEN_4:?}");
        assert_eq!(services["web"]["environment"]["DB_VALUE_4"], "${DISPLAY:?}");
        assert_eq!(services["db"]["environment"]["VALUE"], "${DB_VALUE_5:?}");
        assert!(services["web"]["environment"].get("DB_VALUE_5").is_none());
        Ok(())
    }

    #[test]
    fn generated_inputs_are_unique_after_normalizing_service_names_and_truncating() -> Result<()> {
        let long = "X".repeat(120);
        let services = json!({
            "2-db":{"environment":{"USER":"first"}},
            "2.db":{"environment":["USER=second"]},
            "other":{"environment":{(long.clone()):"third",(format!("{}Z",&long[..119])):"fourth"}},
            "web":{"environment":{"VALUE":"${_2_DB_USER}","KEEP":"${_2_DB_USER_2}","SAME":"${SAME}"}}
        });
        let mut fields = BTreeMap::new();
        let vars = scrub_environments(services.as_object().unwrap(), "web", &mut fields)?;
        assert_eq!(vars["2-db"]["USER"], "${_2_DB_USER_3:?}");
        assert_eq!(vars["2.db"]["USER"], "${_2_DB_USER_4:?}");
        assert_eq!(vars["web"]["SAME"], "${SAME:?}");
        assert_ne!(
            vars["other"][&long],
            vars["other"][format!("{}Z", &long[..119])]
        );
        assert_eq!(fields.len(), 7);
        assert!(fields.keys().all(|k| variable(k)));
        Ok(())
    }

    #[test]
    fn cannot_promote_custom_commands_or_inherit_catalog_privileges() -> Result<()> {
        let mut old = item(Method::Docker)?;
        old.config.source = "registry.example.test/team/app:1".into();
        old.config
            .connections
            .registries
            .insert("registry.example.test".into(), "hidden-credential".into());
        old.config.start = "exec run --token private-token".into();
        let draft = proposal(&old, None)?;
        assert!(
            draft.require_start
                && draft.config.start.is_empty()
                && draft.config.connections.is_empty()
        );
        assert_eq!(draft.registries, ["registry.example.test"]);
        assert!(!json!(draft).to_string().contains("hidden-credential"));
        old.config.source = "bad:token@private.invalid/image".into();
        assert!(proposal(&old, None).is_err());
        let mut app = item(Method::Compose)?;
        for extra in [
            "privileged: true",
            "cap_add: [NET_ADMIN]",
            "command: hidden",
            "volumes: [/tmp:/private]",
        ] {
            app.config.compose_yaml =
                format!("services:\n  web:\n    image: demo:1\n    {extra}\n");
            assert!(proposal(&app, None).is_err());
        }
        for id in ["wg-easy", "adguard-home", "headscale"] {
            app.config.template = id.into();
            assert!(
                proposal(&app, None)
                    .is_err_and(|e| e.to_string().contains("from the official catalog"))
            );
        }
        Ok(())
    }

    #[test]
    fn official_recipe_becomes_plain_compose_without_user_values_or_special_rights() -> Result<()> {
        let mut app = item(Method::Compose)?;
        app.config.service = "app".into();
        app.config.port = 0;
        app.config.publish = 0;
        app.config.bind = 0;
        app.config.domains.clear();
        app.config.health.clear();
        app.config.env =
            BTreeMap::from([("POSTGRES_PASSWORD".into(), "never-reuse-test-only".into())]);
        app.config.template = "postgres".into();
        app.config.source = "templates/postgres/compose.yaml".into();
        app.config.ports = crate::templates::get("postgres")?.ports;
        let draft = proposal(&app, None)?;
        assert!(draft.config.template.is_empty() && draft.config.recipe.is_none());
        assert_eq!(draft.fields["POSTGRES_PASSWORD"], "Пароль");
        assert!(!draft.config.compose_yaml.contains("never-reuse"));
        assert!(draft.config.ports.is_empty());
        assert_eq!(draft.volumes, ["data"]);
        Ok(())
    }

    #[test]
    fn executor_reads_only_the_frozen_source_and_preserves_a_file_reference() -> Result<()> {
        let old = item(Method::Compose)?;
        let root = tempfile::tempdir()?;
        let dir = runtime::control_dir(root.path(), &old);
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.parent().unwrap().join("active.json"),
            serde_json::to_vec(&old)?,
        )?;
        let source = "services:\n  web:\n    image: site:1\n    command: private-command\n    volumes: [store:/data]\nvolumes:\n  store: {}\n";
        fs::write(dir.join("compose-source.yaml"), source)?;
        let value = executor(root.path(), &old.config.id(), &old.runtime.release)?;
        assert!(!value.to_string().contains("private"));
        assert_eq!(value["recipe"]["config"]["source"], "compose.yaml");
        assert_eq!(value["recipe"]["volumes"], json!(["store"]));
        assert!(value["recipe"]["config"].get("compose_yaml").is_none());
        Ok(())
    }
}
