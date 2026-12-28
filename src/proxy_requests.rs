//! The managed proxy writes selected metadata into its private runtime
//! directory. The executor consumes bounded batches, never arbitrary log files.
use super::Event;
use crate::{
    gateway::{self, Engine},
    now,
    routes::{self, Route},
    util::{field, write_atomic},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, SeekFrom},
    net::SocketAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const FLAG: &str = "capture-http";
const CURSOR: &str = "capture-cursor";
const CADDY: &str = "/run/arivo-caddy/access.jsonl";
const TRAEFIK: &str = "/run/arivo-traefik/access.jsonl";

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
        "RequestPort",
        "RequestScheme",
        "RequestProtocol",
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
fn parse(input: &str, all: &BTreeMap<String, Route>, with_header: bool) -> Option<Event> {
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
            ts: raw["ts"].as_f64().map(|t| t as i64).unwrap_or_else(now),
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
                .map(|t| t.as_second())
                .unwrap_or_else(|_| now()),
            peer: ip.clone(),
            client: ip,
            peer_port: Some(peer.port()),
            host: field(&raw, "RequestHost").to_lowercase(),
            port: field(&raw, "RequestPort").parse().ok(),
            protocol: field(&raw, "RequestProtocol").chars().take(16).collect(),
            method: field(&raw, "RequestMethod").chars().take(12).collect(),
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
            event.user_agent = "Другой клиент".into();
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
        }
        let status = raw["arivo_status"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .or_else(|| field(&raw, "arivo_status").parse().ok());
        event.upstream = status.filter(|n| (100..=599).contains(n));
        if let Ok(target) = field(&raw, "arivo_backend").parse::<SocketAddr>() {
            event.backend = target.to_string();
        }
    } else {
        event.read_agent(field(&raw, "request_User-Agent"), with_header);
    }
    if event.port.is_none() {
        event.port = match field(
            &raw,
            if event.origin == "caddy" {
                "arivo_scheme"
            } else {
                "RequestScheme"
            },
        ) {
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
    let port = event.port.map(|p| format!(":{p}")).unwrap_or_default();
    let route = all.get(&event.host).or_else(|| all.get(&port))?;
    if route.external || !route.enabled || route.tcp || route.instance == "@panel" {
        return None;
    }
    event.instance = route.instance.clone();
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

fn read(root: &Path, mode: Engine) -> Result<Value> {
    let empty = |msg: &str| json!({"events":[],"missing":0,"warning":msg});
    if !enabled(root) {
        return Ok(empty("Сбор у прокси выключен"));
    }
    if mode == Engine::None {
        return Ok(empty("На сервере нет управляемого прокси"));
    }
    if !gateway::running(mode) {
        return Ok(empty("Нет активного прокси или доступных маршрутов"));
    }
    let path = Path::new(if mode == Engine::Caddy {
        CADDY
    } else {
        TRAEFIK
    });
    if !path.try_exists()? {
        return Ok(empty("Пока нет записей управляемого прокси"));
    }
    let directory = fs::symlink_metadata(path.parent().context("Нет каталога прокси")?)?;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        directory.is_dir()
            && directory.uid() != 0
            && meta.uid() == directory.uid()
            && meta.nlink() == 1
            && meta.is_file(),
        "Не удалось подтвердить владельца журнала прокси"
    );
    let all = routes::list(root)?;
    let cursor = root.join(CURSOR);
    let mut pos = fs::read(&cursor)
        .ok()
        .and_then(|b| serde_json::from_slice::<(u64, u64, u64)>(&b).ok())
        .filter(|(dev, ino, off)| *dev == meta.dev() && *ino == meta.ino() && *off <= meta.len())
        .map(|r| r.2)
        .unwrap_or_default();
    let mut missing = 0u64;
    if meta.len().saturating_sub(pos) > 1024 * 1024 {
        pos = meta.len() - 1024 * 1024;
        missing += 1;
    }
    file.seek(SeekFrom::Start(pos))?;
    let mut buf = Vec::new();
    (&mut file).take(1024 * 1024).read_to_end(&mut buf)?;
    let mut events = vec![];
    let with_header = headers(root);
    for line in buf.split_inclusive(|v| *v == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        pos += line.len() as u64;
        if let Some(event) = std::str::from_utf8(line)
            .ok()
            .and_then(|line| parse(line, &all, with_header))
        {
            if events.len() < 400 {
                events.push(event)
            } else {
                missing += 1
            }
        }
    }
    // Drop consumed raw metadata from the proxy's private /run spool as
    // soon as we have a complete batch. Both gateways reopen in append mode.
    if pos > 0 && file.metadata()?.len() == pos {
        file.set_len(0)?;
        pos = 0;
    }
    if !buf.is_empty() {
        write_atomic(
            &cursor,
            serde_json::to_vec(&(meta.dev(), meta.ino(), pos))?,
            0o600,
        )?;
    }
    Ok(json!({"events":events,"missing":missing}))
}

pub async fn handle(
    root: &Path,
    change: Option<bool>,
    with_agent: bool,
    with_header: bool,
) -> Result<Value> {
    ensure!(
        !with_header || with_agent && change == Some(true),
        "Включите распознавание User-Agent"
    );
    let mode = gateway::engine(root)?;
    let Some(want) = change else {
        return read(root, mode);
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
        "Сначала включите управляемый прокси или оставьте только журнал панели"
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
            .context("Не удалось восстановить параметры прокси")?;
        return Err(e);
    }
    Ok(json!(true))
}

#[cfg(test)]
mod tests {
    use super::*;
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
        };
        [(route.host.clone(), route)].into_iter().collect()
    }
    #[test]
    fn both_gateways_retain_only_observed_metadata_and_drop_header_claims() {
        let mut routes = routes();
        let event=parse(&json!({"request":{"proto":"HTTP/2","method":"GET","host":"app.example.org:443","remote_ip":"192.0.2.31","remote_port":"9123","uri":"/secret?x=sample","client_ip":"203.0.113.12"},"status":502,"duration":0.012}).to_string(),&routes,false).unwrap();
        assert_eq!(event.client, "192.0.2.31");
        assert_eq!(event.status, 502);
        assert!(event.upstream.is_none());
        assert_eq!(event.instance, "shop:prod");
        assert!(!json!(event).to_string().contains("secret"));
        let row = json!({"RequestHost":"app.example.org","RequestMethod":"HEAD","ClientAddr":"192.0.2.42:1500","ClientHost":"malicious","OriginStatus":404,"DownstreamStatus":404,"ServiceAddr":"127.0.0.1:8080","Duration":1_000_000});
        let event = parse(&row.to_string(), &routes, false).unwrap();
        assert_eq!(event.peer, "192.0.2.42");
        assert_eq!(event.upstream, Some(404));
        let mut source = row.clone();
        source["request_User-Agent"] = json!("TelegramBot/1.3");
        let labels = parse(&source.to_string(), &routes, false).unwrap();
        assert_eq!(labels.user_agent, "TelegramBot");
        assert!(labels.user_agent_raw.is_empty());
        assert_eq!(json!(labels)["agent_details"]["kind"], "Бот");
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
        routes.get_mut("app.example.org").unwrap().tcp = true;
        assert!(parse(&row.to_string(), &routes, false).is_none());
    }
    #[tokio::test]
    async fn disabled_reader_needs_no_proxy_service() -> Result<()> {
        let d = tempfile::tempdir()?;
        assert_eq!(
            handle(d.path(), None, false, false).await?["events"],
            json!([])
        );
        assert_eq!(handle(d.path(), Some(false), false, false).await?, true);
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
        assert_eq!(event.stage, "Приложение");
        server.abort();
        Ok(())
    }
}
