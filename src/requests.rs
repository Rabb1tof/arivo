//! Optional incoming HTTP history. Keep query strings, cookies, arbitrary paths,
//! headers and request bodies out of the structured store.
use crate::{
    broker::{Client, Task},
    now,
    store::Store,
    util::field,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

#[path = "proxy_requests.rs"]
pub mod proxy;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub panel: bool,
    pub proxy: bool,
    pub identify: bool,
    pub user_agent: bool,
    pub network: bool,
    pub full_ip: bool,
    pub days: i64,
    pub mib: i64,
    pub projects: Vec<String>,
    pub domains: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            panel: true,
            proxy: false,
            identify: false,
            user_agent: false,
            network: false,
            full_ip: false,
            days: 7,
            mib: 100,
            projects: vec![],
            domains: vec![],
        }
    }
}
impl Settings {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=90).contains(&self.days) && (1..=1024).contains(&self.mib),
            "Укажите от 1 до 90 дней и от 1 до 1024 МиБ"
        );
        ensure!(
            !self.enabled || self.panel || self.proxy,
            "Выберите хотя бы один источник"
        );
        ensure!(
            self.projects.len() <= 128 && self.projects.iter().all(|v| crate::deploy::slug(v)),
            "Проверьте имена проектов"
        );
        ensure!(
            self.domains.len() <= 128
                && self
                    .domains
                    .iter()
                    .all(|v| crate::util::hostname(v).is_ok()),
            "Укажите домены без схемы и пути"
        );
        Ok(())
    }
    fn accepts(&self, event: &Event) -> bool {
        if !self.enabled {
            return false;
        }
        if event.origin == "panel" {
            return self.panel;
        }
        let project = event.instance.split(':').next().unwrap_or_default();
        self.proxy
            && (self.projects.is_empty() || self.projects.iter().any(|name| name == project))
            && (self.domains.is_empty() || self.domains.contains(&event.host))
    }
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Event {
    pub ts: i64,
    pub origin: String,
    pub peer: String,
    pub client: String,
    pub peer_port: Option<u16>,
    pub trusted_proxy: bool,
    pub host: String,
    pub address: String,
    pub port: Option<u16>,
    pub instance: String,
    pub backend: String,
    pub protocol: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub upstream: Option<u16>,
    pub duration_ms: u64,
    pub actor: String,
    pub user_agent: String,
    pub stage: String,
    pub reason: String,
    pub network: String,
}
// Do not persist the header itself. It is controlled by the caller and can
// include arbitrary URLs, IPs, API credentials or identifying free text.
// The order matters: a crawler can also include browser compatibility tokens.
const CLIENTS: &[(&str, &str)] = &[
    ("googlebot", "Googlebot"),
    ("googleother", "GoogleOther"),
    ("adsbot-google", "AdsBot-Google"),
    ("bingbot", "Bingbot"),
    ("yandexbot", "YandexBot"),
    ("yandeximages", "YandexImages"),
    ("duckduckbot", "DuckDuckBot"),
    ("baiduspider", "Baiduspider"),
    ("petalbot", "PetalBot"),
    ("applebot", "Applebot"),
    ("bytespider", "Bytespider"),
    ("facebookexternalhit", "FacebookExternalHit"),
    ("meta-externalagent", "Meta-ExternalAgent"),
    ("telegrambot", "TelegramBot"),
    ("discordbot", "Discordbot"),
    ("twitterbot", "Twitterbot"),
    ("whatsapp", "WhatsApp"),
    ("slackbot", "Slackbot"),
    ("linkedinbot", "LinkedInBot"),
    ("ahrefsbot", "AhrefsBot"),
    ("semrushbot", "SemrushBot"),
    ("mj12bot", "MJ12bot"),
    ("gptbot", "GPTBot"),
    ("oai-searchbot", "OAI-SearchBot"),
    ("chatgpt-user", "ChatGPT-User"),
    ("claudebot", "ClaudeBot"),
    ("claude-user", "Claude-User"),
    ("perplexitybot", "PerplexityBot"),
    ("uptime-kuma", "Uptime-Kuma"),
    ("uptimerobot", "UptimeRobot"),
    ("go-http-client", "Go-HTTP-Client"),
    ("prometheus", "Prometheus"),
    ("kube-probe", "kube-probe"),
    ("python-requests", "python-requests"),
    ("python-urllib", "Python-urllib"),
    ("python-httpx", "python-httpx"),
    ("aiohttp", "aiohttp"),
    ("postmanruntime", "Postman"),
    ("curl", "curl"),
    ("wget", "Wget"),
    ("okhttp", "OkHttp"),
    ("headlesschrome", "HeadlessChrome"),
    ("firefox", "Firefox"),
    ("fxios", "Firefox"),
    ("edg/", "Edge"),
    ("opr/", "Opera"),
    ("chrome", "Chrome"),
    ("crios", "Chrome"),
    ("safari", "Safari"),
    ("spider", "Spider"),
    ("crawler", "Crawler"),
    ("bot", "Bot"),
];
pub(super) fn claimed(raw: &str) -> String {
    let value = raw
        .chars()
        .take(768)
        .collect::<String>()
        .to_ascii_lowercase();
    if value.trim().is_empty() {
        return String::new();
    }
    CLIENTS
        .iter()
        .find(|(marker, _)| value.contains(marker))
        .map_or("Другой клиент", |(_, label)| *label)
        .into()
}
#[derive(Clone, Copy)]
pub(crate) struct Denial(pub &'static str);
pub(crate) fn reject(
    mut response: axum::response::Response,
    reason: &'static str,
) -> axum::response::Response {
    response.extensions_mut().insert(Denial(reason));
    response
}
fn describe_result(event: &mut Event) {
    if event.status < 400 {
        return;
    }
    let stage = if event.origin == "panel" {
        "Панель Arivo"
    } else if event.upstream.is_some_and(|s| s == event.status) {
        "Приложение"
    } else if event.origin == "traefik" && event.upstream.is_none() {
        "Traefik"
    } else if event.origin == "caddy" && event.upstream.is_none() {
        "Caddy или приложение"
    } else {
        "Прокси"
    };
    event.stage = stage.into();
    if !event.reason.is_empty() {
        return;
    }
    event.reason = match event.status {
        401 if event.origin == "panel" => "Требуется действующий сеанс или ключ доступа",
        401 => "Запрошена аутентификация. Причина отказа не передана.",
        403 if stage == "Приложение" => {
            "Приложение отказало в доступе. Проверьте его журнал."
        }
        403 => "Доступ запрещён. Точное правило не сообщено источником.",
        404 => "Адрес не найден. Сам по себе этот ответ не означает блокировку.",
        405 => "Метод запроса не поддерживается",
        413 => "Превышен допустимый размер запроса",
        429 => "Ограничена частота или число запросов. Конкретный лимит не передан.",
        502..=504 => {
            "Ошибка при обработке запроса. Проверьте доступность приложения и журнал прокси."
        }
        _ => "Источник сообщил только код ответа",
    }
    .into()
}

fn mask(ip: &str) -> String {
    match ip.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, c, _] = ip.octets();
            format!("{a}.{b}.{c}.×")
        }
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:…")
        }
        _ if ip.contains('×') || ip.ends_with('…') => ip.to_owned(),
        _ => String::new(),
    }
}
impl Event {
    fn clean(&mut self, options: &Settings) {
        if !options.user_agent {
            self.user_agent.clear();
        }
        if !options.identify {
            self.actor.clear();
        }
        if options.network {
            self.network = match self.client.parse::<IpAddr>() {
                Ok(ip) if ip.is_loopback() => "Локальный узел",
                Ok(IpAddr::V4(ip)) if ip.is_private() || ip.is_link_local() => "Частная сеть",
                Ok(IpAddr::V6(ip)) if ip.is_unique_local() || ip.is_unicast_link_local() => {
                    "Частная сеть"
                }
                Ok(_) => "Внешняя сеть",
                _ => "",
            }
            .into();
        }
        if !options.full_ip {
            self.peer = mask(&self.peer);
            self.client = mask(&self.client);
        }
    }
}

tokio::task_local! {static ATTRIBUTION:RefCell<(String,Option<IpAddr>)>;}
pub fn identity(value: &str) {
    let _ = ATTRIBUTION.try_with(|a| a.borrow_mut().0 = value.chars().take(80).collect());
}
pub fn trusted(ip: IpAddr) {
    let _ = ATTRIBUTION.try_with(|a| a.borrow_mut().1 = Some(ip));
}
pub async fn capture<F: Future<Output = axum::response::Response>>(
    log: &Journal,
    mut event: Event,
    f: F,
) -> axum::response::Response {
    let begin = std::time::Instant::now();
    ATTRIBUTION
        .scope(RefCell::new((String::new(), None)), async move {
            let result = f.await;
            event.duration_ms = begin.elapsed().as_millis() as u64;
            event.status = result.status().as_u16();
            if let Some(reason) = result.extensions().get::<Denial>() {
                event.reason = reason.0.into();
            }
            describe_result(&mut event);
            let (actor, ip) = ATTRIBUTION.with(|a| a.borrow().clone());
            event.actor = actor;
            if let Some(ip) = ip {
                if event.client != ip.to_string() {
                    event.trusted_proxy = true;
                    if event.protocol == "HTTP" {
                        event.protocol = "HTTPS".into();
                        event.port = Some(443);
                    }
                }
                event.client = ip.to_string();
            }
            log.accept(event);
            result
        })
        .await
}

pub fn panel_event(
    host: &str,
    peer: Option<SocketAddr>,
    bound: SocketAddr,
    method: &str,
    path: &str,
    tls: bool,
) -> Event {
    let address = host.parse::<axum::http::uri::Authority>().ok();
    let host = address
        .as_ref()
        .map(|h| h.host().trim_matches(['[', ']']).to_ascii_lowercase())
        .unwrap_or_default();
    let client = peer
        .map(|p| p.ip().to_canonical().to_string())
        .unwrap_or_default();
    let path = if path.starts_with("/api/v1/") {
        // Retain operation vocabulary only. Tab and webhook secrets are never
        // meaningful components of a displayed route.
        let op = path.rsplit('/').next().unwrap_or_default();
        if path.contains("/auth/") {
            "/api/v1/auth/…".into()
        } else if crate::permission::OPS.iter().any(|o| o.name == op) {
            format!("/api/v1/…/{op}")
        } else {
            "/api/v1/…".into()
        }
    } else if matches!(
        path,
        "/" | "/healthz"
            | "/robots.txt"
            | "/favicon.ico"
            | "/login"
            | "/wp-login.php"
            | "/wp-admin"
            | "/.env"
            | "/.git/config"
            | "/xmlrpc.php"
            | "/sitemap.xml"
    ) {
        path.into()
    } else if path.starts_with("/hooks/") {
        "/hooks/…".into()
    } else {
        "/…".into()
    };
    Event {
        ts: now(),
        origin: "panel".into(),
        instance: "@panel".into(),
        peer: client.clone(),
        client,
        peer_port: peer.map(|p| p.port()),
        address: bound.ip().to_string(),
        host,
        port: address.and_then(|a| a.port_u16()).or(Some(bound.port())),
        method: method.chars().take(12).collect(),
        path,
        protocol: if tls { "HTTPS" } else { "HTTP" }.into(),
        ..Event::default()
    }
}

#[derive(Clone, Default)]
pub struct Journal {
    active: Arc<RwLock<Settings>>,
    buffer: Arc<Mutex<Vec<Event>>>,
    missing: Arc<AtomicU64>,
    write: Arc<tokio::sync::Mutex<()>>,
    warning: Arc<Mutex<String>>,
}
impl Journal {
    pub fn panel(&self) -> bool {
        let s = self.active.read().unwrap();
        s.enabled && s.panel
    }
    fn accept(&self, mut event: Event) {
        let s = self.active.read().unwrap();
        if !s.accepts(&event) {
            return;
        }
        event.clean(&s);
        let mut buffer = self.buffer.lock().unwrap();
        if buffer.len() >= 1024 {
            self.missing.fetch_add(1, Ordering::Relaxed);
            return;
        }
        buffer.push(event)
    }
    pub async fn start(&self, db: Store, broker: Client) -> Result<()> {
        *self.active.write().unwrap() = db.load("request-policy").await?.unwrap_or_default();
        let log = self.clone();
        tokio::spawn(async move {
            let mut tick = 0u32;
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                tick = tick.wrapping_add(1);
                let options = log.active.read().unwrap().clone();
                if options.enabled
                    && broker.enabled()
                    && tick % 15 == 1
                    && let Ok(access) = broker.run(Task::Permissions).await
                    && matches!(access["schema"].as_u64(), Some(1 | 2))
                    && (access["review"] == false || access["previous"].is_string())
                    && !crate::local_policy::allowed(
                        &access,
                        crate::local_policy::Feature::Requests,
                    )
                {
                    // Stop the underlying capture as well as future reads when
                    // a local administrator withdraws permission. An unavailable
                    // broker or an upgrade in progress must not erase the policy.
                    let mut disabled = options.clone();
                    disabled.enabled = false;
                    let result = log
                        .call(
                            &db,
                            &broker,
                            "access-log-save",
                            json!({"settings":disabled,"confirm":true}),
                        )
                        .await;
                    *log.warning.lock().unwrap()=match result{
                        Ok(_)=>"Сбор отключён в разрешениях сервера. Для включения требуется sudo arivo settings --enable requests.".to_owned(),
                        Err(error)=>format!("Проверьте отключение сбора обращений · {error}"),
                    };
                    continue;
                }
                if options.enabled
                    && options.proxy
                    && tick.is_multiple_of(3)
                    && let Err(e) = log.consume(&broker).await
                {
                    *log.warning.lock().unwrap() = e.to_string();
                }
                if (!log.buffer.lock().unwrap().is_empty() || tick.is_multiple_of(150))
                    && let Err(e) = log.flush(&db).await
                {
                    *log.warning.lock().unwrap() = e.to_string();
                }
            }
        });
        Ok(())
    }
    async fn consume(&self, broker: &Client) -> Result<()> {
        let _hold = self.write.lock().await;
        let data = broker
            .run(Task::Observe {
                settings: None,
                user_agent: false,
            })
            .await?;
        self.missing.fetch_add(
            data["missing"].as_u64().unwrap_or_default(),
            Ordering::Relaxed,
        );
        *self.warning.lock().unwrap() = field(&data, "warning").to_owned();
        let events: Vec<Event> = serde_json::from_value(data["events"].clone())?;
        for entry in events {
            self.accept(entry)
        }
        Ok(())
    }
    async fn flush(&self, db: &Store) -> Result<()> {
        let _hold = self.write.lock().await;
        let entries = std::mem::take(&mut *self.buffer.lock().unwrap());
        let count = entries.len();
        let policy = self.active.read().unwrap().clone();
        if let Err(e) = db
            .run(move |c| {
                let tx = c.transaction()?;
                let mut offset = tx.query_row(
                    "SELECT COALESCE((SELECT id+size FROM requests ORDER BY id DESC LIMIT 1),1)",
                    [],
                    |row| row.get::<_, i64>(0),
                )?;
                for row in entries {
                    let data = serde_json::to_string(&row)?;
                    let size = (data.len() + 128) as i64;
                    tx.execute(
                        "INSERT INTO requests(id,ts,size,body) VALUES(?1,?2,?3,?4)",
                        rusqlite::params![offset, row.ts, size, data],
                    )?;
                    offset += size;
                }
                tx.execute(
                    "DELETE FROM requests WHERE id<?1",
                    [offset - policy.mib * 1024 * 1024],
                )?;
                tx.execute(
                    "DELETE FROM requests WHERE ts<?1",
                    [now() - policy.days * 86400],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
        {
            self.missing.fetch_add(count as u64, Ordering::Relaxed);
            return Err(e);
        }
        Ok(())
    }

    pub async fn call(
        &self,
        db: &Store,
        broker: &Client,
        action: &str,
        data: Value,
    ) -> Result<Value> {
        let prev = self.active.read().unwrap().clone();
        match action {
            "access-log-settings" => Ok(
                json!({"settings":prev,"revision":crate::util::digest(serde_json::to_vec(&prev)?),"missing":self.missing.load(Ordering::Relaxed),"warning":self.warning.lock().unwrap().clone()}),
            ),
            "access-log-save" => {
                let next: Settings = serde_json::from_value(data["settings"].clone())
                    .context("Проверьте параметры журнала")?;
                next.validate()?;
                ensure!(
                    data["confirm"] == true,
                    "Подтвердите выбранные источники и срок хранения"
                );
                let _hold = self.write.lock().await;
                ensure!(
                    *self.active.read().unwrap() == prev,
                    "Настройки уже изменились. Откройте их заново"
                );
                let reset = (prev.full_ip && !next.full_ip)
                    || (prev.identify && !next.identify)
                    || (prev.network && !next.network)
                    || (prev.user_agent && !next.user_agent);
                // Old clients used a single explicit confirm for the whole
                // operation. A reviewed form must bind the decision to what
                // it displayed, including which switches trigger a purge.
                if let Some(revision) = data.get("revision") {
                    ensure!(
                        revision == &crate::util::digest(serde_json::to_vec(&prev)?),
                        "Настройки сбора изменились. Обновите журнал и проверьте параметры заново"
                    );
                    ensure!(
                        !reset || data["clear_history"] == true,
                        "Подтвердите удаление всей истории обращений на выбранном сервере"
                    );
                }
                if (prev.enabled && prev.proxy) != (next.enabled && next.proxy)
                    || (next.enabled && next.proxy && prev.user_agent != next.user_agent)
                {
                    ensure!(
                        broker.enabled(),
                        "Для журналов прокси нужен установленный исполнитель"
                    );
                    broker
                        .run(Task::Observe {
                            settings: Some(next.enabled && next.proxy),
                            user_agent: next.user_agent,
                        })
                        .await?;
                }
                if let Err(e) = db.save("request-policy", &next).await {
                    if prev.proxy || next.proxy {
                        let _ = broker
                            .run(Task::Observe {
                                settings: Some(prev.enabled && prev.proxy),
                                user_agent: prev.user_agent,
                            })
                            .await;
                    }
                    return Err(e);
                }
                *self.active.write().unwrap() = next.clone();
                self.warning.lock().unwrap().clear();
                if reset {
                    self.buffer.lock().unwrap().clear();
                    db.run(|c| Ok(c.execute("DELETE FROM requests", [])?))
                        .await?;
                }
                drop(_hold);
                self.flush(db).await?;
                db.audit(
                    "security",
                    if next.enabled {
                        "Включён журнал обращений"
                    } else {
                        "Журнал обращений отключён"
                    },
                )
                .await?;
                Ok(json!({"enabled":next.enabled}))
            }
            "access-log-clear" => {
                ensure!(data["confirm"] == true, "Подтвердите очистку журнала");
                let _hold = self.write.lock().await;
                if prev.enabled && prev.proxy {
                    broker
                        .run(Task::Observe {
                            settings: None,
                            user_agent: false,
                        })
                        .await?;
                }
                self.buffer.lock().unwrap().clear();
                self.missing.store(0, Ordering::Relaxed);
                db.run(|c| Ok(c.execute("DELETE FROM requests", [])?))
                    .await?;
                db.audit("security", "Очищен журнал обращений").await?;
                Ok(json!(true))
            }
            "access-log" | "access-log-full" => {
                let full = action == "access-log-full";
                ensure!(!full || prev.full_ip, "Сбор полного IP отключён");
                self.flush(db).await?;
                let _hold = self.write.lock().await;
                let active = self.active.read().unwrap().clone();
                let result = query(db, data, full && active.full_ip, &active).await?;
                Ok(result)
            }
            _ => bail!("Неизвестная операция журнала"),
        }
    }
}

async fn query(db: &Store, data: Value, full: bool, settings: &Settings) -> Result<Value> {
    let from = data["from"]
        .as_i64()
        .unwrap_or_default()
        .max(now() - settings.days * 86400);
    let to = data["to"].as_i64().unwrap_or(i64::MAX);
    let before = data["before"].as_i64().unwrap_or(i64::MAX);
    let limit = data["limit"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
    let identify = settings.identify;
    let show_agent = settings.user_agent;
    let network = settings.network;
    db.run(move|c|{
        let mut stmt=c.prepare_cached("SELECT id,body FROM requests WHERE id<? AND ts>=? AND ts<=? ORDER BY id DESC LIMIT 5000")?;
        let mut cursor=stmt.query(rusqlite::params![before,from,to])?;
        let mut rows=Vec::new();
        let mut next=None;
        let mut scanned=0;
        while let Some(record)=cursor.next()?{
            scanned+=1;
            let position=record.get::<_,i64>(0)?;
            next=Some(position);
            let mut item:Event=serde_json::from_str(&record.get::<_,String>(1)?)?;
            if !full{item.client=mask(&item.client);item.peer=mask(&item.peer);}
            if !identify{item.actor.clear()}
            if !show_agent{item.user_agent.clear()}
            describe_result(&mut item);
            if !network{item.network.clear()}
            if let Some(allowed)=data["allowed_targets"].as_array() && !allowed.iter().any(|t|{
                let project=field(t,"project");
                let instance=field(t,"instance");
                item.instance.split_once(':').is_some_and(|(p,i)|p==project&&(instance.is_empty()||i==instance))
            }){continue}
            let ip=field(&data,"address");
            let host=field(&data,"host").to_lowercase();
            let project=field(&data,"instance");
            if !host.is_empty()&&!item.host.contains(&host) || !ip.is_empty()&& !item.peer.contains(ip)&&!item.client.contains(ip)
                || !project.is_empty()&&item.instance!=project
                || data["denied"]==true && !matches!(item.status,401|403|429)
                || !field(&data,"agent").is_empty()&&!item.user_agent.to_lowercase().contains(&field(&data,"agent").to_lowercase())
                || data["status"].as_u64().is_some_and(|n|n!=item.status as u64)
                || data["port"].as_u64().is_some_and(|n|item.port.map(u64::from)!=Some(n)&&item.peer_port.map(u64::from)!=Some(n))
                || !field(&data,"origin").is_empty()&&data["origin"]!=item.origin{continue}
            rows.push(item);
            if rows.len()==limit{break}
        }
        let more=rows.len()==limit||scanned==5000;
        Ok(json!({"items":rows,"before":if more{next}else{None},"full_ip":full}))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn logs_are_opt_in_bounded_and_do_not_record_dynamic_paths() -> Result<()> {
        let log = Journal::default();
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let client = Client(None);
        assert!(log.consume(&client).await.is_err());
        let event = panel_event(
            "app.test:8443",
            Some("192.0.2.3:12345".parse()?),
            "127.0.0.1:8731".parse()?,
            "POST",
            "/hooks/id/private-value",
            true,
        );
        log.accept(event.clone());
        assert!(log.buffer.lock().unwrap().is_empty());
        log.call(
            &db,
            &client,
            "access-log-save",
            json!({"settings":{"enabled":true,"days":1,"mib":1},"confirm":true}),
        )
        .await?;
        let mut old = event.clone();
        old.ts -= 86401;
        log.accept(old);
        log.accept(event.clone());
        let reply = log
            .call(&db, &client, "access-log", json!({"port":8443}))
            .await?;
        assert_eq!(reply["items"].as_array().unwrap().len(), 1);
        assert_eq!(reply["items"][0]["client"], "192.0.2.×");
        assert!(!reply.to_string().contains("private-value"));
        assert!(
            log.call(&db, &client, "access-log-full", json!({}))
                .await
                .is_err()
        );
        for _ in 0..4 {
            for _ in 0..1000 {
                log.accept(event.clone())
            }
            log.flush(&db).await?;
        }
        db.run(|c| {
            let bytes: i64 = c.query_row("SELECT SUM(size) FROM requests", [], |r| r.get(0))?;
            assert!(bytes <= 1024 * 1024);
            Ok(())
        })
        .await?;
        log.call(&db, &client, "access-log-clear", json!({"confirm":true}))
            .await?;
        assert_eq!(
            log.call(&db, &client, "access-log", json!({})).await?["items"],
            json!([])
        );
        Ok(())
    }
}
