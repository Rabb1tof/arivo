//! Project the managed proxy's read API onto the fields used by the official
//! Dashboard. In particular, headers, raw config, auth, plugin configuration,
//! private endpoints, paths to keys and arbitrary error text never cross nodes.
use super::{INVALID, JSON_LIMIT};
use crate::{
    language::Msg,
    util::{digest, field},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn name(value: &str) -> bool {
    (1..=192).contains(&value.len())
        && !value.starts_with('.')
        && !value.contains("..")
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
        && !matches!(
            value.split('@').next(),
            Some("control" | "arivo-dashboard" | "challenge" | "bridge")
        )
        && !value.starts_with("control-")
        && !value.starts_with("transfer-")
}

pub(super) fn endpoint(input: &str) -> Result<String> {
    ensure!(
        input.len() <= 1024 && !input.contains(['#', '\\']) && !input.chars().any(char::is_control),
        INVALID
    );
    let (path, query) = input.split_once('?').unwrap_or((input, ""));
    let path = path.replace("%40", "@");
    let parts: Vec<_> = path.split('/').collect();
    let list = match parts.as_slice() {
        ["", "api", "overview" | "version"] => false,
        ["", "api", "certificates" | "entrypoints", tail @ ..]
        | [
            "",
            "api",
            "tcp" | "http",
            "routers" | "services" | "middlewares",
            tail @ ..,
        ]
        | ["", "api", "udp", "routers" | "services", tail @ ..] => match tail {
            [] => true,
            [id] if name(id) => false,
            _ => return Err(INVALID.into()),
        },
        _ => return Err(INVALID.into()),
    };
    if query.is_empty() {
        return Ok(path);
    }
    ensure!(list, INVALID);
    let mut keys = BTreeSet::new();
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        ensure!(
            keys.insert(key.clone())
                && match key.as_ref() {
                    "page" => value.parse::<u32>().is_ok_and(|n| (1..=4096).contains(&n)),
                    "per_page" => value.parse::<u32>().is_ok_and(|n| (1..=100).contains(&n)),
                    "direction" => matches!(value.as_ref(), "asc" | "desc"),
                    "sortBy" | "status" =>
                        value.len() <= 32 && value.bytes().all(|b| b.is_ascii_alphanumeric()),
                    "search" => value.len() <= 256 && !value.chars().any(char::is_control),
                    _ => false,
                },
            INVALID
        );
        params.append_pair(&key, &value);
    }
    Ok(format!("{path}?{}", params.finish()))
}

// Keep server status and port useful without publishing a private address.
// The hub repeats this projection even for a response from an authenticated agent.
fn backend(endpoint: &str) -> Option<String> {
    let socket = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
        .unwrap_or(endpoint);
    if let Some((id, port)) = socket.strip_prefix('#').and_then(|s| s.split_once(':')) {
        return (id.len() == 12
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && port.parse::<u16>().is_ok())
        .then(|| socket.into());
    }
    let address = socket.parse::<std::net::SocketAddr>().ok()?;
    Some(format!("#{}:{}", &digest(endpoint)[..12], address.port()))
}

fn project(path: &str, item: &Value) -> Result<Option<Value>> {
    let mut out = json!({});
    ensure!(item.is_object(), INVALID);
    let text = |raw: &str| {
        raw.len() <= 512 && !raw.chars().any(char::is_control) && !raw.contains("-----")
    };
    let mut scalars = |keys: &[&str]| {
        for &key in keys {
            let v = &item[key];
            if v.is_boolean() || v.is_number() || v.as_str().is_some_and(text) {
                out[key] = v.clone();
            }
        }
    };
    if path == "/api/version" {
        scalars(&["Version", "Codename", "startDate"]);
        out["disableDashboardAd"] = json!(true);
        return Ok(Some(out));
    }
    if path == "/api/overview" {
        if item["certificates"].is_object() {
            for key in ["total", "errors", "warnings"] {
                out["certificates"][key] =
                    json!(item["certificates"][key].as_u64().ok_or(INVALID)?);
            }
        }
        for scheme in ["http", "tcp", "udp"] {
            for kind in ["routers", "middlewares", "services"] {
                let section = &item[scheme][kind];
                if section.is_object() {
                    for key in ["total", "errors", "warnings"] {
                        out[scheme][kind][key] = json!(section[key].as_u64().ok_or(INVALID)?);
                    }
                }
            }
        }
        for key in ["tracing", "metrics", "accessLog"] {
            let value = &item["features"][key];
            if value.is_boolean() || value.as_str().is_some_and(name) || value == "" {
                out["features"][key] = value.clone();
            }
        }
        out["providers"] = json!(
            item["providers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|v| name(v))
                .collect::<Vec<_>>()
        );
        return Ok(Some(out));
    }
    if !name(field(item, "name")) {
        return Ok(None);
    }
    if path.starts_with("/api/certificates") {
        scalars(&[
            "name",
            "status",
            "commonName",
            "notAfter",
            "notBefore",
            "issuerCN",
            "issuerOrg",
            "issuerCountry",
            "serialNumber",
            "organization",
            "country",
            "version",
            "keyType",
            "keySize",
            "signatureAlgorithm",
            "certFingerprint",
            "publicKeyFingerprint",
        ]);
        out["sans"] = json!(
            item["sans"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| text(s))
                .collect::<Vec<_>>()
        );
        return Ok(Some(out));
    }
    scalars(&[
        "name",
        "provider",
        "type",
        "status",
        "priority",
        "priorityStr",
    ]);
    if path.starts_with("/api/entrypoints") {
        let address = field(item, "address");
        out["address"] = match address.strip_prefix(':') {
            Some(port)
                if port.split_once('/').map_or_else(
                    || port.parse::<u16>().is_ok(),
                    |(port, protocol)| {
                        port.parse::<u16>().is_ok() && matches!(protocol, "tcp" | "udp")
                    },
                ) =>
            {
                json!(address)
            }
            _ => match backend(address) {
                Some(masked) => json!(masked),
                None => return Ok(None),
            },
        };
        return Ok(Some(out));
    }
    if item["error"].as_array().is_some_and(|e| !e.is_empty()) || item["error"].is_string() {
        out["error"] = json!([Msg("server.dashboard.error")]);
    }
    for key in ["entryPoints", "using", "middlewares", "usedBy"] {
        if let Some(entries) = item[key].as_array() {
            if matches!(key, "entryPoints" | "using") && entries.iter().any(|e| e == "control") {
                return Ok(None);
            }
            out[key] = json!(
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| name(s))
                    .collect::<Vec<_>>()
            );
        }
    }
    if let Some(rule) = item["rule"].as_str() {
        ensure!(
            rule.len() <= 4096 && !rule.chars().any(char::is_control),
            INVALID
        );
        let lower = rule.to_ascii_lowercase();
        if lower.contains("header(") || lower.contains("headerregexp(") || lower.contains("x-arivo")
        {
            return Ok(None);
        }
        out["rule"] = json!(rule);
    }
    let service = field(item, "service");
    if name(service) {
        out["service"] = json!(service);
    }
    if item["tls"].is_object() {
        out["tls"] = json!({});
        for key in ["options", "certResolver", "passthrough"] {
            let value = &item["tls"][key];
            if value.is_boolean() || value.as_str().is_some_and(name) {
                out["tls"][key] = value.clone();
            }
        }
    }
    if let Some(servers) = item["loadBalancer"]["servers"].as_array() {
        let mut endpoints = Vec::new();
        for server in servers {
            let key = if server.get("url").is_some() {
                "url"
            } else {
                "address"
            };
            let original = field(server, key);
            if let Some(masked) = backend(original) {
                let mut row = json!({});
                row[key] = json!(masked);
                endpoints.push(row);
                let status = &item["serverStatus"][original];
                if matches!(status.as_str(), Some("UP" | "DOWN")) {
                    out["serverStatus"][masked] = status.clone();
                }
            }
        }
        out["loadBalancer"] = json!({"servers":endpoints});
    }
    Ok(Some(out))
}

pub(super) fn response(path: &str, data: &Value, next: u64) -> Result<Value> {
    ensure!((1..=4096).contains(&next), INVALID);
    let path = path.split('?').next().ok_or(INVALID)?;
    let list = matches!(
        path.split('/').collect::<Vec<_>>().as_slice(),
        ["", "api", "certificates" | "entrypoints"] | ["", "api", "tcp" | "http" | "udp", _]
    );
    ensure!(list == data.is_array(), INVALID);
    let body = if let Some(items) = data.as_array() {
        ensure!(items.len() <= 2048, INVALID);
        let mut safe = Vec::new();
        for item in items {
            if let Some(row) = project(path, item)? {
                safe.push(row);
            }
        }
        Value::Array(safe)
    } else {
        project(path, data)?.ok_or(INVALID)?
    };
    let response = json!({"data":body,"next":next});
    ensure!(serde_json::to_vec(&response)?.len() <= JSON_LIMIT, INVALID);
    Ok(response)
}
