//! The managed proxy writes selected metadata into its private runtime
//! directory. The executor consumes bounded batches, never arbitrary log files.
use super::Event;
use crate::{
    gateway::{self, Engine},
    now,
    routes::{self, Route},
    util::{field, write_atomic},
};
#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, net::SocketAddr, path::Path};

#[path = "proxy_spool.rs"]
pub(crate) mod spool;

const FLAG: &str = "capture-http";
const CURSOR: &str = "capture-cursor";
const CADDY: &str = "/run/arivo-caddy/access.jsonl";
pub(crate) const TRAEFIK: &str = "/run/arivo-traefik/access.jsonl";

pub fn enabled(root: &Path) -> bool {
    root.join(FLAG).is_file()
}
pub fn agents(root: &Path) -> bool {
    fs::read_to_string(root.join(FLAG))
        .is_ok_and(|v| matches!(v.trim(), "client-labels" | "client-headers"))
}
pub fn headers(root: &Path) -> bool {
    fs::read_to_string(root.join(FLAG)).is_ok_and(|v| v.trim() == "client-headers")
}
pub fn caddy(
    conf: &mut String,
    all: &BTreeMap<String, Route>,
    with_agent: bool,
    with_header: bool,
) {
    let mut fields = String::from(
        "  log_append arivo_local {http.request.local}\n  log_append arivo_scheme {http.request.scheme}\n  log_append arivo_backend {http.reverse_proxy.upstream.hostport}\n  log_append arivo_status {http.reverse_proxy.status_code}\n",
    );
    // Map to a small vocabulary before writing to the private runtime file.
    // Unknown paths can carry tokens. Do not copy a request URI.
    fields.push_str("  map {http.request.uri.path} {arivo_page} {\n");
    for path in [
        "/",
        "/robots.txt",
        "/favicon.ico",
        "/login",
        "/healthz",
        "/wp-login.php",
        "/wp-admin",
        "/.env",
        "/.git/config",
        "/xmlrpc.php",
        "/sitemap.xml",
    ] {
        fields.push_str(&format!("    {path} {path}\n"));
    }
    fields.push_str("    default other\n  }\n  log_append arivo_path {arivo_page}\n");
    if with_agent {
        fields.push_str("  map {http.request.header.User-Agent} {arivo_product} {\n");
        for (marker, label) in super::CLIENTS {
            fields.push_str(&format!("    ~(?i){marker} \"{label}\"\n"));
        }
        fields.push_str("    default other\n  }\n  log_append arivo_agent {arivo_product}\n");
        fields.push_str("  map {http.request.header.User-Agent} {arivo_version} {\n");
        for (marker, label) in super::CLIENTS {
            let name = if *label == "Safari" {
                "version"
            } else {
                marker.trim_end_matches('/')
            };
            fields.push_str(&format!("    ~(?i){name}/([0-9._]+) $1\n"));
        }
        fields
            .push_str("    default none\n  }\n  log_append arivo_agent_version {arivo_version}\n");
        for (key, values) in [
            ("platform", super::agent::PLATFORMS),
            ("device", super::agent::DEVICES),
        ] {
            fields.push_str(&format!(
                "  map {{http.request.header.User-Agent}} {{arivo_{key}}} {{\n"
            ));
            for (marker, label) in values {
                fields.push_str(&format!("    ~(?i){marker} \"{label}\"\n"));
            }
            fields.push_str(&format!(
                "    default none\n  }}\n  log_append arivo_agent_{key} {{arivo_{key}}}\n"
            ));
        }
        if with_header {
            // Do not turn on request headers in Caddy. Append this one
            // allowlisted product line only, then validate again in Arivo.
            let products = super::CLIENTS
                .iter()
                .map(|(m, _)| m.trim_end_matches('/'))
                .chain(super::agent::EXTRA_PRODUCTS.iter().copied())
                .collect::<Vec<_>>()
                .join("|");
            let words = super::agent::WORDS.join("|");
            fields.push_str(&format!(
                "  map {{http.request.header.User-Agent}} {{arivo_short}} {{\n    `~^(.{{1,512}})$` $1\n    default withheld\n  }}\n  map {{arivo_short}} {{arivo_safe}} {{\n    `~(?i)^((({products})/[0-9._]+|Mobile/15E148|rv:[0-9.]+|{words}|[0-9._]+|[ ;(),])+)$` $1\n    default withheld\n  }}\n  log_append arivo_agent_raw {{arivo_safe}}\n"
            ));
        }
    }
    let block = format!(
        r#"  log {{
    output file {CADDY} {{
      mode 0600
      roll_size 8MiB
      roll_keep 1
    }}
    format filter {{
      wrap json
      fields {{
        request>headers delete
        request>uri delete
        request>tls delete
        resp_headers delete
        user_id delete
      }}
    }}
  }}
"#
    );
    for route in all
        .values()
        .filter(|r| r.enabled && !r.external && !r.tcp && r.instance != "@panel")
    {
        let scheme = if route.host.starts_with(':') {
            "http://"
        } else {
            ""
        };
        let marker = format!("\n{scheme}{} {{\n", route.host);
        *conf = conf.replacen(&marker, &format!("{marker}{block}{fields}"), 1);
    }
}
pub fn traefik(config: &mut Value, with_agent: bool) {
    let mut names = json!({});
    for key in [
        "StartUTC",
        "ClientAddr",
        "ClientPort",
        "RequestHost",
        "RequestMethod",
        "RequestProtocol",
        "entryPointName",
        "RouterName",
        "ServiceAddr",
        "DownstreamStatus",
        "OriginStatus",
        "Duration",
    ] {
        names[key] = json!("keep");
    }
    config["accessLog"] = json!({"format":"json","filePath":TRAEFIK,"addInternals":false,
        "fields":{"defaultMode":"drop","names":names,"headers":{"defaultMode":"drop"}}});
    if with_agent {
        config["accessLog"]["fields"]["headers"]["names"] = json!({"User-Agent":"keep"});
    }
}
fn traefik_route(
    event: &mut Event,
    raw: &Value,
    all: &BTreeMap<String, Route>,
    config: &Value,
) -> Option<()> {
    let entry = field(raw, "entryPointName");
    let name = field(raw, "RouterName").strip_suffix("@file")?;
    // Omit panel, bridge probes, control and old ordinal routers. They
    // cannot be identified safely by an untrusted request Host header.
    let stamp = name.strip_prefix("app-")?;
    if stamp.len() != 64 || !stamp.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let host = match entry {
        "web" | "secure" => {
            let address = field(&config["entryPoints"][entry], "address");
            let port = address.rsplit_once(':')?.1.parse::<u16>().ok()?;
            event.port = Some(port);
            event.host.trim_end_matches('.').to_owned()
        }
        _ => {
            let port = entry.strip_prefix("port")?.parse::<u16>().ok()?;
            event.port = Some(port);
            event.port_route = true;
            format!(":{port}")
        }
    };
    event.instance = "@unknown".into();
    event.path = "/…".into();
    let Some(route) = all.get(&host) else {
        return Some(());
    };
    // The response may already be buffered when the last backend stops.
    // A disabled route still proves its identity. If it changed hands,
    // retain only an unattributed event for the unfiltered owner view.
    if route.external || route.tcp || route.instance == "@panel" {
        return Some(());
    }
    if !field(raw, "ServiceAddr").is_empty() && event.backend.is_empty() {
        return Some(());
    }
    let redirect = entry == "web" || route.redirect_to.is_some();
    if !redirect && event.backend.is_empty() {
        return Some(());
    }
    let mut paths = std::iter::once(("", &route.target))
        .chain(route.paths.iter().map(|(p, a)| (p.as_str(), a)));
    if let Some((path, _)) = paths.find(|(path, target)| {
        crate::traefik::router_name(route, entry, path) == name
            && (redirect || event.backend == target.as_str())
    }) {
        event.instance = route.instance.clone();
        if !path.is_empty() {
            event.path = format!("{path}/…");
        }
    }
    Some(())
}

pub(crate) fn parse(
    input: &str,
    all: &BTreeMap<String, Route>,
    with_header: bool,
    config: &Value,
) -> Option<Event> {
    let raw: Value = serde_json::from_str(input).ok()?;
    let request = &raw["request"];
    let mut event = if request.is_object() {
        let host = field(request, "host")
            .parse::<axum::http::uri::Authority>()
            .ok()?;
        let ip = field(request, "remote_ip")
            .parse::<std::net::IpAddr>()
            .ok()?
            .to_canonical();
        Event {
            origin: "caddy".into(),
            ts: raw["ts"].as_f64()? as i64,
            peer: ip.to_string(),
            client: ip.to_string(),
            peer_port: field(request, "remote_port").parse().ok(),
            host: host.host().to_lowercase(),
            port: host.port_u16(),
            protocol: field(request, "proto").chars().take(16).collect(),
            method: field(request, "method").chars().take(12).collect(),
            status: raw["status"].as_u64()?.try_into().ok()?,
            duration_ms: (raw["duration"].as_f64().unwrap_or_default() * 1000.) as u64,
            ..Event::default()
        }
    } else {
        // ClientHost may reflect untrusted forwarding headers. ClientAddr is
        // the connection address observed directly at the entry point.
        let peer = field(&raw, "ClientAddr").parse::<SocketAddr>().ok()?;
        let ip = peer.ip().to_canonical().to_string();
        let backend = field(&raw, "ServiceAddr").parse::<SocketAddr>().ok();
        Event {
            origin: "traefik".into(),
            ts: field(&raw, "StartUTC")
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_second(),
            peer: ip.clone(),
            client: ip,
            peer_port: Some(peer.port()),
            host: field(&raw, "RequestHost").to_lowercase(),
            protocol: field(&raw, "RequestProtocol").chars().take(16).collect(),
            method: field(&raw, "RequestMethod").chars().take(12).collect(),
            backend_observed: backend.is_some(),
            backend: backend.map(|a| a.to_string()).unwrap_or_default(),
            status: raw["DownstreamStatus"].as_u64()?.try_into().ok()?,
            upstream: raw["OriginStatus"]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|n| *n > 0),
            duration_ms: raw["Duration"].as_u64().unwrap_or_default() / 1_000_000,
            ..Event::default()
        }
    };
    if event.origin == "caddy" {
        let product = field(&raw, "arivo_agent");
        if let Some((_, label)) = super::CLIENTS.iter().find(|(_, label)| *label == product) {
            event.user_agent = (*label).to_owned();
        } else if product == "other" {
            event.unknown_client();
        }
        event.set_claims(
            field(&raw, "arivo_agent_version"),
            field(&raw, "arivo_agent_platform"),
            field(&raw, "arivo_agent_device"),
        );
        if with_header {
            event.check_header(field(&raw, "arivo_agent_raw"));
        }
        if let Ok(local) = field(&raw, "arivo_local").parse::<SocketAddr>() {
            event.address = local.ip().to_string();
            event.port = Some(local.port());
            event.port_route = all.contains_key(&format!(":{}", local.port()));
        }
        let status = raw["arivo_status"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .or_else(|| field(&raw, "arivo_status").parse().ok());
        event.upstream = status.filter(|n| (100..=599).contains(n));
        if let Ok(target) = field(&raw, "arivo_backend").parse::<SocketAddr>() {
            event.backend = target.to_string();
            event.backend_observed = true;
        }
    } else {
        event.read_agent(field(&raw, "request_User-Agent"), with_header);
    }
    if event.origin == "caddy" && event.port.is_none() {
        event.port = match field(&raw, "arivo_scheme") {
            "https" => Some(443),
            "http" => Some(80),
            _ => None,
        };
    }
    if event.address.is_empty() && event.host.parse::<std::net::IpAddr>().is_ok() {
        event.address = event.host.clone();
    }
    if event.host.len() > 255 || event.host.contains(['?', '/', '@']) || event.ts > now() + 60 {
        return None;
    }
    if event.origin == "traefik" {
        traefik_route(&mut event, &raw, all, config)?;
        super::describe_result(&mut event);
        return Some(event);
    }
    // The local socket, not a port in the client-supplied Host header,
    // identifies a dedicated Caddy listener.
    let route = if event.port_route {
        all.get(&format!(":{}", event.port?))?
    } else {
        all.get(&event.host)?
    };
    if route.external || !route.enabled || route.tcp || route.instance == "@panel" {
        return None;
    }
    event.instance = route.instance.clone();
    if !event.backend.is_empty()
        && event.backend != route.target
        && !route.paths.values().any(|target| *target == event.backend)
    {
        event.instance = "@unknown".into();
    }
    if event.backend.is_empty() && route.paths.is_empty() && route.redirect_to.is_none() {
        event.backend = route.target.clone()
    }
    event.path = match field(&raw, "arivo_path") {
        label @ ("/" | "/robots.txt" | "/favicon.ico" | "/login" | "/healthz" | "/wp-login.php"
        | "/wp-admin" | "/.env" | "/.git/config" | "/xmlrpc.php" | "/sitemap.xml") => {
            label.to_owned()
        }
        _ => "/…".into(),
    };
    if event.path == "/…" && !event.backend.is_empty() && route.target != event.backend {
        let mut matches = route
            .paths
            .iter()
            .filter(|(_, addr)| addr.as_str() == event.backend);
        if let Some((prefix, _)) = matches.next()
            && matches.next().is_none()
        {
            event.path = format!("{prefix}/…");
        }
    }
    super::describe_result(&mut event);
    Some(event)
}

async fn read(root: &Path, mode: Engine, filter: Option<&super::ProxyFilter>) -> Result<Value> {
    let empty = |msg| super::Warning::known(msg).attach(json!({"events":[],"missing":0}));
    if !enabled(root) {
        return Ok(empty(crate::language::Msg("server.request.proxy_off")));
    }
    if mode == Engine::None {
        return Ok(empty(crate::language::Msg("server.request.no_proxy")));
    }
    if !gateway::running(mode) {
        return Ok(empty(crate::language::Msg("server.request.no_route")));
    }
    let config = if mode == Engine::Traefik {
        let config: Value = serde_json::from_slice(&crate::runtime::read_limited(
            Path::new(crate::traefik::FILE),
            1024 * 1024,
        )?)?;
        ensure!(
            config["accessLog"]["filePath"] == TRAEFIK,
            crate::language::Msg("server.request.traefik_path")
        );
        config
    } else {
        Value::Null
    };
    let path = Path::new(if mode == Engine::Caddy {
        CADDY
    } else {
        TRAEFIK
    });
    let all = routes::list(root)?;
    let source = spool::Source {
        root,
        all: &all,
        filter,
        config: &config,
    };
    if mode == Engine::Traefik {
        return source.traefik(path, crate::traefik::reopen_log).await;
    }
    let Some(mut file) = spool::open(path)? else {
        return Ok(empty(crate::language::Msg("server.request.empty")));
    };
    source.consume(&mut file)
}

#[cfg(test)]
fn consume(
    root: &Path,
    file: &mut fs::File,
    all: &BTreeMap<String, Route>,
    filter: Option<&super::ProxyFilter>,
    config: &Value,
) -> Result<Value> {
    spool::Source {
        root,
        all,
        filter,
        config,
    }
    .consume(file)
}

pub async fn handle(
    root: &Path,
    change: Option<bool>,
    with_agent: bool,
    with_header: bool,
    filter: Option<super::ProxyFilter>,
) -> Result<Value> {
    ensure!(
        !with_header || with_agent && change == Some(true),
        crate::language::Msg("server.request.user_agent")
    );
    if let Some(filter) = &filter {
        ensure!(
            change.is_none()
                && filter.projects.len() <= 128
                && filter.domains.len() <= 128
                && filter.projects.iter().all(|p| crate::deploy::slug(p))
                && filter
                    .domains
                    .iter()
                    .all(|d| crate::util::hostname(d).is_ok()),
            crate::language::Msg("server.request.filter")
        );
    }
    let mode = gateway::engine(root)?;
    let Some(want) = change else {
        return spool::report_gap(root, read(root, mode, filter.as_ref())).await;
    };
    let _hold = crate::runtime::lock(root)?;
    let original = enabled(root);
    let file = root.join(FLAG);
    let original_ua = agents(root);
    let original_header = headers(root);
    if want == original && (!want || original_ua == with_agent && original_header == with_header) {
        return Ok(json!(true));
    }
    ensure!(
        !want || mode != Engine::None,
        crate::language::Msg("server.request.managed")
    );
    let routes = routes::list(root)?;
    let set = |flag: bool, ua: bool, header: bool| -> Result<()> {
        if flag {
            write_atomic(
                &file,
                if header {
                    "client-headers"
                } else if ua {
                    "client-labels"
                } else {
                    "1"
                },
                0o600,
            )?;
        } else if file.exists() {
            fs::remove_file(&file)?;
        }
        Ok(())
    };
    set(want, with_agent, with_header)?;
    if routes.values().any(|r| r.enabled && !r.external)
        && let Err(e) = gateway::apply(root, mode, &routes).await
    {
        set(original, original_ua, original_header)?;
        gateway::apply(root, mode, &routes)
            .await
            .map_err(|e| crate::language::Msg("server.request.proxy_restore").because(e))?;
        return Err(e);
    }
    Ok(json!(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    fn parse(input: &str, routes: &BTreeMap<String, Route>, headers: bool) -> Option<Event> {
        super::parse(
            input,
            routes,
            headers,
            &json!({"entryPoints":{"web":{"address":":19080"},"secure":{"address":":19443"}}}),
        )
    }

    fn consume(
        root: &Path,
        file: &mut fs::File,
        routes: &BTreeMap<String, Route>,
        filter: Option<&super::super::ProxyFilter>,
    ) -> Result<Value> {
        super::consume(root, file, routes, filter, &Value::Null)
    }

    fn routes() -> BTreeMap<String, Route> {
        let route = Route {
            host: "app.example.org".into(),
            instance: "shop:prod".into(),
            target: "127.0.0.1:8080".into(),
            redirect_to: None,
            paths: Default::default(),
            external: false,
            enabled: true,
            tcp: false,
            binding_port: None,
            editor: None,
        };
        [(route.host.clone(), route)].into_iter().collect()
    }
    #[test]
    fn traefik_binds_the_actual_entry_and_path_and_does_not_infer_a_new_owner() -> Result<()> {
        let mut all = routes();
        let mut service = all["app.example.org"].clone();
        service.host = ":18080".into();
        service.instance = "second:prod".into();
        service.paths.insert("/api".into(), service.target.clone());
        let router = crate::traefik::router_name(&service, "port18080", "/api");
        all.insert(service.host.clone(), service.clone());
        let mut row = json!({"StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"app.example.org","RequestPort":"443","RequestMethod":"GET",
            "ClientAddr":"192.0.2.9:1234","DownstreamStatus":200,"ServiceAddr":service.target,
            "entryPointName":"port18080","RouterName":format!("{router}@file")});
        let event = parse(&row.to_string(), &all, false).unwrap();
        assert_eq!(event.instance, service.instance);
        assert_eq!(event.port, Some(18080));
        assert_eq!(event.path, "/api/…");
        assert!(!super::super::selected(
            &event,
            &[],
            &["app.example.org".into()]
        ));
        assert!(super::super::selected(&event, &["second".into()], &[]));
        let mut undated = row.clone();
        undated["StartUTC"] = json!("invalid");
        assert!(parse(&undated.to_string(), &all, false).is_none());
        row["ServiceAddr"] = json!("127.0.0.1:8081");
        assert_eq!(
            parse(&row.to_string(), &all, false).unwrap().instance,
            "@unknown"
        );
        row["ServiceAddr"] = json!(service.target);
        all.get_mut(":18080").unwrap().instance = "replacement:prod".into();
        let unknown = parse(&row.to_string(), &all, false).unwrap();
        assert_eq!(unknown.instance, "@unknown");
        assert!(!super::super::selected(
            &unknown,
            &["replacement".into()],
            &[]
        ));
        assert!(!super::super::selected(
            &unknown,
            &[],
            &["app.example.org".into()]
        ));
        row["RouterName"] = json!("r0-0@file");
        assert!(parse(&row.to_string(), &all, false).is_none());
        row["RouterName"] = json!("control-123@file");
        assert!(parse(&row.to_string(), &all, false).is_none());
        Ok(())
    }

    #[test]
    fn slow_reader_releases_consumed_blocks_without_overwriting_the_tail() -> Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let all = routes();
        let path = root.join("access.jsonl");
        let mut writer = fs::OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)?;
        let mut reader = fs::OpenOptions::new().read(true).write(true).open(&path)?;
        let config = json!({"entryPoints":{"secure":{"address":":443"}}});
        let router = crate::traefik::router_name(&all["app.example.org"], "secure", "");
        let mut record = json!({"StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"app.example.org",
            "ClientAddr":"192.0.2.9:1234","entryPointName":"secure","RouterName":format!("{router}@file"),
            "ServiceAddr":"127.0.0.1:8080","DownstreamStatus":200});
        let mut read = 0;
        for i in 1..=4801 {
            record["Duration"] = json!(i * 1_000_000u64);
            writeln!(writer, "{record}")?;
            if i > 1 && (i - 1) % 400 == 0 {
                let b = super::consume(root, &mut reader, &all, None, &config)?;
                assert_eq!(b["missing"], 0);
                assert_eq!(b["events"].as_array().unwrap().len(), 400);
                for e in b["events"].as_array().unwrap() {
                    read += 1;
                    assert_eq!(e["duration_ms"], read);
                }
                // /run is normally tmpfs. The logical append offset can grow
                // until rollover, but only the tail should occupy blocks.
                assert!(reader.metadata()?.blocks() * 512 < 64 * 1024);
            }
        }
        let b = super::consume(root, &mut reader, &all, None, &config)?;
        assert_eq!(b["events"].as_array().unwrap().len(), 1);
        assert_eq!(b["events"][0]["duration_ms"], 4801);
        assert_eq!(b["missing"], 0);
        Ok(())
    }

    #[test]
    fn traefik_records_the_last_503_after_a_route_is_disabled() {
        let mut table = routes();
        let entry = table.get_mut("app.example.org").unwrap();
        let router = crate::traefik::router_name(entry, "secure", "");
        let line=json!({"StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":entry.host,
            "ClientAddr":"192.0.2.9:1234","entryPointName":"secure","RouterName":format!("{router}@file"),
            "ServiceAddr":entry.target,"DownstreamStatus":503}).to_string();
        entry.enabled = false;
        let last = parse(&line, &table, false).unwrap();
        assert_eq!(last.status, 503);
        assert_eq!(last.instance, "shop:prod");
        for replacement in ["", "127.0.0.1:8808"] {
            let mut raw: Value = serde_json::from_str(&line).unwrap();
            raw["ServiceAddr"] = json!(replacement);
            assert_eq!(
                parse(&raw.to_string(), &table, false).unwrap().instance,
                "@unknown"
            );
        }
        table.get_mut("app.example.org").unwrap().enabled = true;
        let mut missing: Value = serde_json::from_str(&line).unwrap();
        missing["ServiceAddr"] = Value::Null;
        assert_eq!(
            parse(&missing.to_string(), &table, false).unwrap().instance,
            "@unknown"
        );
        table.get_mut("app.example.org").unwrap().instance = "another:prod".into();
        let unknown = parse(&line, &table, false).unwrap();
        assert_eq!(unknown.instance, "@unknown");
        assert!(!super::super::selected(&unknown, &["another".into()], &[]));
        assert!(!super::super::selected(
            &unknown,
            &[],
            &["app.example.org".into()]
        ));
        assert!(super::super::selected(&unknown, &[], &[]));
    }

    #[test]
    fn caddy_uses_only_the_actual_socket_to_select_an_independent_port() {
        let mut all = routes();
        let mut port = all["app.example.org"].clone();
        port.host = ":18080".into();
        port.instance = "other:prod".into();
        port.target = "127.0.0.1:8081".into();
        all.insert(port.host.clone(), port);
        let mut row = json!({"ts":now(),"status":200,"arivo_local":"127.0.0.1:18080","arivo_backend":"127.0.0.1:8081",
            "request":{"host":"app.example.org:443","remote_ip":"192.0.2.1"}});
        let event = parse(&row.to_string(), &all, false).unwrap();
        assert_eq!(event.instance, "other:prod");
        assert!(event.port_route);
        assert!(!super::super::selected(
            &event,
            &[],
            &["app.example.org".into()]
        ));
        row["arivo_local"] = json!("127.0.0.1:443");
        row["request"]["host"] = json!("app.example.org:18080");
        assert_eq!(
            parse(&row.to_string(), &all, false).unwrap().instance,
            "@unknown"
        );
        row["arivo_backend"] = json!("127.0.0.1:8080");
        assert_eq!(
            parse(&row.to_string(), &all, false).unwrap().instance,
            "shop:prod"
        );
        row["ts"] = Value::Null;
        assert!(parse(&row.to_string(), &all, false).is_none());
    }

    #[test]
    fn project_selection_precedes_the_batch_cap_and_unread_lines_survive() -> Result<()> {
        use std::io::Write;
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut all = routes();
        let mut second = all["app.example.org"].clone();
        second.host = "second.example.org".into();
        second.instance = "second:prod".into();
        all.insert(second.host.clone(), second);
        let row = |host: &str| {
            format!(
                "{}\n",
                json!({"ts":now(),"status":200,
            "request":{"host":host,"remote_ip":"192.0.2.1","method":"GET"}})
            )
        };
        let excluded = row("app.example.org");
        let wanted = row("second.example.org");
        let root_log = root.join("spool");
        let open = || {
            fs::OpenOptions::new()
                .create(true)
                .read(true)
                .append(true)
                .open(&root_log)
        };
        let mut spool = open()?;
        let filter = super::super::ProxyFilter {
            projects: vec!["second".into()],
            domains: vec![],
            through: 0,
        };
        write!(spool, "{}{wanted}", excluded.repeat(400))?;
        let batch = consume(root, &mut spool, &all, Some(&filter))?;
        assert_eq!(batch["events"].as_array().unwrap().len(), 1);
        assert_eq!(batch["events"][0]["instance"], "second:prod");
        assert_eq!(batch["missing"], 0);
        write!(spool, "{}{}", wanted.repeat(401), &wanted[..10])?;
        let full = consume(root, &mut spool, &all, Some(&filter))?;
        assert_eq!(full["events"].as_array().unwrap().len(), 400);
        assert_eq!(full["missing"], 0);
        assert_eq!(
            consume(root, &mut spool, &all, Some(&filter))?["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        write!(spool, "{}", &wanted[10..])?;
        assert_eq!(
            consume(root, &mut spool, &all, Some(&filter))?["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(spool.metadata()?.len(), 0);
        write!(spool, "{}", wanted.repeat(401))?;
        consume(root, &mut spool, &all, Some(&filter))?;
        fs::rename(&root_log, root.join("rotated"))?;
        let mut fresh = open()?;
        write!(fresh, "{wanted}")?;
        let rotated = consume(root, &mut fresh, &all, Some(&filter))?;
        assert_eq!(rotated["missing"], 1);
        assert_eq!(rotated["events"].as_array().unwrap().len(), 1);
        write!(fresh, "{{")?;
        assert_eq!(
            consume(root, &mut fresh, &all, Some(&filter))?["events"],
            json!([])
        );
        fs::rename(&root_log, root.join("fragment"))?;
        let mut next = open()?;
        write!(next, "{wanted}")?;
        let after = consume(root, &mut next, &all, Some(&filter))?;
        assert_eq!(after["missing"], 1);
        assert_eq!(after["events"].as_array().unwrap().len(), 1);
        assert_eq!(consume(root, &mut next, &all, Some(&filter))?["missing"], 0);
        write!(next, "{}\n{wanted}", "x".repeat(1024 * 1024))?;
        let rotated = consume(root, &mut next, &all, Some(&filter))?;
        assert_eq!(rotated["missing"], 1);
        assert_eq!(rotated["events"].as_array().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn both_gateways_retain_only_observed_metadata_and_drop_header_claims() {
        let mut routes = routes();
        let event=parse(&json!({"ts":now(),"request":{"proto":"HTTP/2","method":"GET","host":"app.example.org:443","remote_ip":"192.0.2.31","remote_port":"9123","uri":"/secret?x=sample","client_ip":"203.0.113.12"},"status":502,"duration":0.012}).to_string(),&routes,false).unwrap();
        assert_eq!(event.client, "192.0.2.31");
        assert_eq!(event.status, 502);
        assert!(event.upstream.is_none());
        assert_eq!(event.instance, "shop:prod");
        assert!(!json!(event).to_string().contains("secret"));
        let row = json!({"StartUTC":jiff::Timestamp::now().to_string(),"RequestHost":"app.example.org","RequestMethod":"HEAD","ClientAddr":"192.0.2.42:1500","ClientHost":"malicious","OriginStatus":404,"DownstreamStatus":404,"ServiceAddr":"127.0.0.1:8080","Duration":1_000_000,
            "entryPointName":"secure","RouterName":format!("{}@file",crate::traefik::router_name(&routes["app.example.org"],"secure",""))});
        let mut row = row;
        row["RequestPort"] = json!("18080");
        let event = parse(&row.to_string(), &routes, false).unwrap();
        assert_eq!(event.port, Some(19443));
        assert_eq!(event.peer, "192.0.2.42");
        assert_eq!(event.upstream, Some(404));
        let mut source = row.clone();
        source["request_User-Agent"] = json!("TelegramBot/1.3");
        let labels = parse(&source.to_string(), &routes, false).unwrap();
        assert_eq!(labels.user_agent, "TelegramBot");
        assert!(labels.user_agent_raw.is_empty());
        assert_eq!(json!(labels)["agent_details"]["kind"], "Bot");
        assert_eq!(
            parse(&source.to_string(), &routes, true)
                .unwrap()
                .user_agent_raw,
            "TelegramBot/1.3"
        );
        source["request_User-Agent"] = json!("curl/8.1 token=private-value");
        let hidden = parse(&source.to_string(), &routes, true).unwrap();
        assert!(hidden.user_agent_hidden && hidden.user_agent_raw.is_empty());
        assert!(!json!(hidden).to_string().contains("private-value"));
        let mut conf = crate::routes::render(&routes).unwrap();
        caddy(&mut conf, &routes, false, false);
        assert!(conf.contains("request>headers delete") && conf.contains("request>uri delete"));
        let mut names = crate::routes::render(&routes).unwrap();
        caddy(&mut names, &routes, true, false);
        assert!(names.contains("arivo_agent_version") && !names.contains("arivo_agent_raw"));
        let mut config = json!({});
        traefik(&mut config, false);
        assert_eq!(config["accessLog"]["fields"]["defaultMode"], "drop");
        assert!(
            config["accessLog"]["fields"]["names"]
                .get("RequestPath")
                .is_none()
        );
        // Old app traffic can outlive a domain reassignment. Never grant
        // it to the new route or confuse it with a real internal router.
        for kind in ["tcp", "external", "panel"] {
            let current = routes.get_mut("app.example.org").unwrap();
            current.tcp = kind == "tcp";
            current.external = kind == "external";
            if kind == "panel" {
                current.instance = "@panel".into();
            }
            let event = parse(&row.to_string(), &routes, false).unwrap();
            assert_eq!(event.instance, "@unknown");
            assert!(!super::super::selected(
                &event,
                &[],
                &["app.example.org".into()]
            ));
        }
        for router in [
            "r0@file".to_owned(),
            format!(
                "{}@file",
                crate::traefik::router_name(&routes["app.example.org"], "secure", "")
            ),
        ] {
            row["RouterName"] = json!(router);
            assert!(parse(&row.to_string(), &routes, false).is_none());
        }
    }
    #[tokio::test]
    async fn disabled_reader_needs_no_proxy_service() -> Result<()> {
        let d = tempfile::tempdir()?;
        assert_eq!(
            handle(d.path(), None, false, false, None).await?["events"],
            json!([])
        );
        assert_eq!(
            handle(d.path(), Some(false), false, false, None).await?,
            true
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires the pinned Caddy archive"]
    async fn caddy_live_access_metadata_contains_neither_headers_nor_uri() -> Result<()> {
        use tokio::{net::TcpListener, time::sleep};
        let exe = std::env::var("ARIVO_TEST_CADDY")?;
        let temp = tempfile::tempdir()?;
        let listen = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listen.local_addr()?;
        drop(listen);
        let mut all = routes();
        let mut rule = all.remove("app.example.org").unwrap();
        rule.host = format!(":{}", addr.port());
        let backend = TcpListener::bind("127.0.0.1:0").await?;
        let upstream = backend.local_addr()?;
        rule.target = upstream.to_string();
        let server = tokio::spawn(async move {
            let app = axum::Router::new().fallback(|| async { axum::http::StatusCode::FORBIDDEN });
            let _ = axum::serve(backend, app).await;
        });
        all.insert(rule.host.clone(), rule);
        let log = temp.path().join("requests.jsonl");
        let mut conf = format!(
            "{{\n admin off\n auto_https off\n}}\n\nhttp://:{} {{\n bind 127.0.0.1\n reverse_proxy {upstream}\n}}\n",
            addr.port()
        );
        caddy(&mut conf, &all, true, true);
        fs::write(
            temp.path().join("Caddyfile"),
            conf.replace(CADDY, log.to_str().unwrap()),
        )?;
        let mut process = crate::broker::program(&exe)
            .env("HOME", temp.path())
            .current_dir(temp.path())
            .args(["run", "--config", "Caddyfile", "--adapter", "caddyfile"])
            .stderr(std::process::Stdio::inherit())
            .spawn()?;
        let client = reqwest::Client::builder().no_proxy().build()?;
        let reply = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                if let Ok(resp) = client
                    .get(format!("http://{addr}/private?secret=do-not-log"))
                    .header("Cookie", "example=do-not-log")
                    .header(
                        "User-Agent",
                        "Mozilla/5.0 (compatible; Googlebot/2.1; do-not-log)",
                    )
                    .header("X-Example", "do-not-log")
                    .send()
                    .await
                {
                    return resp;
                }
                sleep(std::time::Duration::from_millis(40)).await;
            }
        })
        .await?;
        assert_eq!(reply.status(), 403);
        let browser = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let reply = client
            .get(format!("http://{addr}/hello?marker=do-not-log"))
            .header("User-Agent", browser)
            .send()
            .await?;
        assert_eq!(reply.status(), 403);
        sleep(std::time::Duration::from_millis(100)).await;
        process.kill().await?;
        let data = fs::read_to_string(log)?;
        assert!(
            !data.contains("do-not-log") && !data.contains("private") && !data.contains("headers")
        );
        let event =
            parse(data.lines().next().unwrap(), &all, true).context("Не получено событие Caddy")?;
        assert_eq!(event.status, 403);
        assert_eq!(event.user_agent, "Googlebot");
        assert!(event.user_agent_raw.is_empty() && event.user_agent_hidden);
        let line = data
            .lines()
            .nth(1)
            .context("Не получен User-Agent браузера")?;
        let browser_event = parse(line, &all, true).context("Не разобран запрос браузера")?;
        assert_eq!(browser_event.user_agent_raw, browser);
        assert!(parse(line, &all, false).unwrap().user_agent_raw.is_empty());
        assert_eq!(
            json!(browser_event)["agent_details"]["version"],
            "131.0.0.0"
        );
        assert_eq!(event.address, "127.0.0.1");
        assert_eq!(event.port, Some(addr.port()));
        assert_eq!(event.upstream, Some(403));
        assert_eq!(event.backend, upstream.to_string());
        assert_eq!(event.stage, "Application");
        server.abort();
        Ok(())
    }
}
