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

    pub(super) async fn deliver_telegram(
        &self,
        db: &Store,
        id: i64,
        ch: &Channel,
        message: &str,
    ) -> Result<Option<i64>> {
        let cmd = db.load::<String>(&format!("tg-reply:{id}")).await?;
        let mut payload = telegram_payload(&ch.address, message);
        let mut edit = None;
        if let Some(command) = &cmd {
            payload["reply_markup"] = keyboard(command);
            edit = db.load::<i64>("tg-menu").await?;
        }
        // Only a missing or uneditable menu allows creating a replacement.
        // Network errors and rate limits must not turn every tap into a new message.
        loop {
            let method = if let Some(menu) = edit {
                payload["message_id"] = json!(menu);
                "editMessageText"
            } else {
                "sendMessage"
            };
            let res = self
                .client()
                .await?
                .post(self.telegram_url(&ch.secret, method))
                .json(&payload)
                .send()
                .await?;
            let status = res.status();
            let response = telegram_response(res).await?;
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Ok(Some(retry_after(&response)));
            }
            if edit.is_some() && status == reqwest::StatusCode::BAD_REQUEST {
                let reason = field(&response, "description").to_ascii_lowercase();
                if reason.contains("message is not modified") {
                    return Ok(None);
                }
                if reason.contains("message to edit not found")
                    || reason.contains("message can't be edited")
                    || reason.contains("message can not be edited")
                {
                    payload.as_object_mut().unwrap().remove("message_id");
                    edit = None;
                    continue;
                }
            }
            ensure!(
                status.is_success() && response["ok"] == true,
                "Telegram не принял сообщение"
            );
            if cmd.is_some() && edit.is_none() {
                let menu = response["result"]["message_id"]
                    .as_i64()
                    .filter(|v| *v > 0)
                    .context("Telegram не вернул номер сообщения")?;
                let channel = ch.clone();
                db.run(move |c| {
                    if crate::store::get::<Config>(c, "channels")?.is_some_and(|cfg| {
                        cfg.channels.get("telegram").is_some_and(|current| {
                            current.address == channel.address && current.secret == channel.secret
                        })
                    }) {
                        crate::store::put(c, "tg-menu", &menu)?;
                    }
                    Ok(())
                })
                .await?;
            }
            return Ok(None);
        }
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
                        tx.execute("DELETE FROM kv WHERE k GLOB 'tg-reply:*' AND NOT EXISTS (SELECT 1 FROM deliveries WHERE 'tg-reply:'||id=k AND state IN ('waiting','failed'))",[])?;
                        enqueue(&tx, "telegram", "local", &answer, true)?;
                        crate::store::put(&tx,&format!("tg-reply:{}",tx.last_insert_rowid()),&cmd)?;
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
