//! Read-only private Telegram menu. Delivery state and the last menu message
//! survive a restart and are scoped to one configured bot and recipient.
use super::*;
#[path = "bot_scope.rs"]
mod scope;
use scope::{Choice, Press};

// Callback data is a small allow-list of read-only views. It cannot name
// an API operation, identify another chat or carry a target URL.
const PAGES: &[(&str, &str)] = &[
    ("/start", "telegram.menu"),
    ("/status", "telegram.status"),
    ("/nodes", "telegram.nodes"),
    ("/cpu", "telegram.cpu"),
    ("/ram", "telegram.ram"),
    ("/disk", "telegram.disk"),
    ("/top", "telegram.top"),
    ("/traffic", "telegram.traffic"),
    ("/projects", "telegram.projects"),
    ("/deploys", "telegram.deploys"),
    ("/security", "telegram.security"),
    ("/alerts", "telegram.alerts"),
    ("/help", "telegram.help"),
];

fn keyboard(language: Language, cmd: &str) -> Value {
    let button = |key: &str, label: &str| {
        let title = language.format(label, &json!({}));
        let text = if key == "/start" && label == "telegram.menu" {
            format!("‹ {title}")
        } else {
            title
        };
        json!({"text":text,"callback_data":format!("arivo:{key}")})
    };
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
        rows.push(vec![
            button("/start", "telegram.menu"),
            button(cmd, "telegram.refresh"),
        ]);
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
    let language = crate::language::resolve("telegram", "en");
    Ok(answer_for(
        node,
        fleet,
        cmd,
        &Choice::default(),
        language,
        &DisplayClock::new(""),
    )
    .await?
    .text)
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
fn project_summary(language: Language, host: &str, deployments: &[Value]) -> String {
    let mut active = 0;
    let rows = deployments
        .iter()
        .map(|d| {
            let runtime = &d["runtime"];
            let (mark, state) = if !field(runtime, "recovery").is_empty()
                || runtime["publication_pending"] == true
            {
                ("🟠", "telegram.reconcile")
            } else if runtime["unknown"] == true || !runtime["running"].is_boolean() {
                ("❔", "telegram.unknown")
            } else if runtime["running"] == true {
                active += 1;
                ("🟢", "telegram.running")
            } else {
                ("⚪", "telegram.stopped")
            };
            let state = language.format(state, &json!({}));
            let version = field(d, "version");
            let id = field(d, "id");
            if version.is_empty() {
                format!("{mark} {id}\n{state}")
            } else {
                format!("{mark} {id}\n{state} · {version}")
            }
        })
        .collect();
    let title = language.format(
        "telegram.projects_title",
        &json!({"server":host,"active":active,"total":deployments.len()}),
    );
    list(language, &title, rows)
}

struct Answer {
    text: String,
    chart_at: Option<i64>,
}

impl Answer {
    fn plain(text: String) -> Self {
        Self {
            text,
            chart_at: None,
        }
    }
}

// Keep provider controls independent of translated text. Persist the
// keyboard together with the answer so retries survive a language change.
#[derive(Serialize, Deserialize)]
struct Display {
    keyboard: Value,
    chart: bool,
    hours: u16,
}

// A stored keyboard is display data only. Do not forward arbitrary inline
// actions from a damaged cache or a newer, incompatible bot implementation.
fn valid_keyboard(value: &Value) -> bool {
    value.as_object().is_some_and(|object| object.len() == 1)
        && value["inline_keyboard"].as_array().is_some_and(|rows| {
            !rows.is_empty()
                && rows.iter().all(|row| {
                    row.as_array().is_some_and(|buttons| {
                        !buttons.is_empty()
                            && buttons.iter().all(|button| {
                                let data = field(button, "callback_data");
                                button.as_object().is_some_and(|object| object.len() == 2)
                                    && !field(button, "text").is_empty()
                                    && data.len() <= 64
                                    && scope::parse(data).is_some()
                            })
                    })
                })
        })
}

async fn answer_for(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    cmd: &str,
    choice: &Choice,
    language: Language,
    clock: &DisplayClock,
) -> Result<Answer> {
    if cmd == "/nodes" {
        return Ok(Answer::plain(choice.overview(node, fleet, language).await?));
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
            return Ok(Answer::plain(
                language.format("telegram.removed", &json!({})),
            ));
        };
        let Some(mut snap) = snap.filter(|v| v.ts > 0 && now().saturating_sub(v.ts) < 60) else {
            return Ok(Answer::plain(
                language.format("telegram.unreachable", &json!({"server":name})),
            ));
        };
        Arc::make_mut(&mut snap).host.name = name;
        snap
    };
    let host = &s.host.name;
    let size = |n| size_text(n).render(language);
    let ratio = |n, total| ratio_text(n, total).render(language);
    let percent = |v| percent_text(v).render(language);
    let report =
        |title: &str, body: String| format!("{}\n\n{body}", header(language, &s, title, clock));
    let answer = match cmd {
        "/start" => language.format("telegram.welcome", &json!({"server":host})),
        "/status" => clock
            .reading(&server_summary(&s, host), s.ts)
            .render(language),
        "/cpu" => {
            let [one, five, fifteen] = s.load.map(|v| (v * 100.).round() / 100.);
            report(
                "telegram.cpu_title",
                language.format(
                    "telegram.cpu_report",
                    &json!({
                        "usage":percent(s.usage.cpu),"cores":s.host.cores,
                        "wait":percent(s.iowait),"steal":percent(s.steal),
                        "one":one,"five":five,"fifteen":fifteen
                    }),
                ),
            )
        }
        "/ram" => {
            let ram=language.format("telegram.ram_report",&json!({
                "usage":ratio(s.usage.ram,s.host.total),
                "used":s.usage.ram.map_or_else(||"—".to_owned(),size),
                "free":s.usage.ram.map_or_else(||"—".to_owned(),|n|size(s.host.total.saturating_sub(n))),
                "total":size(s.host.total)
            }));
            let swap = if s.swap_total > 0 {
                language.format(
                    "telegram.swap_report",
                    &json!({
                        "usage":ratio(Some(s.swap),s.swap_total),
                        "used":size(s.swap),"total":size(s.swap_total)
                    }),
                )
            } else {
                language.format("telegram.swap_off", &json!({}))
            };
            report("telegram.ram_title", format!("{ram}\n\n{swap}"))
        }
        "/disk" if s.host.capacity == 0 => report(
            "telegram.disk_title",
            language.format("telegram.disk_missing", &json!({})),
        ),
        "/disk" => report(
            "telegram.disk_title",
            language.format(
                "telegram.disk_report",
                &json!({
                    "usage":ratio(s.usage.disk,s.host.capacity),
                    "used":s.usage.disk.map_or_else(||"—".to_owned(),size),
                    "free":size(s.free),"total":size(s.host.capacity),"inodes":s.inodes_free
                }),
            ),
        ),
        "/projects" => {
            let deployments = projects_for(node, fleet, server).await?;
            project_summary(language, host, &deployments)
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
            list(
                language,
                &header(language, &s, "telegram.top_title", clock),
                top.collect(),
            )
        }
        "/traffic" => {
            let counters = if local {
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
                counters["data"]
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
                    |v| {
                        language.format(
                            "telegram.mbps",
                            &json!({"rate":(v as f64/1250.).round()/100.}),
                        )
                    },
                )
            };
            report("telegram.traffic_title",language.format("telegram.traffic_report",&json!({
                "interface":s.host.interface,"incoming":speed(s.usage.rx),"outgoing":speed(s.usage.tx),
                "received":size(rx),"sent":size(tx),"total":size(rx.saturating_add(tx))
            })))
        }
        "/alerts" | "/security" | "/deploys" => {
            let (title, kinds): (_, &[_]) = match cmd {
                "/alerts" => ("telegram.alerts_title", &["alert", "error"]),
                "/security" => ("telegram.security_title", &["security", "error"]),
                _ => ("telegram.deploys_title", &["deploy", "project"]),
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
            let title = language.format(title, &json!({}));
            list(
                language,
                &format!("{title}\n{host}"),
                events
                    .iter()
                    .take(8)
                    .map(|event| event_for(language, event, clock))
                    .collect(),
            )
        }
        _ => language.format("telegram.commands", &json!({})),
    };
    Ok(Answer {
        text: answer,
        // The welcome card has its own freshness indicator. Metric charts
        // must describe the reading used to compose this particular reply.
        chart_at: if cmd == "/start" {
            Some(now())
        } else {
            (scope::CHARTS.contains(&cmd) && s.ts > 0 && s.ts.abs_diff(now()) < 60).then_some(s.ts)
        },
    })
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
    media::upload(client, &url, &fields, "photo", media::File::Png(png))
}

fn document_request(
    client: &reqwest::Client,
    url: String,
    payload: &Value,
    text: &str,
) -> reqwest::RequestBuilder {
    let mut fields = vec![
        ("chat_id", field(payload, "chat_id").to_owned()),
        ("caption", field(payload, "text").to_owned()),
        ("caption_entities", payload["entities"].to_string()),
        ("disable_content_type_detection", "true".into()),
    ];
    if let Some(keys) = payload.get("reply_markup") {
        fields.push(("reply_markup", keys.to_string()));
    }
    media::upload(client, &url, &fields, "document", media::File::Text(text))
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
            let language = db.run(|db| locales::destination(db, "telegram")).await?;
            ack["text"] = json!(language.format("telegram.expired", &json!({})));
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
        wording: &locales::Wording,
    ) -> Result<Delivery> {
        let language = crate::language::resolve("telegram", &wording.tag);
        let db = &node.db;
        let (cmd, clean, summary, menu, last_photo, fresh, view, display, minute) = db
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
                let display = get::<Display>(c, &format!("tg-display:{id}"))?;
                // Repeated attempts for this reply use the same chart slot.
                let minute = c.query_row(
                    "SELECT coalesce((SELECT ts FROM deliveries WHERE id=?1),?2)/60",
                    [id, now()],
                    |row| row.get::<_, i64>(0),
                )?;
                Ok((
                    cmd, clean, summary, menu, photo, fresh, view, display, minute,
                ))
            })
            .await?;
        let document = message.encode_utf16().count() > 4096;
        let caption = if document {
            wording.note.as_str()
        } else {
            message
        };
        ensure!(
            !document || caption.encode_utf16().count() <= 1024,
            Msg("server.delivery.oversize")
        );
        let keyboard = if let Some(command) = &cmd {
            Some(match &display {
                Some(saved) if valid_keyboard(&saved.keyboard) => saved.keyboard.clone(),
                _ => view.keyboard(node, fleet, command, ch, language).await?,
            })
        } else {
            None
        };
        let mut edit = cmd.as_ref().and(menu);
        let was_photo = edit.is_some() && last_photo[0].as_i64() == edit;
        let page = cmd.as_deref().unwrap_or("/status");
        let selected = summary.as_deref().unwrap_or(&view.server);
        let hours = display
            .as_ref()
            .map_or_else(|| view.hours(ch), |saved| saved.hours);
        let illustrated = (!wording.description.is_empty())
            .then(|| format!("{message}\n\n{}", wording.description));
        let photo_caption = illustrated.as_deref().unwrap_or(message);
        let wants_photo = ch.charts
            && photo_caption.encode_utf16().count() <= 1024
            && display.as_ref().is_none_or(|saved| saved.chart)
            && (summary.is_some()
                || page == "/start"
                || (cmd.is_some() && scope::CHARTS.contains(&page)));
        // Never reuse another view's image. v0.1.6 had only /status and
        // persisted just the id and minute, so refresh it on first use.
        let mut reuse = !fresh
            && wants_photo
            && wording.chart_at.is_none_or(|at| at.abs_diff(now()) < 60)
            && was_photo
            && last_photo[1] == minute
            && last_photo[2] == page
            && last_photo[3] == selected
            && last_photo[4] == hours
            && last_photo[5] == wording.tag
            && last_photo[6].as_str().unwrap_or_default() == wording.timezone;
        let mut picture = if wants_photo && !reuse {
            media::delivery_picture(node, fleet, id, selected, page, hours, (language, wording))
                .await?
        } else {
            None
        };
        // Editing can succeed after a user clears their own chat history.
        // A typed /start must recreate a visible menu. Inline "Menu" stays in place.
        let mut replace = if fresh || document || was_photo && last_photo[2] == "document" {
            edit.take()
        } else {
            None
        };
        let client = self.client().await?;
        let mut update = None;
        loop {
            // Telegram can add media to a text menu, but not remove it. Only
            // retire the bot's previous chart after a new text menu succeeds.
            if was_photo && edit.is_some() && picture.is_none() && !reuse {
                replace = edit.take();
            }
            let mut payload = telegram_payload(
                &ch.address,
                if picture.is_some() || reuse {
                    photo_caption
                } else {
                    caption
                },
            );
            if let Some(menu) = &keyboard {
                payload["reply_markup"] = menu.clone();
            }
            if let Some(mid) = edit {
                payload["message_id"] = json!(mid);
            }
            let url = |method| self.telegram_url(&ch.secret, method);
            let request = if document {
                document_request(client, url("sendDocument"), &payload, message)
            } else if let Some(png) = &picture {
                let method = if edit.is_some() {
                    "editMessageMedia"
                } else {
                    "sendPhoto"
                };
                photo_request(client, url(method), &payload, png)
            } else if reuse {
                client.post(url("editMessageCaption")).json(&json!({
                    "chat_id":ch.address,"message_id":edit,"caption":photo_caption,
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
                let photo = if document {
                    Some(json!([
                        mid,
                        minute,
                        "document",
                        selected,
                        hours,
                        wording.tag
                    ]))
                } else {
                    picture.is_some().then(|| {
                        json!([
                            mid,
                            minute,
                            page,
                            selected,
                            hours,
                            wording.tag,
                            wording.timezone
                        ])
                    })
                };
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
                let (language, zone) = node
                    .db
                    .run(|db| locales::preferences(db, "telegram"))
                    .await?;
                let answer = tokio::time::timeout(
                    Duration::from_secs(5),
                    answer_for(
                        node,
                        fleet,
                        cmd,
                        &choice,
                        language,
                        &DisplayClock::new(&zone),
                    ),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_else(|| Answer::plain(language.format("telegram.failed", &json!({}))));
                let chart = answer.chart_at.filter(|_| ch.charts).map(|at| (cmd, at));
                let display = Display {
                    keyboard: choice.keyboard(node, fleet, cmd, ch, language).await?,
                    hours: choice.hours(ch),
                    chart: chart.is_some(),
                };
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
                        // If a preference edit raced the read-only fetch, leave
                        // the cursor unchanged and read the view again.
                        let (live, timezone) = locales::preferences(&tx, "telegram")?;
                        ensure!(live.tag()==language.tag() && timezone == zone,Msg("server.delivery.telegram_settings"));
                        // Do not play back superseded menu pages after an outage.
                        tx.execute("UPDATE deliveries SET state='cancelled' WHERE channel='telegram' AND state IN ('waiting','failed') AND (tries>0 OR due>0) AND EXISTS(SELECT 1 FROM kv WHERE k='tg-reply:'||deliveries.id)",[])?;
                        enqueue(&tx, "telegram", &choice.server, &answer.text, true)?;
                        let id=tx.last_insert_rowid();
                        locales::remember(&tx,id,"telegram",language,&zone,None,chart)?;
                        crate::store::put(&tx,&format!("tg-display:{id}"),&display)?;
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
