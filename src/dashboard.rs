//! Read-only access to the Dashboard supplied by the pinned Traefik binary.
//! Only the executor contacts the private entry point. The hub checks the
//! official bundle independently before returning anything executable.
use crate::{
    gateway::{self, Engine},
    language::Msg,
    routes, traefik,
    util::{digest, field, hostname, write_atomic},
};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
};

mod view;

const DISABLED: Msg = Msg("server.dashboard.disabled");
pub(crate) const INVALID: Msg = Msg("server.dashboard.read");
pub(crate) const REFRESHING: Msg = Msg("server.dashboard.refreshing");
const FLAG: &str = "traefik-dashboard";
// Review the embedded asset alongside traefik::VERSION. Both supported
// architectures must serve these exact bytes for the panel to load it.
const ASSET: &str = "/dashboard/assets/index-ncu5_lt7.js";
const SHA: &str = "932c2bcb06f7e41a9d298e74e409b01ea9cfea8263ffd23253ea1b0827995248";
const SIZE: usize = 982_272;
const PART: usize = SIZE / 3;
const PARTS: usize = SIZE / PART;
const JSON_LIMIT: usize = 512 * 1024;

// A Dashboard rule has no configurable upstream. Only the exact primary
// panel record created by routes::panel can supply a loopback destination.
type Table = BTreeMap<String, routes::Route>;

pub(crate) fn primary(table: &Table, domain: &str) -> Option<SocketAddr> {
    let panel = table.get(hostname(domain).ok()?)?;
    let addr = routes::upstream(&panel.target).ok()?;
    (panel.host == domain
        && panel.instance == "@panel"
        && panel.enabled
        && !panel.external
        && !panel.tcp
        && panel.redirect_to.is_none()
        && panel.editor.is_none()
        && panel.binding_port.is_none()
        && panel.paths.is_empty()
        && addr.ip() == Ipv4Addr::LOCALHOST
        && panel.target == addr.to_string()
        && ![traefik::API_PORT, crate::bridge::PORT].contains(&addr.port()))
    .then_some(addr)
}

#[derive(PartialEq, Eq)]
pub(crate) struct Site {
    id: String,
    panel: String,
    host: String,
    pub(crate) upstream: SocketAddr,
}

impl Site {
    // Both the provider and the executor use this same binding. Validation
    // of the entire table also excludes shadowing and conflicting rules.
    pub(crate) fn active(table: &Table, route: &routes::Route) -> Option<Self> {
        let rule = route.editor.as_deref()?;
        if rule.spec.kind != crate::node_routes::Kind::Dashboard {
            return None;
        }
        let id = uuid::Uuid::try_parse(&rule.id).ok()?;
        if !route.enabled
            || !rule.spec.enabled
            || rule.node != "local"
            || id.is_nil()
            || id.to_string() != rule.id
            || route.instance != format!("@node:{id}")
            || route.external
            || route.tcp
            || !route.target.is_empty()
            || route.host != rule.spec.host
            || rule.panel == route.host
        {
            return None;
        }
        Some(Self {
            id: rule.id.clone(),
            panel: rule.panel.clone(),
            host: hostname(&route.host).ok()?.to_owned(),
            upstream: primary(table, &rule.panel)?,
        })
    }

    pub(crate) fn destination(&self) -> String {
        format!(
            "https://{}/#traefik-dashboard/local/{}",
            self.panel, self.id
        )
    }

    fn resolve(root: &Path, id: &str, panel: &str, expected_host: Option<&str>) -> Result<Self> {
        ensure!(id.len() == 36 && hostname(panel).is_ok(), INVALID);
        ensure!(
            fs::symlink_metadata(root.join("kept-apps"))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            DISABLED
        );
        let table = routes::list(root)?;
        crate::node_routes::validate(&table)?;
        let route = table.get(&format!("@node:{id}")).ok_or(DISABLED)?;
        let site = Self::active(&table, route).ok_or(DISABLED)?;
        ensure!(
            site.id == id
                && site.panel == panel
                && expected_host.is_none_or(|host| host == site.host),
            DISABLED
        );
        // Do not turn a missing rule or stale identity into a retry signal.
        ensure!(routes::refresh_marker(root)?.is_none(), REFRESHING);
        if expected_host.is_none() {
            // Only a new launch inspects the provider. A bound read checks
            // the inexpensive durable identity on both sides of the fetch.
            ensure!(
                !traefik::dashboard_pending(root, &table)?,
                traefik::DASHBOARD_REFRESH
            );
        }
        Ok(site)
    }
}

pub(crate) fn enabled(root: &Path) -> Result<bool> {
    let path = root.join(FLAG);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Ok(meta) if meta.is_file() && meta.len() <= 2 => (),
        _ => return Err(INVALID.into()),
    }
    match fs::read(&path)?.as_slice() {
        b"1" | b"1\n" => Ok(true),
        b"0" | b"0\n" => Ok(false),
        _ => Err(INVALID.into()),
    }
}

pub(crate) fn configure(
    startup: &mut Value,
    rules: &mut Value,
    probe: &str,
    enabled: bool,
) -> Result<()> {
    if !enabled {
        return Ok(());
    }
    ensure!(
        probe.len() == 43
            && probe
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
        INVALID
    );
    startup["api"] =
        json!({"dashboard":true,"disableDashboardAd":true,"insecure":false,"debug":false});
    // Both health checks and the authenticated Dashboard live on control.
    // Do not match rawdata, support-dump or any debug endpoints here.
    rules["http"]["routers"]["arivo-dashboard"] = json!({
        "entryPoints":["control"], "service":"api@internal",
        "rule":format!("Header(`X-Arivo-Probe`,`{probe}`) && Method(`GET`) && (Path(`/dashboard/`) || Path(`{ASSET}`) || Path(`/api/overview`) || Path(`/api/version`) || PathPrefix(`/api/entrypoints`) || PathPrefix(`/api/certificates`) || PathPrefix(`/api/http/`) || PathPrefix(`/api/tcp/`) || PathPrefix(`/api/udp/`))")
    });
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    request_id: uuid::Uuid,
    expected: bool,
    enabled: bool,
    confirm: bool,
}

fn validate(data: &Value) -> Result<Change> {
    let req: Change = serde_json::from_value(data.clone()).map_err(|e| INVALID.because(e))?;
    ensure!(
        !req.request_id.is_nil() && req.confirm && req.enabled != req.expected,
        Msg("server.gateway.server_changed")
    );
    Ok(req)
}

pub(crate) async fn write<F: Future<Output = Result<Value>>>(
    data: Value,
    send: impl FnOnce(Value) -> F,
) -> Result<Value> {
    let req = validate(&data)?;
    let reply = send(data).await?;
    let expected = json!({"applied":true, "dashboard":req.enabled, "request_id":req.request_id});
    ensure!(reply == expected, crate::broker::MissingMutationReply);
    Ok(expected)
}

async fn change(root: &Path, data: &Value) -> Result<Value> {
    let req = validate(data)?;
    routes::guard_start(root)?;
    let old = enabled(root)?;
    ensure!(req.expected == old, Msg("server.gateway.server_changed"));
    let table = routes::list(root)?;
    let active = table.values().any(|route| route.enabled && !route.external);
    let recover = root.join(routes::REFRESH);
    if active {
        ensure!(traefik::running_verified().await?, INVALID);
        // A killed worker can leave the gateway between stop and start.
        // Discovery restores the durable choice without replaying a toggle.
        write_atomic(&recover, b"1", 0o600)?;
    }
    // NetworkLock is held by netchange. An idle proxy remains idle. The
    // existing apply path keeps its own startup/rule backup and verifies it.
    let store = |value| write_atomic(&root.join(FLAG), if value { b"1" } else { b"0" }, 0o600);
    let apply = async |value| -> Result<()> {
        store(value)?;
        if active {
            gateway::apply(root, Engine::Traefik, &table).await?;
            // Verify the exact provider generation and the panel. An unrelated
            // application outage must not prevent disabling dashboard access.
            gateway::verify(root, Engine::Traefik, &table, false).await?;
            gateway::verify_panel(root, &table).await?;
            if value {
                let probe = fs::read_to_string(traefik::PROBE).map_err(|e| INVALID.because(e))?;
                let version = fetch(
                    &traefik::client()?,
                    traefik::API_PORT,
                    &probe,
                    Query::Api {
                        path: "/api/version".into(),
                    },
                )
                .await?;
                ensure!(version["data"]["Version"].is_string(), INVALID);
            }
        }
        ensure!(enabled(root)? == value, INVALID);
        Ok(())
    };
    let result = apply(req.enabled).await;
    if result.is_err() {
        apply(old)
            .await
            .map_err(|e| Msg("server.gateway.recovery_error").because(e))?;
    }
    if active {
        fs::remove_file(recover).map_err(|_| crate::broker::MissingMutationReply)?;
    }
    result?;
    Ok(json!({"applied":true, "dashboard":req.enabled, "request_id":req.request_id}))
}

#[derive(Deserialize)]
#[serde(tag = "resource", rename_all = "lowercase", deny_unknown_fields)]
enum Query {
    Status {},
    Script {},
    Chunk { part: usize },
    Api { path: String },
}

/// A bounded response per broker and mTLS packet, including base64 overhead.
/// The caller supplies only the selected node, never a URL or HTTP headers.
pub(crate) async fn read<F: Future<Output = Result<Value>>>(
    data: &Value,
    send: impl Fn(Value) -> F,
) -> Result<Value> {
    let request = serde_json::from_value(data.clone()).map_err(|e| INVALID.because(e))?;
    match request {
        Query::Status {} => {
            let reply = send(json!({"resource":"status"})).await?;
            ensure!(reply["dashboard"] == true, DISABLED);
            Ok(json!({"dashboard":true}))
        }
        Query::Script {} => {
            let mut bytes = Vec::with_capacity(SIZE);
            for part in 0..PARTS {
                let reply = send(json!({"resource":"chunk","part":part})).await?;
                let encoded = field(&reply, "bytes");
                ensure!(encoded.len() == PART.div_ceil(3) * 4, INVALID);
                let decoded = STANDARD.decode(encoded).map_err(|e| INVALID.because(e))?;
                ensure!(decoded.len() == PART, INVALID);
                bytes.extend(decoded);
            }
            ensure!(digest(&bytes) == SHA, INVALID);
            Ok(json!({"script":STANDARD.encode(bytes)}))
        }
        Query::Api { path } => {
            let endpoint = view::endpoint(&path)?;
            let reply = send(json!({"resource":"api","path":path})).await?;
            let next = reply["next"].as_u64().ok_or(INVALID)?;
            view::response(&endpoint, &reply["data"], next)
        }
        Query::Chunk { .. } => Err(INVALID.into()),
    }
}

async fn fetch(client: &reqwest::Client, port: u16, probe: &str, request: Query) -> Result<Value> {
    let (path, range) = match request {
        Query::Api { path } => (view::endpoint(&path)?, None),
        Query::Chunk { part } if part < PARTS => (ASSET.into(), Some(part * PART)),
        _ => return Err(INVALID.into()),
    };
    let mut get = client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .header("X-Arivo-Probe", probe);
    if let Some(start) = range {
        get = get.header("Range", format!("bytes={start}-{}", start + PART - 1));
    }
    let mut reply = get.send().await.map_err(|e| INVALID.because(e))?;
    let limit = if let Some(start) = range {
        let expected = format!("bytes {start}-{}/{SIZE}", start + PART - 1);
        ensure!(
            reply.status() == 206
                && reply
                    .headers()
                    .get("content-range")
                    .is_some_and(|v| v.as_bytes() == expected.as_bytes()),
            INVALID
        );
        PART
    } else {
        ensure!(
            reply.status() == 200
                && reply
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.split(';').next())
                    == Some("application/json"),
            INVALID
        );
        JSON_LIMIT
    };
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|e| INVALID.because(e))? {
        ensure!(bytes.len() + chunk.len() <= limit, INVALID);
        bytes.extend_from_slice(&chunk);
    }
    if range.is_some() {
        ensure!(bytes.len() == PART, INVALID);
        return Ok(json!({"bytes":STANDARD.encode(bytes)}));
    }
    let next = reply
        .headers()
        .get("x-next-page")
        .map(|v| v.to_str().ok().and_then(|s| s.parse().ok()).ok_or(INVALID))
        .transpose()?
        .unwrap_or(1);
    let value = serde_json::from_slice(&bytes).map_err(|e| INVALID.because(e))?;
    let safe = view::response(&path, &value, next)?;
    ensure!(!safe.to_string().contains(probe), INVALID);
    Ok(safe)
}

// Private executor envelope. The public read() decoder accepts neither a
// site lookup nor a nested binding supplied by a browser. The hub checks the
// active panel policy and the viewer before dispatching either local form.
async fn relay(
    root: &Path,
    data: &Value,
    send: impl AsyncFnOnce(Query) -> Result<Value>,
) -> Result<Value> {
    crate::netchange::guard(root)?;
    ensure!(
        gateway::engine(root)? == Engine::Traefik && enabled(root)?,
        DISABLED
    );
    let lookup = data["resource"] == "site";
    let mut request = data.clone();
    let binding = if lookup {
        ensure!(data.as_object().is_some_and(|o| o.len() == 3), INVALID);
        Some(Site::resolve(
            root,
            field(data, "id"),
            field(data, "panel"),
            None,
        )?)
    } else if let Some(site) = request.as_object_mut().ok_or(INVALID)?.remove("site") {
        ensure!(site.as_object().is_some_and(|o| o.len() == 3), INVALID);
        Some(Site::resolve(
            root,
            field(&site, "id"),
            field(&site, "panel"),
            Some(field(&site, "host")),
        )?)
    } else {
        None
    };
    let query = if lookup {
        Query::Status {}
    } else {
        serde_json::from_value(request).map_err(|e| INVALID.because(e))?
    };
    ensure!(!matches!(query, Query::Script {}), INVALID);
    let result = send(query).await?;
    crate::netchange::guard(root)?;
    ensure!(
        gateway::engine(root)? == Engine::Traefik && enabled(root)?,
        DISABLED
    );
    if let Some(site) = binding {
        ensure!(
            Site::resolve(root, &site.id, &site.panel, Some(&site.host))? == site,
            DISABLED
        );
        if lookup {
            ensure!(result["dashboard"] == true, DISABLED);
            return Ok(json!({"host":site.host}));
        }
    }
    Ok(result)
}

pub(crate) async fn dispatch(root: &Path, op: &str, data: &Value) -> Result<Value> {
    if op == "traefik-dashboard-set" {
        ensure!(gateway::engine(root)? == Engine::Traefik, DISABLED);
        crate::netchange::guard(root)?;
        return change(root, data).await;
    }
    ensure!(op == "traefik-dashboard", DISABLED);
    relay(root, data, async |query| {
        ensure!(traefik::running_verified().await?, INVALID);
        if matches!(query, Query::Status {}) {
            return Ok(json!({"dashboard":true}));
        }
        let probe = fs::read_to_string(traefik::PROBE).map_err(|e| INVALID.because(e))?;
        ensure!(probe.len() == 43, INVALID);
        fetch(&traefik::client()?, traefik::API_PORT, &probe, query).await
    })
    .await
}

#[cfg(test)]
mod tests;
