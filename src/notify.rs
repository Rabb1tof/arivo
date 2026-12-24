//! Hub-side channels. Configuring a sender does not create per-service timers.
//! One bounded queue, one optional Telegram long poll and one periodic evaluation.
use crate::{
    metrics::Snapshot,
    node::Node,
    now,
    store::Store,
    util::{field, ident},
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Notify};

const IDS: [&str; 4] = ["telegram", "discord", "mail", "webhook"];
const TOPICS: [&str; 4] = ["urgent", "load", "deploy", "summary"];
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Channel {
    enabled: bool,
    address: String,
    secret: String,
    user: String,
    from: String,
    port: u16,
    server: String,
}
impl Channel {
    fn public(&self) -> Value {
        json!({"enabled":self.enabled,"address":self.address,"has_secret":!self.secret.is_empty(),
            "user":self.user,"server":self.server,"port":self.port,"from":self.from})
    }
    fn validate(&self, id: &str) -> Result<()> {
        ensure!(
            IDS.contains(&id) && self.secret.len() <= 2048 && self.address.len() <= 300,
            "Проверьте канал"
        );
        if !self.enabled {
            return Ok(());
        }
        match id {
            "telegram" => {
                let (bot, key) = self
                    .secret
                    .split_once(':')
                    .context("Укажите токен Telegram")?;
                ensure!(
                    bot.parse::<u64>().is_ok()
                        && key.len() >= 16
                        && key
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                    "Неверный формат токена"
                );
                ensure!(
                    self.address.parse::<u64>().is_ok_and(|v| v > 0),
                    "Укажите ID личного чата с ботом"
                );
            }
            "mail" => {
                self.address
                    .parse::<lettre::message::Mailbox>()
                    .context("Проверьте адрес получателя")?;
                self.from
                    .parse::<lettre::message::Mailbox>()
                    .context("Проверьте адрес отправителя")?;
                crate::util::hostname(&self.server)?;
                ensure!(
                    matches!(self.port, 465 | 587)
                        && !self.user.is_empty()
                        && !self.secret.is_empty(),
                    "Нужен SMTP с TLS на порту 465 или 587"
                );
            }
            "discord" | "webhook" => {
                let url = url::Url::parse(&self.secret).context("Укажите HTTPS-адрес")?;
                ensure!(
                    url.scheme() == "https"
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.domain().is_some(),
                    "Требуется HTTPS-адрес без логина и пароля"
                );
                if id == "discord" {
                    ensure!(
                        url.domain() == Some("discord.com")
                            && url.path().starts_with("/api/webhooks/"),
                        "Укажите адрес вебхука Discord"
                    )
                }
            }
            _ => bail!("Неизвестный канал"),
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    routes: BTreeMap<String, Vec<String>>,
    thresholds: [u8; 3],
    minutes: u16,
    daily: bool,
    hour: u8,
    minute: u8,
    traffic_gb: u32,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            routes: Default::default(),
            thresholds: [85, 90, 90],
            minutes: 5,
            daily: false,
            hour: 9,
            minute: 0,
            traffic_gb: 0,
        }
    }
}
impl Rules {
    fn summary_routed(&self) -> bool {
        self.routes
            .get("summary")
            .is_some_and(|receivers| !receivers.is_empty())
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.daily || self.summary_routed(),
            "Выберите получателя ежедневной сводки"
        );
        ensure!(
            self.thresholds.iter().all(|&x| x <= 100)
                && self.minutes >= 1
                && self.minutes <= 1440
                && self.hour < 24
                && self.minute < 60,
            "Проверьте значения порогов и времени"
        );
        for (topic, targets) in &self.routes {
            ensure!(
                TOPICS.contains(&topic.as_str())
                    && targets.len() <= 4
                    && targets
                        .iter()
                        .enumerate()
                        .all(|(i, k)| !targets[..i].contains(k))
                    && targets.iter().all(|id| IDS.contains(&id.as_str())),
                "Неизвестный канал или категория"
            );
        }
        Ok(())
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Config {
    channels: BTreeMap<String, Channel>,
    rules: BTreeMap<String, Rules>,
}
#[derive(Default)]
struct Threshold {
    since: Option<i64>,
    alarm: bool,
}
impl Threshold {
    fn evaluate(&mut self, ts: i64, v: Option<f64>, limit: u8, minutes: u16) -> Option<bool> {
        if limit == 0 {
            *self = Self::default();
            return None;
        }
        let Some(value) = v else {
            self.since = None;
            return None;
        };
        if value >= limit as f64 {
            let since = *self.since.get_or_insert(ts);
            if !self.alarm && ts - since >= i64::from(minutes) * 60 {
                self.alarm = true;
                return Some(true);
            }
        } else {
            self.since = None;
            if self.alarm && value <= (f64::from(limit) - 3.).max(0.) {
                self.alarm = false;
                return Some(false);
            }
        }
        None
    }
}
#[derive(Clone, Default)]
pub struct Notifications {
    wake: Arc<Notify>,
    config_lock: Arc<Mutex<()>>,
    client: Arc<tokio::sync::OnceCell<reqwest::Client>>,
    #[cfg(test)]
    test_origin: Option<String>,
    #[cfg(test)]
    test_smtp: Option<(u16, String)>,
}
fn summary(s: &Snapshot) -> String {
    let cpu = s.usage.cpu.map_or("—".into(), |v| format!("{v:.1}%"));
    let ratio = |n: Option<u64>, total: u64| {
        if let Some(n) = n
            && total > 0
        {
            format!("{:.1}%", n as f64 * 100. / total as f64)
        } else {
            "—".into()
        }
    };
    format!(
        "{} · CPU {cpu} · ОЗУ {} · диск {} · свободно {:.2} ГиБ",
        s.host.name,
        ratio(s.usage.ram, s.host.total),
        ratio(s.usage.disk, s.host.capacity),
        s.free as f64 / 1073741824.
    )
}
async fn queue(store: &Store, channel: &str, node: &str, message: String) -> Result<()> {
    let channel = channel.to_owned();
    let node = node.to_owned();
    let msg = message.chars().take(1500).collect::<String>();
    store.run(move|c|{
        let tx=c.transaction()?;
        tx.execute("DELETE FROM deliveries WHERE id IN (SELECT id FROM deliveries WHERE state!='waiting' ORDER BY id DESC LIMIT -1 OFFSET 255)",[])?;
        let pending:i64=tx.query_row("SELECT count(*) FROM deliveries WHERE state='waiting'",[],|r|r.get(0))?;
        ensure!(pending<64,"Очередь уведомлений заполнена");
        tx.execute("INSERT INTO deliveries(ts,channel,node,message,state,due,tries) VALUES(?1,?2,?3,?4,'waiting',?1,0)",
            rusqlite::params![now(),channel,node,msg])?;
        tx.commit()?;Ok(())
    }).await
}
async fn telegram_answer(node: &Node, fleet: &crate::fleet::Fleet, cmd: &str) -> Result<String> {
    let s = node.metrics.latest.borrow().clone();
    let answer = match cmd {
        "/status" | "/cpu" | "/ram" | "/disk" => summary(&s),
        "/projects" => node
            .deployments()
            .await?
            .iter()
            .map(|d| {
                format!(
                    "{} · {}",
                    d.config.id(),
                    if d.runtime.running {
                        "работает"
                    } else {
                        "остановлен"
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "/nodes" => {
            let mut lines = vec![summary(&s)];
            for (_, name, snap) in fleet.snapshots().await? {
                lines.push(snap.map_or_else(|| format!("{name} · нет связи"), |v| summary(&v)));
            }
            lines.join("\n")
        }
        "/top" => {
            let mut v = s.services.iter().collect::<Vec<_>>();
            v.sort_by_key(|(_, u)| std::cmp::Reverse(u.ram));
            v.iter()
                .take(5)
                .map(|(k, u)| format!("{k} · {} МиБ", u.ram.unwrap_or(0) / 1048576))
                .collect::<Vec<_>>()
                .join("\n")
        }
        "/traffic" => {
            let report = node.metrics.traffic(s.host.interface.clone(), 30).await?;
            let bytes: u64 = report["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["rx"].as_u64().unwrap_or(0) + d["tx"].as_u64().unwrap_or(0))
                .sum();
            format!(
                "{} · {:.2} ГиБ за 30 дней",
                s.host.interface,
                bytes as f64 / 1073741824.
            )
        }
        "/alerts" | "/security" | "/deploys" => {
            let kind = match cmd {
                "/alerts" => "alert",
                "/security" => "security",
                _ => "deploy",
            };
            node.db
                .events(Some(kind.into()), 8)
                .await?
                .iter()
                .map(|e| field(e, "message"))
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => "/status /nodes /projects /cpu /ram /disk /top /traffic /security /alerts /deploys"
            .into(),
    };
    Ok(answer)
}
impl Notifications {
    fn telegram_url(&self, secret: &str, method: &str) -> String {
        #[cfg(test)]
        if let Some(base) = &self.test_origin {
            return format!("{base}/bot{secret}/{method}");
        }
        format!("https://api.telegram.org/bot{secret}/{method}")
    }
    async fn client(&self) -> Result<&reqwest::Client> {
        self.client
            .get_or_try_init(|| async {
                reqwest::Client::builder()
                    .no_proxy()
                    .connect_timeout(Duration::from_secs(8))
                    .timeout(Duration::from_secs(35))
                    .redirect(reqwest::redirect::Policy::none())
                    .pool_max_idle_per_host(1)
                    .build()
                    .context("Не удалось создать HTTPS-клиент")
            })
            .await
    }
    pub async fn call(&self, node: &Node, action: &str, data: Value) -> Result<Value> {
        let db = &node.db;
        let _lock = self.config_lock.lock().await;
        let mut cfg = db.load::<Config>("channels").await?.unwrap_or_default();
        // Old configurations could have an active schedule without recipients.
        for rule in cfg.rules.values_mut() {
            rule.daily &= rule.summary_routed();
        }
        let k = field(&data, "channel");
        let target = data["node"].as_str().unwrap_or("local");
        ident(target)?;
        match action{
            "channels"=>{
                let channels:serde_json::Map<_,_>=cfg.channels.iter().map(|(id,ch)|(id.clone(),ch.public())).collect();
                return Ok(json!({"channels":channels,"rules":cfg.rules.get(target).cloned().unwrap_or_default()}))
            }
            "channel-set"=>{
                let mut ch:Channel=serde_json::from_value(data["config"].clone())?;
                if !ch.enabled{
                    for rules in cfg.rules.values_mut(){
                        for list in rules.routes.values_mut(){list.retain(|v|v!=k)}
                        rules.daily &= rules.summary_routed();
                    }
                    cfg.channels.remove(k);
                    let key=k.to_owned();
                    db.run(move|c|{c.execute("UPDATE deliveries SET state='cancelled' WHERE channel=? AND state='waiting'",[key])?;Ok(())}).await?;
                    if k=="telegram"{db.delete("tg-offset").await?;}
                }else{
                    if ch.secret.is_empty(){ch.secret=cfg.channels.get(k).context("Укажите данные подключения")?.secret.clone()}
                    ch.validate(k)?;
                    if k=="telegram"&&cfg.channels.get(k).is_some_and(|v|v.secret!=ch.secret){db.delete("tg-offset").await?;}
                    cfg.channels.insert(k.into(),ch);
                }
            }
            "rules-set"=>{
                let rules:Rules=serde_json::from_value(data["rules"].clone())?;
                rules.validate()?;
                ensure!(rules.routes.values().flatten().all(|k|cfg.channels.contains_key(k)),"Канал уже отключён");
                cfg.rules.insert(target.to_owned(),rules);
            }
            "test-channel"=>{
                ensure!(cfg.channels.get(k).is_some_and(|ch|ch.enabled),"Сначала включите канал");
                queue(db,k,target,"Arivo · Проверка подключения".into()).await?;
                self.wake.notify_one();return Ok(json!(true))
            }
            "deliveries"=>{
                return db.run(|c|{
                    let mut q=c.prepare("SELECT id,ts,channel,node,message,state,tries FROM deliveries ORDER BY id DESC LIMIT 100")?;
                    let entries=q.query_map([],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"ts":r.get::<_,i64>(1)?,"channel":r.get::<_,String>(2)?,"node":r.get::<_,String>(3)?,
                        "message":r.get::<_,String>(4)?,"state":r.get::<_,String>(5)?,"tries":r.get::<_,u32>(6)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(Value::Array(entries))
                }).await
            }
            "retry-delivery"=>{
                ensure!(cfg.channels.contains_key(k),"Подключите канал");
                let id=data["id"].as_i64().context("Проверьте отправку")?;
                let key=k.to_owned();
                db.run(move|c|{
                    ensure!(c.execute("UPDATE deliveries SET state='waiting',due=?1,tries=0 WHERE id=?2 AND channel=?3 AND state='failed'",
                        rusqlite::params![now(),id,key])?==1,"Повтор недоступен");Ok(())
                }).await?;
                self.wake.notify_one();return Ok(json!(true))
            }
            _=>bail!("Неизвестное действие")
        }
        db.save("channels", &cfg).await?;
        let message = if action == "rules-set" {
            let rule = &cfg.rules[target];
            if rule.daily {
                format!(
                    "Настройки оповещений · {target} · сводка в {:02}:{:02} МСК",
                    rule.hour, rule.minute
                )
            } else {
                format!("Настройки оповещений · {target} · сводка выключена")
            }
        } else {
            let name = match k {
                "telegram" => "Telegram",
                "smtp" => "SMTP",
                "webhook" => "Вебхук",
                "discord" => "Discord",
                _ => "Получатель",
            };
            format!(
                "{name} · {}",
                if cfg.channels.contains_key(k) {
                    "параметры сохранены"
                } else {
                    "отключён"
                }
            )
        };
        db.audit("integration", message).await?;
        self.wake.notify_one();
        Ok(json!(true))
    }

    async fn deliver(&self, id: &str, ch: &Channel, message: &str) -> Result<()> {
        if id == "mail" {
            let email = Message::builder()
                .from(ch.from.parse()?)
                .to(ch.address.parse()?)
                .subject("Arivo · Оповещение")
                .body(message.to_owned())?;
            let builder = if ch.port == 465 {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&ch.server)?
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&ch.server)?
            };
            let builder = builder.port(ch.port);
            #[cfg(test)]
            let builder = if let Some((local_port, ca)) = &self.test_smtp {
                use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
                let params = TlsParameters::builder(ch.server.clone())
                    .add_root_certificate(Certificate::from_pem(ca.as_bytes())?)
                    .build()?;
                builder.port(*local_port).tls(if ch.port == 465 {
                    Tls::Wrapper(params)
                } else {
                    Tls::Required(params)
                })
            } else {
                builder
            };
            let transport = builder
                .credentials(Credentials::new(ch.user.clone(), ch.secret.clone()))
                .build();
            transport.send(email).await?;
            return Ok(());
        }
        let client = self.client().await?;
        let req = match id {
            "telegram" => client
                .post(self.telegram_url(&ch.secret, "sendMessage"))
                .json(&json!({"chat_id":ch.address,"text":message})),
            "discord" => client
                .post(&ch.secret)
                .json(&json!({"content":message,"allowed_mentions":{"parse":[]}})),
            "webhook" => client
                .post(&ch.secret)
                .json(&json!({"source":"Arivo","ts":now(),"message":message})),
            _ => bail!("Неизвестный канал"),
        };
        let res = req.send().await?;
        ensure!(res.status().is_success(), "Канал не принял сообщение");
        Ok(())
    }
    async fn drain(&self, db: &Store, cfg: &Config) -> Result<()> {
        let pending=db.run(|c|{
            let mut query=c.prepare("SELECT id,channel,message,tries FROM deliveries WHERE state='waiting' AND due<=? ORDER BY id LIMIT 8")?;
            Ok(query.query_map([now()],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        }).await?;
        for (id, key, message, tries) in pending {
            let state = if let Some(c) = cfg.channels.get(&key).filter(|c| c.enabled) {
                match tokio::time::timeout(Duration::from_secs(12), self.deliver(&key, c, &message))
                    .await
                {
                    Ok(Ok(())) => "sent",
                    _ if tries < 2 => "waiting",
                    _ => "failed",
                }
            } else {
                "cancelled"
            };
            db.run(move|c|{
                c.execute("UPDATE deliveries SET state=?1,tries=tries+1,due=?2 WHERE id=?3 AND state='waiting'",
                    rusqlite::params![state,now()+if tries==0{15}else{90},id])?;Ok(())
            }).await?;
        }
        Ok(())
    }
    async fn telegram(&self, node: &Node, ch: &Channel, fleet: &crate::fleet::Fleet) -> Result<()> {
        let mut offset = node.db.load::<i64>("tg-offset").await?.unwrap_or(0);
        loop {
            let url = self.telegram_url(&ch.secret, "getUpdates");
            let mut res = self
                .client()
                .await?
                .post(url)
                .json(
                    &json!({"offset":offset,"timeout":25,"limit":8,"allowed_updates":["message"]}),
                )
                .send()
                .await?
                .error_for_status()?;
            let mut buf = Vec::new();
            while let Some(b) = res.chunk().await? {
                ensure!(
                    buf.len() + b.len() <= 128 * 1024,
                    "Слишком большой ответ Telegram"
                );
                buf.extend_from_slice(&b)
            }
            let v: Value = serde_json::from_slice(&buf)?;
            let previous = offset;
            for update in v["result"].as_array().context("Неверный ответ Telegram")? {
                offset = offset.max(update["update_id"].as_i64().unwrap_or(0) + 1);
                let m = &update["message"];
                if m["chat"]["type"] != "private"
                    || m["chat"]["id"].as_u64() != ch.address.parse().ok()
                    || m["from"]["id"] != m["chat"]["id"]
                {
                    continue;
                }
                let cmd = field(m, "text").split_whitespace().next().unwrap_or("");
                if !cmd.starts_with('/') {
                    continue;
                }
                let answer = telegram_answer(node, fleet, cmd).await?;
                queue(
                    &node.db,
                    "telegram",
                    "local",
                    if answer.is_empty() {
                        "Нет данных".into()
                    } else {
                        answer
                    },
                )
                .await?;
            }
            if previous != offset {
                node.db.save("tg-offset", &offset).await?
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
        }
    }

    pub async fn run(self, node: Node, fleet: crate::fleet::Fleet) {
        let mut offline: BTreeMap<String, (i64, bool)> = BTreeMap::new();
        let mut cursors = BTreeMap::new();
        let mut thresholds: BTreeMap<String, [Threshold; 3]> = BTreeMap::new();
        let mut last_event = node
            .db
            .events(None, 1)
            .await
            .unwrap_or_default()
            .first()
            .and_then(|v| v["id"].as_i64())
            .unwrap_or_default();
        loop {
            let cfg = match node.db.load::<Config>("channels").await {
                Ok(Some(c)) => c,
                Ok(None) => Config::default(),
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    continue;
                }
            };
            if cfg.channels.is_empty() {
                self.wake.notified().await;
                continue;
            }
            let telegram = async {
                if let Some(ch) = cfg.channels.get("telegram").filter(|c| c.enabled) {
                    loop {
                        let _ = self.telegram(&node, ch, &fleet).await;
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                }
                std::future::pending::<()>().await;
            };
            let deliver = async {
                loop {
                    let _ = self.drain(&node.db, &cfg).await;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            };
            let activity = async {
                loop {
                    if cfg.rules.keys().any(|k| k != "local")
                        && let Ok(nodes) = fleet.snapshots().await
                    {
                        cursors.retain(|id, _| nodes.iter().any(|n| &n.0 == id));
                        for (id, name, snapshot) in nodes {
                            let Some(rules) = cfg.rules.get(&id) else {
                                continue;
                            };
                            if !snapshot.is_some_and(|s| s.ts > now() - 60) {
                                continue;
                            }
                            let _ =
                                remote_activity(&node.db, &fleet, &id, &name, rules, &mut cursors)
                                    .await;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            };
            let evaluate = async {
                loop {
                    let _ = self
                        .evaluate(&node, &cfg, &mut thresholds, &mut last_event)
                        .await;
                    if let Ok(nodes) = fleet.snapshots().await {
                        for (id, name, s) in nodes {
                            let Some(r) = cfg.rules.get(&id) else {
                                continue;
                            };
                            let messages = if let Some(s) = s.filter(|s| s.ts > now() - 60) {
                                let mut m = evaluate_node(
                                    &node.db,
                                    r,
                                    thresholds.entry(id.clone()).or_default(),
                                    &id,
                                    &s,
                                    now(),
                                )
                                .await
                                .unwrap_or_default();
                                if offline.remove(&id).is_some_and(|(_, sent)| sent) {
                                    m.push(("urgent", format!("{name} · Связь восстановлена")))
                                }
                                m
                            } else {
                                let (start, sent) =
                                    offline.entry(id.clone()).or_insert((now(), false));
                                if !*sent && now() - *start >= 120 {
                                    *sent = true;
                                    vec![("urgent", format!("{name} · Нет связи больше 2 минут"))]
                                } else {
                                    vec![]
                                }
                            };
                            let _ = send_messages(&node.db, r, &id, messages).await;
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            };
            tokio::select! {
                _=self.wake.notified()=>{},
                _=telegram=>{},
                _=deliver=>{},
                _=evaluate=>{},
                _=activity=>{},
            }
        }
    }
    async fn evaluate(
        &self,
        node: &Node,
        cfg: &Config,
        states: &mut BTreeMap<String, [Threshold; 3]>,
        last: &mut i64,
    ) -> Result<()> {
        let snap = node.metrics.latest.borrow().clone();
        if snap.ts == 0 {
            return Ok(());
        }
        let mut messages = vec![];
        let current = now();
        if let Some(r) = cfg.rules.get("local") {
            messages.extend(
                evaluate_node(
                    &node.db,
                    r,
                    states.entry("local".into()).or_default(),
                    "local",
                    &snap,
                    current,
                )
                .await?,
            );
            if r.traffic_gb > 0 {
                let day = Utc::now().day() as i64;
                let data = node
                    .metrics
                    .traffic(snap.host.interface.clone(), day)
                    .await?;
                if let Some(alert) =
                    traffic_alert(&node.db, "local", &snap.host.name, r.traffic_gb, &data).await?
                {
                    messages.push(alert);
                }
            }
            let latest = node.db.events(None, 60).await?;
            append_events(&mut messages, &snap.host.name, &latest, last);
            send_messages(&node.db, r, "local", messages).await?;
        }
        Ok(())
    }
}
fn append_events(
    messages: &mut Vec<(&'static str, String)>,
    name: &str,
    events: &[Value],
    cursor: &mut i64,
) {
    for event in events.iter().rev() {
        let id = event["id"].as_i64().unwrap_or_default();
        if id <= *cursor {
            continue;
        }
        *cursor = id;
        let topic = match field(event, "kind") {
            "error" => "urgent",
            "security" if field(event, "message").starts_with("Неудачная") => "urgent",
            "deploy" | "project" => "deploy",
            _ => continue,
        };
        if !messages.iter().any(|(t, _)| *t == topic) {
            messages.push((topic, format!("{name} · {}", field(event, "message"))));
        }
    }
}

async fn traffic_alert(
    db: &Store,
    id: &str,
    name: &str,
    limit: u32,
    report: &Value,
) -> Result<Option<(&'static str, String)>> {
    let used = report["data"]
        .as_array()
        .context("Нет данных трафика")?
        .iter()
        .flat_map(|v| [&v["rx"], &v["tx"]])
        .filter_map(Value::as_u64)
        .fold(0u64, u64::saturating_add);
    let period = Utc::now().format("%Y-%m").to_string();
    let key = if id == "local" {
        "traffic-alert".to_owned()
    } else {
        format!("traffic-alert:{id}")
    };
    if limit == 0
        || used < u64::from(limit) * 1_000_000_000
        || db.load::<String>(&key).await?.as_ref() == Some(&period)
    {
        return Ok(None);
    }
    db.save(&key, &period).await?;
    Ok(Some((
        "load",
        format!("{name} · Лимит трафика {limit} ГБ исчерпан"),
    )))
}

// The agent has no sender credentials. Fetch only the data needed by this
// node's routes and keep a separate cursor for each connected server.
pub(crate) async fn remote_activity(
    db: &Store,
    fleet: &crate::fleet::Fleet,
    id: &str,
    name: &str,
    rules: &Rules,
    cursors: &mut BTreeMap<String, i64>,
) -> Result<()> {
    let routed = |topic| {
        rules
            .routes
            .get(topic)
            .is_some_and(|targets| !targets.is_empty())
    };
    let mut messages = vec![];
    if routed("urgent") || routed("deploy") {
        let cursor = cursors.get(id).copied();
        let data = fleet.call(id, "events", &json!({"after":cursor})).await?;
        let entries = data.as_array().context("Нет событий узла")?;
        if let Some(last) = cursors.get_mut(id) {
            append_events(&mut messages, name, entries, last);
        } else {
            // Do not announce every old deployment when enabling a channel.
            let latest = entries
                .first()
                .and_then(|v| v["id"].as_i64())
                .unwrap_or_default();
            cursors.insert(id.to_owned(), latest);
        }
    }
    if !messages.is_empty() {
        send_messages(db, rules, id, messages).await?;
    }
    if routed("load") && rules.traffic_gb > 0 {
        let report = fleet
            .call(id, "traffic", &json!({"days":Utc::now().day()}))
            .await?;
        if let Some(alert) = traffic_alert(db, id, name, rules.traffic_gb, &report).await? {
            send_messages(db, rules, id, vec![alert]).await?;
        }
    }
    Ok(())
}

async fn send_messages(
    db: &Store,
    r: &Rules,
    id: &str,
    messages: Vec<(&str, String)>,
) -> Result<()> {
    for (topic, msg) in messages {
        if topic == "load" {
            db.audit("alert", msg.clone()).await?;
        }
        if let Some(routes) = r.routes.get(topic) {
            for ch in routes {
                queue(db, ch, id, msg.clone()).await?;
            }
        }
    }
    Ok(())
}
async fn evaluate_node(
    db: &Store,
    r: &Rules,
    limits: &mut [Threshold; 3],
    id: &str,
    s: &Snapshot,
    current: i64,
) -> Result<Vec<(&'static str, String)>> {
    let mut messages = vec![];
    let ratio = |n: Option<u64>, tot: u64| {
        if tot > 0 {
            n.map(|v| v as f64 * 100. / tot as f64)
        } else {
            None
        }
    };
    let values = [
        s.usage.cpu,
        ratio(s.usage.ram, s.host.total),
        ratio(s.usage.disk, s.host.capacity),
    ];
    if current - s.ts < 60 {
        for i in 0..3 {
            if let Some(firing) = limits[i].evaluate(s.ts, values[i], r.thresholds[i], r.minutes) {
                let label = ["CPU", "Память", "Диск"][i];
                let msg = if firing {
                    "Порог превышен"
                } else {
                    "Нагрузка в норме"
                };
                messages.push((
                    "load",
                    format!(
                        "{} · {label} · {msg} · {:.1}%",
                        s.host.name,
                        values[i].unwrap_or_default()
                    ),
                ));
            }
        }
    }
    if r.daily
        && r.summary_routed()
        && let Some(dt) = Utc.timestamp_opt(current + 10800, 0).single()
        && dt.hour() == r.hour as u32
        && dt.minute() == r.minute as u32
    {
        let key = format!("summary:{id}");
        if db.load::<i64>(&key).await? != Some(current / 60) {
            db.save(&key, &(current / 60)).await?;
            messages.push(("summary", summary(s)))
        }
    }
    Ok(messages)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn local_tls_channels_retry_and_private_telegram_commands() -> Result<()> {
        use axum::{Json, Router, http::StatusCode, routing::post};
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("test.db"))?;
        let node = Node::new(db.clone(), d.path().into(), None);
        let fleet = crate::fleet::Fleet::new(db.clone());
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (send, mut receive) = tokio::sync::mpsc::channel::<Value>(10);
        let retry = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let srv=Router::new().route("/botfixture/getUpdates",post(|Json(data):Json<Value>|async move{
            let items=if data["offset"]==0{
                json!([{"update_id":1,"message":{"chat":{"type":"private","id":900},"from":{"id":900},"text":"/status"}},
                       {"update_id":2,"message":{"chat":{"type":"group","id":100},"from":{"id":100},"text":"/nodes"}},
                       {"update_id":3,"message":{"chat":{"type":"private","id":100},"from":{"id":100},"text":"/status"}}])
            }else{json!([])};
            Json(json!({"ok":true,"result":items}))
        })).fallback(post(move|Json(data):Json<Value>|{
            let tx=send.clone();let flag=retry.clone();
            async move{
                let first=data["source"]=="Arivo"&&flag.swap(false,std::sync::atomic::Ordering::SeqCst);
                let _=tx.send(data).await;
                if first{StatusCode::TOO_MANY_REQUESTS}else{StatusCode::OK}
            }
        }));
        let cert = rcgen::generate_simple_self_signed(vec!["notify.test".into()])?;
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
            cert.cert.pem().into_bytes(),
            cert.signing_key.serialize_pem().into_bytes(),
        )
        .await?;
        let server = tokio::spawn(
            axum_server::from_tcp_rustls(listener, tls)?.serve(srv.into_make_service()),
        );
        let base = format!("https://notify.test:{}", addr.port());
        let n = Notifications {
            test_origin: Some(base.clone()),
            ..Default::default()
        };
        let client = reqwest::Client::builder()
            .no_proxy()
            .add_root_certificate(reqwest::Certificate::from_der(cert.cert.der())?)
            .resolve("notify.test", addr)
            .timeout(Duration::from_secs(2))
            .build()?;
        assert!(n.client.set(client).is_ok());
        let tg = Channel {
            enabled: true,
            secret: "fixture".into(),
            address: "100".into(),
            ..Default::default()
        };
        let mut cfg = Config::default();
        for key in ["webhook", "discord"] {
            cfg.channels.insert(
                key.into(),
                Channel {
                    enabled: true,
                    secret: format!("{base}/{key}"),
                    ..Default::default()
                },
            );
        }
        cfg.channels.insert("telegram".into(), tg.clone());
        tokio::select! {
            r=n.telegram(&node,&tg,&fleet)=>r?,
            _=tokio::time::sleep(Duration::from_millis(450))=>()
        }
        assert_eq!(db.load::<i64>("tg-offset").await?, Some(4));
        queue(&db, "discord", "local", "one".into()).await?;
        queue(&db, "webhook", "local", "two".into()).await?;
        n.drain(&db, &cfg).await?;
        let private = receive.try_recv()?;
        assert_eq!(private["chat_id"], "100");
        assert_eq!(receive.try_recv()?["allowed_mentions"]["parse"], json!([]));
        assert_eq!(receive.try_recv()?["message"], "two");
        assert!(receive.try_recv().is_err());
        let items = n.call(&node, "deliveries", json!({})).await?;
        assert_eq!(items[0]["state"], "waiting");
        assert_eq!(items[1]["state"], "sent");
        db.run(|c| {
            c.execute("UPDATE deliveries SET due=0 WHERE state='waiting'", [])?;
            Ok(())
        })
        .await?;
        n.drain(&db, &cfg).await?;
        assert_eq!(receive.try_recv()?["message"], "two");
        assert_eq!(
            n.call(&node, "deliveries", json!({})).await?[0]["state"],
            "sent"
        );
        server.abort();
        Ok(())
    }
    #[test]
    fn threshold_uses_elapsed_time_and_hysteresis() {
        let mut t = Threshold::default();
        for v in [10, 11, 12, 16, 40, 69] {
            assert_eq!(t.evaluate(v, Some(91.), 90, 1), None)
        }
        assert_eq!(t.evaluate(70, Some(92.), 90, 1), Some(true));
        assert_eq!(t.evaluate(80, Some(97.), 90, 1), None);
        assert_eq!(t.evaluate(90, Some(89.), 90, 1), None);
        assert_eq!(t.evaluate(91, Some(87.), 90, 1), Some(false));
        assert_eq!(t.evaluate(92, Some(86.), 90, 1), None);
        assert_eq!(t.evaluate(99, Some(91.), 0, 1), None)
    }
    #[tokio::test]
    async fn pending_delivery_queue_is_bounded_and_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("db");
        let s = Store::open(&file)?;
        for _ in 0..64 {
            queue(&s, "webhook", "local", "test".into()).await?;
        }
        assert!(
            queue(&s, "webhook", "local", "overflow".into())
                .await
                .is_err()
        );
        drop(s);
        let s = Store::open(&file)?;
        let n = s
            .run(|c| {
                Ok(c.query_row("SELECT count(*) FROM deliveries", [], |r| {
                    r.get::<_, u32>(0)
                })?)
            })
            .await?;
        assert_eq!(n, 64);
        Ok(())
    }
    #[test]
    fn channel_public_view_keeps_secret_private() {
        let ch = Channel {
            enabled: true,
            secret: "https://example.org/hook/hidden".into(),
            ..Default::default()
        };
        assert!(ch.validate("webhook").is_ok());
        assert!(ch.validate("discord").is_err());
        assert!(!ch.public().to_string().contains("hidden"));
    }
}
#[cfg(test)]
#[path = "../tests/cases/notify.rs"]
mod scenarios;
