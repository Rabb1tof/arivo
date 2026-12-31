//! Read-only private Telegram menu. Delivery state and the last menu message
//! survive a restart and are scoped to one configured bot and recipient.
use super::*;
#[path = "bot_scope.rs"]
mod scope;
use scope::{Choice, Press};

// Callback data is a small allow-list of read-only views. It cannot name
// an API operation, identify another chat or carry a target URL.
const PAGES: &[(&str, &str)] = &[
    ("/start", "Меню"),
    ("/status", "Сводка"),
    ("/nodes", "Серверы"),
    ("/cpu", "CPU"),
    ("/ram", "ОЗУ"),
    ("/disk", "Диск"),
    ("/top", "Топ сервисов"),
    ("/traffic", "Трафик"),
    ("/projects", "Проекты"),
    ("/deploys", "Деплои"),
    ("/security", "Безопасность"),
    ("/alerts", "Оповещения"),
    ("/help", "Команды"),
];

fn keyboard(cmd: &str) -> Value {
    let button =
        |key: &str, label: &str| json!({"text":label,"callback_data":format!("arivo:{key}")});
    let row = |keys: &[&str]| {
        keys.iter()
            .filter_map(|k| PAGES.iter().find(|(cmd, _)| cmd == k))
            .map(|(key, label)| button(key, label))
            .collect::<Vec<_>>()
    };
    let mut rows = match cmd {
        "/start" | "/help" => vec![
            row(&["/status", "/nodes"]),
            row(&["/cpu", "/ram", "/disk"]),
            row(&["/traffic", "/top"]),
            row(&["/projects", "/deploys"]),
            row(&["/security", "/alerts"]),
        ],
        "/projects" | "/deploys" => vec![row(&["/projects", "/deploys"])],
        "/security" | "/alerts" => vec![row(&["/security", "/alerts"])],
        _ => vec![row(&["/cpu", "/ram", "/disk"]), row(&["/traffic", "/top"])],
    };
    if cmd == "/start" {
        rows.push(row(&["/help"]));
    } else {
        rows.push(vec![button("/start", "‹ Меню"), button(cmd, "↻ Обновить")]);
    }
    json!({"inline_keyboard":rows})
}

fn telegram_payload(address: &str, text: &str) -> Value {
    // Telegram offsets are UTF-16 code units, including any emoji.
    // User-controlled values stay plain text and cannot introduce markup.
    let mut entities = vec![];
    let mut offset = 0;
    for (style, before, body) in messages::lines(text) {
        let kind = match style {
            Style::Title | Style::Heading | Style::Value => Some("bold"),
            Style::Detail => Some("italic"),
            Style::Text => None,
        };
        let length = body.encode_utf16().count();
        offset += before.encode_utf16().count();
        if let Some(kind) = kind
            && length > 0
            && entities.len() < 80
        {
            entities.push(json!({"type":kind,"offset":offset,"length":length}));
        }
        offset += length + 1;
    }
    json!({"chat_id":address,"text":text,"entities":entities,"link_preview_options":{"is_disabled":true}})
}
fn retry_after(value: &Value) -> i64 {
    value["parameters"]["retry_after"]
        .as_i64()
        .unwrap_or(15)
        .clamp(1, 86400)
}

#[cfg(test)]
pub(super) async fn telegram_answer(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    cmd: &str,
) -> Result<String> {
    answer_for(node, fleet, cmd, &Choice::default()).await
}

async fn projects_for(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    server: &str,
) -> Result<Vec<Value>> {
    let value = if server == "local" {
        node.call("projects", json!({})).await?
    } else {
        fleet.call(server, "projects", &json!({})).await?
    };
    Ok(serde_json::from_value(value)?)
}

// Keep the same precedence as web/instance-state.js. A running process
// with an unconfirmed cutover is not a confirmed working publication.
fn project_summary(host: &str, deployments: &[Value]) -> String {
    let mut active = 0;
    let rows = deployments
        .iter()
        .map(|d| {
            let runtime = &d["runtime"];
            let (mark, state) = if !field(runtime, "recovery").is_empty()
                || runtime["publication_pending"] == true
            {
                ("🟠", "Нужна сверка состояния")
            } else if runtime["unknown"] == true || !runtime["running"].is_boolean() {
                ("❔", "Нет свежих данных")
            } else if runtime["running"] == true {
                active += 1;
                ("🟢", "Работает")
            } else {
                ("⚪", "Остановлен")
            };
            let version = field(d, "version");
            let id = field(d, "id");
            if version.is_empty() {
                format!("{mark} {id}\n{state}")
            } else {
                format!("{mark} {id}\n{state} · {version}")
            }
        })
        .collect();
    list(
        &format!(
            "📦 Инстансы · {host}\nРаботают {active} из {}",
            deployments.len()
        ),
        rows,
    )
}

async fn answer_for(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    cmd: &str,
    choice: &Choice,
) -> Result<String> {
    if cmd == "/nodes" {
        return choice.overview(node, fleet).await;
    }
    let server = choice.server.as_str();
    let local = server == "local";
    let s = if local || cmd == "/help" {
        node.metrics.latest.borrow().clone()
    } else {
        let Some((_, name, snap)) = fleet
            .snapshots()
            .await?
            .into_iter()
            .find(|(id, _, _)| id == server)
        else {
            return Ok("Сервер отключён\n\nВыберите другой сервер в /nodes.".into());
        };
        let Some(mut snap) = snap.filter(|v| v.ts > 0 && now().saturating_sub(v.ts) < 60) else {
            return Ok(format!(
                "Нет связи · {name}\n\nПовторите запрос или выберите другой сервер в /nodes."
            ));
        };
        Arc::make_mut(&mut snap).host.name = name;
        snap
    };
    let host = &s.host.name;
    let answer = match cmd {
        "/start" => format!("Arivo · {host}\n\nВыберите раздел ниже."),
        "/status" => summary(&s),
        "/cpu" => {
            let load = s.load.map(|v| format!("{v:.2}").replace('.', ","));
            format!(
                "{}\n\nЗагрузка  {}\nЯдер  {}\nОжидание ввода-вывода  {}\nSteal  {}\n\n\
                 Средняя нагрузка\n1 мин  {}\n5 мин  {}\n15 мин  {}",
                header(&s, "🟢 Процессор · CPU"),
                percent(s.usage.cpu),
                s.host.cores,
                percent(s.iowait),
                percent(s.steal),
                load[0],
                load[1],
                load[2]
            )
        }
        "/ram" => {
            let free = s
                .usage
                .ram
                .map_or("—".into(), |v| size(s.host.total.saturating_sub(v)));
            let swap = if s.swap_total > 0 {
                format!(
                    "Подкачка · {}\nЗанято  {}\nВсего  {}",
                    fraction(Some(s.swap), s.swap_total),
                    size(s.swap),
                    size(s.swap_total)
                )
            } else {
                "Подкачка выключена".to_owned()
            };
            format!(
                "{}\n\nОЗУ · {}\nЗанято  {}\nДоступно  {free}\nВсего  {}\n\n{swap}",
                header(&s, "🟣 Память"),
                fraction(s.usage.ram, s.host.total),
                s.usage.ram.map_or("—".into(), size),
                size(s.host.total)
            )
        }
        "/disk" if s.host.capacity == 0 => format!(
            "{}\n\nНет данных корневого раздела сервера. Проверьте соединение с исполнителем.",
            header(&s, "💾 Системный диск")
        ),
        "/disk" => format!(
            "{}\n\nЗаполнено  {}\nЗанято  {}\nСвободно  {}\nВсего  {}\n\nСвободных inode  {}",
            header(&s, "💾 Системный диск"),
            fraction(s.usage.disk, s.host.capacity),
            s.usage.disk.map_or("—".into(), size),
            size(s.free),
            size(s.host.capacity),
            s.inodes_free
        ),
        "/projects" => {
            let deployments = projects_for(node, fleet, server).await?;
            project_summary(host, &deployments)
        }
        "/top" => {
            let mut rows = s
                .services
                .iter()
                .filter_map(|(id, u)| u.ram.map(|ram| (id, ram)))
                .collect::<Vec<_>>();
            rows.sort_by_key(|(_, ram)| std::cmp::Reverse(*ram));
            let deployments = projects_for(node, fleet, server).await?;
            let top = rows
                .into_iter()
                .take(5)
                .enumerate()
                .map(|(index, (id, ram))| {
                    let fallback = id.split_once(':').map_or(id.as_str(), |(_, name)| name);
                    let name = deployments
                        .iter()
                        .find(|d| {
                            d["runtime"]["targets"].as_array().is_some_and(|targets| {
                                targets.iter().any(|t| t.as_str() == Some(id))
                            })
                        })
                        .map(|d| field(d, "id").to_owned())
                        .unwrap_or_else(|| fallback.to_owned());
                    format!("{}. {name}\n{}", index + 1, size(ram))
                });
            list(&header(&s, "📊 Топ сервисов по ОЗУ"), top.collect())
        }
        "/traffic" => {
            let report = if local {
                node.metrics.traffic(s.host.interface.clone(), 30).await?
            } else {
                fleet
                    .call(
                        server,
                        "traffic",
                        &json!({"days":30,"iface":s.host.interface}),
                    )
                    .await?
            };
            let total = |key: &str| {
                report["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v[key].as_u64())
                    .fold(0u64, u64::saturating_add)
            };
            let (rx, tx) = (total("rx"), total("tx"));
            let speed = |bytes: Option<u64>| {
                bytes.map_or_else(
                    || "—".into(),
                    |v| format!("{:.2} Мбит/с", v as f64 / 125000.).replace('.', ","),
                )
            };
            format!(
                "{}\n\nСейчас · {}\n↓ Входящий  {}\n↑ Исходящий  {}\n\n\
                 За 30 дней\n↓ Получено  {}\n↑ Отправлено  {}\nВсего  {}",
                header(&s, "↕ Сетевой трафик"),
                s.host.interface,
                speed(s.usage.rx),
                speed(s.usage.tx),
                size(rx),
                size(tx),
                size(rx.saturating_add(tx))
            )
        }
        "/alerts" | "/security" | "/deploys" => {
            let (title, kinds): (_, &[_]) = match cmd {
                "/alerts" => ("🔔 Оповещения и ошибки", &["alert", "error"]),
                "/security" => ("🔐 Безопасность", &["security", "error"]),
                _ => ("📦 Развёртывания", &["deploy", "project"]),
            };
            let mut events = vec![];
            if local {
                for kind in kinds {
                    events.extend(node.db.events(Some((*kind).into()), 8).await?);
                }
            } else {
                let all = fleet.call(server, "events", &json!({})).await?;
                events.extend(
                    all.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|e| kinds.contains(&field(e, "kind")))
                        .take(8)
                        .cloned(),
                );
            }
            events.sort_by_key(|e| std::cmp::Reverse(e["id"].as_i64()));
            list(
                &format!("{title}\n{host}"),
                events.iter().take(8).map(event_line).collect(),
            )
        }
        _ => concat!(
            "Arivo · Команды\n\n",
            "Серверы и проекты\n/status — сводка сервера\n/nodes — все серверы\n",
            "/projects — инстансы\n/deploys — развёртывания\n\n",
            "Ресурсы\n/cpu — процессор\n/ram — память и подкачка\n",
            "/disk — место на диске\n/top — топ по памяти\n/traffic — трафик за 30 дней\n\n",
            "События\n/alerts — оповещения и ошибки\n/security — входы и действия\n\n",
            "/start — открыть новое меню\n/nodes — выбрать сервер для команд"
        )
        .into(),
    };
    Ok(answer)
}

// An incoming /command is disposable only if it is the entire message.
// The private sender and chat are checked by input() before this is called.
fn command_message(update: &Value, cmd: &str) -> Option<i64> {
    let m = &update["message"];
    let text = field(m, "text").trim();
    if update.get("callback_query").is_some()
        || m.get("forward_origin").is_some()
        || m.get("reply_to_message").is_some()
        || m["from"]["is_bot"] == true
    {
        return None;
    }
    let plain = text == cmd
        || text.split_once('@').is_some_and(|(name, bot)| {
            name == cmd
                && !bot.is_empty()
                && bot.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        });
    plain
        .then(|| m["message_id"].as_i64())
        .flatten()
        .filter(|id| *id > 0)
}

fn photo_request(
    client: &reqwest::Client,
    url: String,
    payload: &Value,
    png: &[u8],
) -> reqwest::RequestBuilder {
    let mut fields = vec![("chat_id", field(payload, "chat_id").to_owned())];
    if let Some(keys) = payload.get("reply_markup") {
        fields.push(("reply_markup", keys.to_string()));
    }
    if let Some(id) = payload["message_id"].as_i64() {
        fields.push(("message_id", id.to_string()));
        fields.push((
            "media",
            json!({"type":"photo","media":"attach://photo","caption":payload["text"],
            "caption_entities":payload["entities"]})
            .to_string(),
        ));
    } else {
        fields.push(("caption", field(payload, "text").to_owned()));
        fields.push(("caption_entities", payload["entities"].to_string()));
    }
    media::upload(client, &url, &fields, "photo", png)
}

// A transport acknowledgement is final. Save its metadata in the delivery
// transaction, outside the deadline that guards the network request.
pub(super) struct Menu {
    channel: Channel,
    update: Option<(i64, Option<Value>)>,
    replace: Option<i64>,
    incoming: Option<i64>,
}

pub(super) struct Cleanup {
    replace: Option<i64>,
    incoming: Option<i64>,
}

impl Menu {
    pub(super) fn record(&self, db: &rusqlite::Connection) -> Result<Option<Cleanup>> {
        let current = crate::store::get::<Config>(db, "channels")?.unwrap_or_default();
        let Some(live) = current.channels.get("telegram").filter(|live| {
            live.enabled
                && live.address == self.channel.address
                && live.secret == self.channel.secret
        }) else {
            return Ok(None);
        };
        if let Some((mid, photo)) = &self.update {
            crate::store::put(db, "tg-menu", mid)?;
            if let Some(fields) = photo {
                crate::store::put(db, "tg-photo", fields)?;
            } else {
                db.execute("DELETE FROM kv WHERE k='tg-photo'", [])?;
            }
        }
        Ok(Some(Cleanup {
            replace: self.replace,
            incoming: self
                .incoming
                .filter(|_| live.delete_commands.unwrap_or(true)),
        }))
    }

    pub(super) async fn cleanup(&self, notify: &Notifications, cleanup: Cleanup) {
        notify
            .delete_telegram(&self.channel, cleanup.replace, cleanup.incoming)
            .await;
    }
}

impl Notifications {
    fn telegram_url(&self, secret: &str, method: &str) -> String {
        #[cfg(test)]
        if let Some(base) = &self.test_origin {
            return format!("{base}/bot{secret}/{method}");
        }
        format!("https://api.telegram.org/bot{secret}/{method}")
    }

    async fn input(&self, db: &Store, ch: &Channel, update: &Value) -> Result<Option<Press>> {
        let callback = &update["callback_query"];
        let clicked = callback.is_object();
        let m = if clicked {
            &callback["message"]
        } else {
            &update["message"]
        };
        let sender = if clicked {
            &callback["from"]
        } else {
            &m["from"]
        };
        let Some(chat_id) = m["chat"]["id"].as_u64() else {
            return Ok(None);
        };
        if m["chat"]["type"] != "private"
            || Some(chat_id) != ch.address.parse().ok()
            || sender["id"].as_u64() != Some(chat_id)
        {
            return Ok(None);
        }
        if !clicked {
            let cmd = field(m, "text")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .split('@')
                .next()
                .unwrap_or("");
            return Ok(cmd
                .starts_with('/')
                .then(|| Press::Open(scope::known(cmd).unwrap_or("/help"))));
        }
        let id = field(callback, "id");
        if id.is_empty() || id.len() > 128 {
            return Ok(None);
        }
        let menu = db.load::<i64>("tg-menu").await?;
        let valid = menu.is_some() && menu == m["message_id"].as_i64();
        let command = scope::parse(field(callback, "data")).filter(|_| valid);
        let mut ack = json!({"callback_query_id":id});
        if command.is_none() {
            ack["text"] = json!("Откройте актуальное меню командой /start");
        }
        // End the Telegram spinner promptly, even if a report takes time.
        // An expired callback must not cause repeated processing of the update.
        let _ = self
            .client()
            .await?
            .post(self.telegram_url(&ch.secret, "answerCallbackQuery"))
            .timeout(Duration::from_secs(2))
            .json(&ack)
            .send()
            .await;
        Ok(command)
    }

    // The reply has already succeeded. Best-effort cleanup cannot change
    // its delivery state or cause a second reply on a Telegram error.
    async fn delete_telegram(&self, ch: &Channel, previous: Option<i64>, command: Option<i64>) {
        static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let (op, body) = match (previous, command) {
            (Some(old), Some(cmd)) if old != cmd => (
                "deleteMessages",
                json!({"chat_id":ch.address,"message_ids":[old,cmd]}),
            ),
            (Some(id), _) | (_, Some(id)) => (
                "deleteMessage",
                json!({"chat_id":ch.address,"message_id":id}),
            ),
            _ => return,
        };
        let Ok(client) = self.client().await else {
            return;
        };
        let req = client
            .post(self.telegram_url(&ch.secret, op))
            .timeout(Duration::from_secs(3))
            .json(&body);
        let fallback = command.filter(|_| op == "deleteMessages").map(|id| {
            client
                .post(self.telegram_url(&ch.secret, "deleteMessage"))
                .timeout(Duration::from_secs(3))
                .json(&json!({"chat_id":ch.address,"message_id":id}))
        });
        if let Ok(permit) = LIMIT.try_acquire() {
            tokio::spawn(async move {
                let _permit = permit;
                // An older menu may no longer be deletable. The new incoming
                // command can still be cleaned up on its own.
                if let Ok(result) = req.send().await
                    && result.status() == reqwest::StatusCode::BAD_REQUEST
                    && let Some(single) = fallback
                {
                    let _ = single.send().await;
                }
            });
        }
    }

    pub(super) async fn deliver_telegram(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        id: i64,
        ch: &Channel,
        message: &str,
    ) -> Result<Delivery> {
        let db = &node.db;
        let (cmd, clean, summary, menu, last_photo, fresh, view) = db
            .run(move |c| {
                use crate::store::get;
                let cmd = get::<String>(c, &format!("tg-reply:{id}"))?;
                let clean = get::<i64>(c, &format!("tg-clean:{id}"))?;
                let summary = get::<String>(c, &format!("tg-summary:{id}"))?;
                let menu = get::<i64>(c, "tg-menu")?;
                let photo = get::<Value>(c, "tg-photo")?.unwrap_or(Value::Null);
                let fresh = cmd.as_deref() == Some("/start")
                    && get::<bool>(c, &format!("tg-fresh:{id}"))? == Some(true);
                let view = get::<Choice>(c, &format!("tg-view:{id}"))?.unwrap_or_default();
                Ok((cmd, clean, summary, menu, photo, fresh, view))
            })
            .await?;
        let mut payload = telegram_payload(&ch.address, message);
        if let Some(command) = &cmd {
            payload["reply_markup"] = view.keyboard(node, fleet, command, ch).await?;
        }
        let mut edit = cmd.as_ref().and(menu);
        let was_photo = edit.is_some() && last_photo[0].as_i64() == edit;
        let page = cmd.as_deref().unwrap_or("/status");
        let selected = summary.as_deref().unwrap_or(&view.server);
        let hours = view.hours(ch);
        let wants_photo = ch.charts
            && !message.starts_with("Нет связи · ")
            && !message.starts_with("Сервер отключён")
            && !message.starts_with("Arivo · Не удалось")
            && (summary.is_some()
                || matches!(
                    cmd.as_deref(),
                    Some("/start" | "/status" | "/cpu" | "/ram" | "/disk" | "/traffic")
                ));
        let minute = now() / 60;
        // Never reuse another view's image. v0.1.6 had only /status and
        // persisted just the id and minute, so refresh it on first use.
        let mut reuse = !fresh
            && wants_photo
            && was_photo
            && last_photo[1] == minute
            && last_photo[2] == page
            && last_photo[3] == selected
            && last_photo[4] == hours;
        let mut picture = if wants_photo && !reuse {
            media::picture(node, fleet, selected, page, hours).await
        } else {
            None
        };
        // Editing can succeed after a user clears their own chat history.
        // A typed /start must recreate a visible menu. Inline "Menu" stays in place.
        let mut replace = if fresh { edit.take() } else { None };
        let client = self.client().await?;
        let mut update = None;
        loop {
            // Telegram can add media to a text menu, but not remove it. Only
            // retire the bot's previous chart after a new text menu succeeds.
            if was_photo && edit.is_some() && picture.is_none() && !reuse {
                replace = edit.take();
            }
            if let Some(mid) = edit {
                payload["message_id"] = json!(mid);
            } else {
                payload.as_object_mut().unwrap().remove("message_id");
            }
            let url = |method| self.telegram_url(&ch.secret, method);
            let request = if let Some(png) = &picture {
                let method = if edit.is_some() {
                    "editMessageMedia"
                } else {
                    "sendPhoto"
                };
                photo_request(client, url(method), &payload, png)
            } else if reuse {
                client.post(url("editMessageCaption")).json(&json!({
                    "chat_id":ch.address,"message_id":edit,"caption":message,
                    "caption_entities":payload["entities"],"reply_markup":payload["reply_markup"]
                }))
            } else {
                client
                    .post(url(if edit.is_some() {
                        "editMessageText"
                    } else {
                        "sendMessage"
                    }))
                    .json(&payload)
            };
            let res = request.send().await?;
            let status = res.status();
            let response = response_body(res).await?;
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Ok(Delivery::RetryAfter(retry_after(&response)));
            }
            if status == reqwest::StatusCode::BAD_REQUEST {
                let reason = field(&response, "description").to_ascii_lowercase();
                if edit.is_some() && reason.contains("message is not modified") {
                    break;
                }
                if edit.is_some()
                    && (reason.contains("message to edit not found")
                        || reason.contains("message can't be edited")
                        || reason.contains("message can not be edited"))
                {
                    edit = None;
                    reuse = false;
                    continue;
                }
                if picture.take().is_some() || reuse {
                    // An unsupported photo must not suppress a text report.
                    reuse = false;
                    continue;
                }
            }
            ensure!(
                status.is_success() && response["ok"] == true,
                crate::language::Msg("server.delivery.telegram_failed")
            );
            // A standalone notification may be scheduled by Telegram (id 0).
            // A menu needs an immediately usable id before it can replace the old one.
            let mid = edit
                .or_else(|| response["result"]["message_id"].as_i64())
                .filter(|v| *v > 0 || (*v == 0 && cmd.is_none()))
                .ok_or(crate::language::Msg("server.delivery.telegram_id"))?;
            if cmd.is_some() && (edit.is_none() || picture.is_some()) {
                if edit.is_none() {
                    ensure!(
                        Some(mid) != replace && Some(mid) != clean,
                        crate::language::Msg("server.delivery.telegram_ack")
                    );
                }
                let photo = picture
                    .is_some()
                    .then(|| json!([mid, minute, page, selected, hours]));
                update = Some((mid, photo));
            }
            break;
        }
        let incoming = clean.filter(|&mid| {
            ch.delete_commands.unwrap_or(true) && cmd.is_some() && Some(mid) != menu
        });
        if cmd.is_none() {
            return Ok(Delivery::Sent);
        }
        Ok(Delivery::Menu(Arc::new(Menu {
            channel: ch.clone(),
            update,
            replace,
            incoming,
        })))
    }

    pub(super) async fn telegram(
        &self,
        node: &Node,
        ch: &Channel,
        fleet: &crate::fleet::Fleet,
    ) -> Result<()> {
        let mut offset = node.db.load::<i64>("tg-offset").await?.unwrap_or(0);
        loop {
            let res = self
                .client()
                .await?
                .post(self.telegram_url(&ch.secret, "getUpdates"))
                .json(
                    &json!({"offset":offset,"timeout":25,"limit":8,"allowed_updates":["message","callback_query"]}),
                )
                .send()
                .await?;
            if res.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let seconds = retry_after(&response_body(res).await?);
                tokio::time::sleep(Duration::from_secs(seconds as u64)).await;
                continue;
            }
            let response = response_body(res.error_for_status()?).await?;
            let updates = response["result"]
                .as_array()
                .ok_or(crate::language::Msg("server.delivery.telegram_response"))?;
            let previous = offset;
            let mut saved = offset;
            for update in updates {
                let Some(next) = update["update_id"]
                    .as_i64()
                    .and_then(|v| v.checked_add(1))
                    .filter(|v| *v > offset)
                else {
                    continue;
                };
                offset = next;
                let Some(press) = self.input(&node.db, ch, update).await? else {
                    continue;
                };
                let mut choice = node
                    .db
                    .load::<Choice>("tg-choice")
                    .await?
                    .unwrap_or_default();
                let cmd = choice.select(press);
                let fresh = cmd == "/start"
                    && update["message"].is_object()
                    && update.get("callback_query").is_none();
                let clean = if ch.delete_commands.unwrap_or(true) {
                    command_message(update, cmd)
                } else {
                    None
                };
                let answer = tokio::time::timeout(
                    Duration::from_secs(5),
                    answer_for(node, fleet, cmd, &choice),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_else(|| {
                    "Arivo · Не удалось получить данные\nПовторите команду через несколько секунд."
                        .into()
                });
                // Commit the reply and the polling cursor together. A restart
                // between two updates must not replay the first command.
                let channel = ch.clone();
                node.db
                    .run(move |c| {
                        let tx = c.transaction()?;
                        let cfg = crate::store::get::<Config>(&tx, "channels")?
                            .ok_or(crate::language::Msg("server.delivery.channel_off"))?;
                        ensure!(
                            cfg.channels.get("telegram").is_some_and(|v| v.enabled
                                && v.address == channel.address
                                && v.secret == channel.secret),
                            crate::language::Msg("server.delivery.telegram_settings")
                        );
                        // Do not play back superseded menu pages after an outage.
                        tx.execute("UPDATE deliveries SET state='cancelled' WHERE channel='telegram' AND state IN ('waiting','failed') AND (tries>0 OR due>0) AND EXISTS(SELECT 1 FROM kv WHERE k='tg-reply:'||deliveries.id)",[])?;
                        enqueue(&tx, "telegram", &choice.server, &answer, true)?;
                        let id=tx.last_insert_rowid();
                        crate::store::put(&tx,&format!("tg-reply:{id}"),&cmd)?;
                        crate::store::put(&tx,"tg-choice",&choice)?;
                        crate::store::put(&tx,&format!("tg-view:{id}"),&choice)?;
                        if fresh {crate::store::put(&tx,&format!("tg-fresh:{id}"),&true)?;}
                        if let Some(mid)=clean {crate::store::put(&tx,&format!("tg-clean:{id}"),&mid)?;}
                        crate::store::put(&tx, "tg-offset", &next)?;
                        tx.commit()?;
                        Ok(())
                    })
                    .await?;
                self.signal("telegram");
                saved = offset;
            }
            if saved != offset {
                // Ignored messages (other senders or groups) also advance the
                // cursor, but only for the same bot.
                let channel = ch.clone();
                node.db
                    .run(move |c| {
                        if crate::store::get::<Config>(c, "channels")?
                            .and_then(|cfg| cfg.channels.get("telegram").cloned())
                            .is_some_and(|v| v.secret == channel.secret)
                        {
                            crate::store::put(c, "tg-offset", &offset)?;
                        }
                        Ok(())
                    })
                    .await?;
            } else {
                if previous != offset {
                    continue;
                }
                // Avoid a tight loop if a gateway returns empty batches immediately.
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/cases/telegram.rs"]
mod scenarios;
