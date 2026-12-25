//! Read-only private Telegram menu. Delivery state and the last menu message
//! survive a restart and are scoped to one configured bot and recipient.
use super::*;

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
    // Use entities, never interpret server names, log text or links as markup.
    let first = text.lines().next().unwrap_or("");
    let mut entities = vec![];
    if !first.is_empty() {
        entities.push(json!({"type":"bold","offset":0,"length":first.encode_utf16().count()}));
    }
    json!({"chat_id":address,"text":text,"entities":entities,"link_preview_options":{"is_disabled":true}})
}

async fn telegram_response(mut res: reqwest::Response) -> Result<Value> {
    let mut buf = Vec::new();
    while let Some(part) = res.chunk().await? {
        ensure!(
            buf.len() + part.len() <= 128 * 1024,
            "Слишком большой ответ Telegram"
        );
        buf.extend_from_slice(&part);
    }
    Ok(serde_json::from_slice(&buf)?)
}

fn retry_after(value: &Value) -> i64 {
    value["parameters"]["retry_after"]
        .as_i64()
        .unwrap_or(15)
        .clamp(1, 86400)
}

pub(super) async fn telegram_answer(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    cmd: &str,
) -> Result<String> {
    let s = node.metrics.latest.borrow().clone();
    let host = &s.host.name;
    let list = |title: &str, rows: Vec<String>| {
        let body = if rows.is_empty() {
            "Пока нет данных".into()
        } else {
            rows.join("\n")
        };
        format!("{title}\n{body}")
    };
    let answer = match cmd {
        "/start" => format!("Arivo · {host}\nВыберите раздел. Показатели обновляются в этом сообщении."),
        "/status" => summary(&s),
        "/cpu" => {
            let percent=|v:Option<f64>| v.map_or("—".to_string(),|x|format!("{x:.1}%"));
            format!("⚙ CPU · {host}\nЗагрузка  {} · {} vCPU\nСредняя нагрузка за 1 / 5 / 15 мин\n{:.2}  /  {:.2}  /  {:.2}\nОжидание ввода-вывода  {}\nSteal  {}",
                percent(s.usage.cpu), s.host.cores, s.load[0], s.load[1],s.load[2],percent(s.iowait),percent(s.steal))
        },
        "/ram" => format!("📊 ОЗУ · {host}\nЗанято  {}\nДоступно  {}\nПодкачка  {}",used(s.usage.ram,s.host.total),
            s.usage.ram.map_or("—".into(),|ram|size(s.host.total.saturating_sub(ram))),
            if s.swap_total>0 {used(Some(s.swap),s.swap_total)} else {"выключена".into()}),
        "/disk" => format!("💾 Системный диск · {host}\nЗанято  {}\nСвободно  {}\nСвободных inode  {}",used(s.usage.disk,s.host.capacity),size(s.free),s.inodes_free),
        "/projects" => list("📦 Инстансы",node.deployments().await?.iter()
            .map(|d|format!("{} {} · {}",if d.runtime.running {"🟢"} else {"⚪"},d.config.id(),if d.runtime.running {"работает"}else{"остановлен"})).collect()),
        "/nodes" => {
            let mut lines = vec![summary(&s)];
            for (_, name, snap) in fleet.snapshots().await? {
                lines.push(snap.map_or_else(|| format!("{name} · нет связи"), |v| summary(&v)));
            }
            lines.join("\n\n")
        }
        "/top" => {
            let mut rows = s.services.iter().filter_map(|(id,u)|u.ram.map(|ram|(id,ram))).collect::<Vec<_>>();
            rows.sort_by_key(|(_,ram)|std::cmp::Reverse(*ram));
            let deployments=node.deployments().await?;
            list("📈 По использованию ОЗУ · топ 5",rows.into_iter().take(5).enumerate().map(|(index,(id,ram))|{
                let name = deployments.iter().find(|d|d.runtime.targets.contains(id))
                    .map(|d|d.config.id()).unwrap_or_else(||id.split_once(':').map_or(id.as_str(),|(_,name)|name).into());
                format!("{}. {name} · {}",index+1,size(ram))
            }).collect())
        }
        "/traffic" => {
            let report = node.metrics.traffic(s.host.interface.clone(), 30).await?;
            let total=|key:&str|report["data"].as_array().into_iter().flatten().filter_map(|v|v[key].as_u64()).fold(0u64,u64::saturating_add);
            let (rx,tx)=(total("rx"),total("tx"));
            format!("↕ Трафик за 30 дней · {}\n↓ Получено  {}\n↑ Отправлено  {}\nВсего  {}", s.host.interface, size(rx),size(tx),size(rx.saturating_add(tx)))
        }
        "/alerts" | "/security" | "/deploys" => {
            let (title, kinds):(_, &[_]) = match cmd {
                "/alerts" => ("🔔 Оповещения и ошибки", &["alert","error"]),
                "/security" => ("🔐 Безопасность",&["security","error"]),
                _ => ("📦 Последние развёртывания",&["deploy","project"]),
            };
            let mut events=vec![];
            for kind in kinds {events.extend(node.db.events(Some((*kind).into()),8).await?);}
            events.sort_by_key(|e|std::cmp::Reverse(e["id"].as_i64()));
            list(title, events.iter().take(8).map(event_line).collect())
        }
        _ => "Arivo · Команды\n\n🖥 Серверы и проекты\n/status — сводка сервера\n/nodes — все серверы\n/projects — инстансы\n/deploys — последние развёртывания\n\n📊 Ресурсы\n/cpu — загрузка процессора\n/ram — память и подкачка\n/disk — место на диске\n/top — топ сервисов по ОЗУ\n/traffic — трафик за 30 дней\n\n🔔 События\n/alerts — оповещения и ошибки\n/security — входы и действия".into(),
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

async fn chart(node: &Node, fleet: &crate::fleet::Fleet, server: &str) -> Result<Vec<u8>> {
    let (total, points) = if server == "local" {
        let total = node.metrics.latest.borrow().host.total;
        (total, node.metrics.history("host", 86400).await?)
    } else {
        let total = fleet
            .snapshots()
            .await?
            .into_iter()
            .find(|(id, _, _)| id == server)
            .and_then(|(_, _, s)| s)
            .context("Нет данных агента")?
            .host
            .total;
        let points = fleet
            .call(server, "history", &json!({"series":"host","range":86400}))
            .await?;
        (total, serde_json::from_value(points)?)
    };
    tokio::task::spawn_blocking(move || crate::chart::render(&points, total, now())).await?
}

// Fixed field names. Caption and keyboard are encoded as Bot API form values.
// The boundary is random, never derived from a command, address or caption.
fn photo_request(
    client: &reqwest::Client,
    url: String,
    payload: &Value,
    png: &[u8],
) -> reqwest::RequestBuilder {
    let boundary = format!("arivo-{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::with_capacity(png.len() + 4096);
    let mut part = |name: &str, value: &str| {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    };
    part("chat_id", field(payload, "chat_id"));
    if let Some(keys) = payload.get("reply_markup") {
        part("reply_markup", &keys.to_string());
    }
    if let Some(id) = payload["message_id"].as_i64() {
        part("message_id", &id.to_string());
        part(
            "media",
            &json!({"type":"photo","media":"attach://photo","caption":payload["text"],
            "caption_entities":payload["entities"]})
            .to_string(),
        );
    } else {
        part("caption", field(payload, "text"));
        part("caption_entities", &payload["entities"].to_string());
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"arivo.png\"\r\nContent-Type: image/png\r\n\r\n").as_bytes());
    body.extend_from_slice(png);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    client
        .post(url)
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
}

impl Notifications {
    fn telegram_url(&self, secret: &str, method: &str) -> String {
        #[cfg(test)]
        if let Some(base) = &self.test_origin {
            return format!("{base}/bot{secret}/{method}");
        }
        format!("https://api.telegram.org/bot{secret}/{method}")
    }

    async fn input(
        &self,
        db: &Store,
        ch: &Channel,
        update: &Value,
    ) -> Result<Option<&'static str>> {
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
        let page = |value: &str| PAGES.iter().find(|(cmd, _)| *cmd == value).map(|p| p.0);
        if !clicked {
            let cmd = field(m, "text")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .split('@')
                .next()
                .unwrap_or("");
            return Ok(cmd.starts_with('/').then(|| page(cmd).unwrap_or("/help")));
        }
        let id = field(callback, "id");
        if id.is_empty() || id.len() > 128 {
            return Ok(None);
        }
        let menu = db.load::<i64>("tg-menu").await?;
        let valid = menu.is_some() && menu == m["message_id"].as_i64();
        let command = field(callback, "data")
            .strip_prefix("arivo:")
            .and_then(page)
            .filter(|_| valid);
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
    async fn delete_telegram(&self, ch: &Channel, id: i64) {
        static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
        let Ok(client) = self.client().await else {
            return;
        };
        let req = client
            .post(self.telegram_url(&ch.secret, "deleteMessage"))
            .timeout(Duration::from_secs(3))
            .json(&json!({"chat_id":ch.address,"message_id":id}));
        if let Ok(permit) = LIMIT.acquire().await {
            tokio::spawn(async move {
                let _permit = permit;
                let _ = req.send().await;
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
    ) -> Result<Option<i64>> {
        let db = &node.db;
        let (cmd, clean, summary, menu, last_photo) = db
            .run(move |c| {
                use crate::store::get;
                let cmd = get::<String>(c, &format!("tg-reply:{id}"))?;
                let clean = get::<i64>(c, &format!("tg-clean:{id}"))?;
                let summary = get::<String>(c, &format!("tg-summary:{id}"))?;
                let menu = get::<i64>(c, "tg-menu")?;
                let photo = get::<(i64, i64)>(c, "tg-photo")?;
                Ok((cmd, clean, summary, menu, photo))
            })
            .await?;
        let mut payload = telegram_payload(&ch.address, message);
        if let Some(command) = &cmd {
            payload["reply_markup"] = keyboard(command);
        }
        let mut edit = cmd.as_ref().and(menu);
        let was_photo = last_photo.is_some_and(|(mid, _)| Some(mid) == edit);
        let wants_photo = ch.charts && (cmd.as_deref() == Some("/status") || summary.is_some());
        // Refresh the caption between minute samples without re-uploading a file.
        let minute = now() / 60;
        let mut reuse =
            wants_photo && was_photo && last_photo.is_some_and(|(_, time)| time == minute);
        let mut picture = if wants_photo && !reuse {
            tokio::time::timeout(
                Duration::from_secs(2),
                chart(node, fleet, summary.as_deref().unwrap_or("local")),
            )
            .await
            .ok()
            .and_then(Result::ok)
        } else {
            None
        };
        let mut replace = None;
        let client = self.client().await?;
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
            let response = telegram_response(res).await?;
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Ok(Some(retry_after(&response)));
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
                "Telegram не принял сообщение"
            );
            if cmd.is_some() && (edit.is_none() || picture.is_some()) {
                let mid = edit
                    .or_else(|| response["result"]["message_id"].as_i64())
                    .filter(|v| *v > 0)
                    .context("Telegram не вернул номер сообщения")?;
                let channel = ch.clone();
                let photo = picture.is_some();
                db.run(move |c| {
                    let tx = c.transaction()?;
                    if crate::store::get::<Config>(&tx, "channels")?.is_some_and(|cfg| {
                        cfg.channels.get("telegram").is_some_and(|current| {
                            current.address == channel.address && current.secret == channel.secret
                        })
                    }) {
                        crate::store::put(&tx, "tg-menu", &mid)?;
                        if photo {
                            crate::store::put(&tx, "tg-photo", &(mid, minute))?;
                        } else {
                            tx.execute("DELETE FROM kv WHERE k='tg-photo'", [])?;
                        }
                    }
                    tx.commit()?;
                    Ok(())
                })
                .await?;
            }
            break;
        }
        if let Some(mid) = replace {
            self.delete_telegram(ch, mid).await;
        }
        if let Some(mid) = clean
            && ch.delete_commands.unwrap_or(true)
            && cmd.is_some()
            && Some(mid) != menu
        {
            self.delete_telegram(ch, mid).await;
        }
        Ok(None)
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
                let seconds = retry_after(&telegram_response(res).await?);
                tokio::time::sleep(Duration::from_secs(seconds as u64)).await;
                continue;
            }
            let response = telegram_response(res.error_for_status()?).await?;
            let updates = response["result"]
                .as_array()
                .context("Неверный ответ Telegram")?;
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
                let Some(cmd) = self.input(&node.db, ch, update).await? else {
                    continue;
                };
                let clean = if ch.delete_commands.unwrap_or(true) {
                    command_message(update, cmd)
                } else {
                    None
                };
                let answer=telegram_answer(node,fleet,cmd).await.unwrap_or_else(|_|"Arivo · Не удалось получить данные\nПовторите команду через несколько секунд.".into());
                // Commit the reply and the polling cursor together. A restart
                // between two updates must not replay the first command.
                let channel = ch.clone();
                node.db
                    .run(move |c| {
                        let tx = c.transaction()?;
                        let cfg = crate::store::get::<Config>(&tx, "channels")?
                            .context("Канал отключён")?;
                        ensure!(
                            cfg.channels.get("telegram").is_some_and(|v| v.enabled
                                && v.address == channel.address
                                && v.secret == channel.secret),
                            "Настройки Telegram изменились"
                        );
                        // Do not play back superseded menu pages after an outage.
                        tx.execute("UPDATE deliveries SET state='cancelled' WHERE channel='telegram' AND state IN ('waiting','failed') AND (tries>0 OR due>0) AND EXISTS(SELECT 1 FROM kv WHERE k='tg-reply:'||deliveries.id)",[])?;
                        enqueue(&tx, "telegram", "local", &answer, true)?;
                        let id=tx.last_insert_rowid();
                        crate::store::put(&tx,&format!("tg-reply:{id}"),&cmd)?;
                        if let Some(mid)=clean {crate::store::put(&tx,&format!("tg-clean:{id}"),&mid)?;}
                        crate::store::put(&tx, "tg-offset", &next)?;
                        tx.commit()?;
                        Ok(())
                    })
                    .await?;
                self.telegram_ready.notify_one();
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
