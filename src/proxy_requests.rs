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
pub fn caddy(conf: &mut String, all: &BTreeMap<String, Route>) {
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
        *conf = conf.replacen(&marker, &format!("{marker}{block}"), 1);
    }
}
pub fn traefik(config: &mut Value) {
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
}
fn parse(input: &str, all: &BTreeMap<String, Route>) -> Option<Event> {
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
    event.path = "/…".into();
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
    for line in buf.split_inclusive(|v| *v == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        pos += line.len() as u64;
        if let Some(event) = std::str::from_utf8(line)
            .ok()
            .and_then(|line| parse(line, &all))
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

pub async fn handle(root: &Path, change: Option<bool>) -> Result<Value> {
    let mode = gateway::engine(root)?;
    let Some(want) = change else {
        return read(root, mode);
    };
    let _hold = crate::runtime::lock(root)?;
    let original = enabled(root);
    let file = root.join(FLAG);
    if want == original {
        return Ok(json!(true));
    }
    ensure!(
        !want || mode != Engine::None,
        "Сначала включите управляемый прокси или оставьте только журнал панели"
    );
    let routes = routes::list(root)?;
    let set = |flag: bool| -> Result<()> {
        if flag {
            write_atomic(&file, "1", 0o600)?;
        } else if file.exists() {
            fs::remove_file(&file)?;
        }
        Ok(())
    };
    set(want)?;
    if routes.values().any(|r| r.enabled && !r.external)
        && let Err(e) = gateway::apply(root, mode, &routes).await
    {
        set(original)?;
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
        let event=parse(&json!({"request":{"proto":"HTTP/2","method":"GET","host":"app.example.org:443","remote_ip":"192.0.2.31","remote_port":"9123","uri":"/secret?x=sample","client_ip":"203.0.113.12"},"status":502,"duration":0.012}).to_string(),&routes).unwrap();
        assert_eq!(event.client, "192.0.2.31");
        assert_eq!(event.status, 502);
        assert!(event.upstream.is_none());
        assert_eq!(event.instance, "shop:prod");
        assert!(!json!(event).to_string().contains("secret"));
        let row = json!({"RequestHost":"app.example.org","RequestMethod":"HEAD","ClientAddr":"192.0.2.42:1500","ClientHost":"malicious","OriginStatus":404,"DownstreamStatus":404,"ServiceAddr":"127.0.0.1:8080","Duration":1_000_000});
        let event = parse(&row.to_string(), &routes).unwrap();
        assert_eq!(event.peer, "192.0.2.42");
        assert_eq!(event.upstream, Some(404));
        let mut conf = crate::routes::render(&routes).unwrap();
        caddy(&mut conf, &routes);
        assert!(conf.contains("request>headers delete") && conf.contains("request>uri delete"));
        let mut config = json!({});
        traefik(&mut config);
        assert_eq!(config["accessLog"]["fields"]["defaultMode"], "drop");
        assert!(
            config["accessLog"]["fields"]["names"]
                .get("RequestPath")
                .is_none()
        );
        routes.get_mut("app.example.org").unwrap().tcp = true;
        assert!(parse(&row.to_string(), &routes).is_none());
    }
    #[tokio::test]
    async fn disabled_reader_needs_no_proxy_service() -> Result<()> {
        let d = tempfile::tempdir()?;
        assert_eq!(handle(d.path(), None).await?["events"], json!([]));
        assert_eq!(handle(d.path(), Some(false)).await?, true);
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
        all.insert(rule.host.clone(), rule);
        let log = temp.path().join("requests.jsonl");
        let mut conf = format!(
            "{{\n admin off\n auto_https off\n}}\n\nhttp://:{} {{\n bind 127.0.0.1\n respond 403\n}}\n",
            addr.port()
        );
        caddy(&mut conf, &all);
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
        sleep(std::time::Duration::from_millis(100)).await;
        process.kill().await?;
        let data = fs::read_to_string(log)?;
        assert!(
            !data.contains("do-not-log") && !data.contains("private") && !data.contains("headers")
        );
        let event =
            parse(data.lines().next().unwrap(), &all).context("Не получено событие Caddy")?;
        assert_eq!(event.status, 403);
        Ok(())
    }
}
