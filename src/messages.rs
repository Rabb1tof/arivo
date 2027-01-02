//! Plain text is the durable representation. Telegram entities and email
//! styles are generated from the same short headings and label/value rows.
use super::*;

// Choose the display zone once for a whole delivery, including a delayed
// batch. Every offset is resolved at the event instant, not at send time.
pub(crate) struct DisplayClock(Option<jiff::tz::TimeZone>);

impl DisplayClock {
    pub(crate) fn new(zone: &str) -> Self {
        Self(match zone {
            "" => None,
            _ => jiff::tz::TimeZone::get(zone).ok(),
        })
    }

    pub(crate) fn at(&self, at: i64) -> Text {
        let Some(zone) = self
            .0
            .as_ref()
            .filter(|zone| zone.iana_name() != Some("UTC"))
        else {
            return crate::util::utc_stamp(at);
        };
        let Ok(at) = jiff::Timestamp::from_second(at) else {
            return Msg("server.report.time_unknown").into();
        };
        let t = at.to_zoned(zone.clone());
        Text {
            key: "server.report.zoned",
            args: json!({"year":format!("{:04}",t.year()),"month":format!("{:02}",t.month()),
                "day":format!("{:02}",t.day()),"clock":format!("{:02}:{:02}:{:02}",t.hour(),t.minute(),t.second()),
                "zone":zone.iana_name().unwrap_or("UTC"),"offset":t.strftime("%:z").to_string()}),
        }
    }

    fn report_time(&self, ts: i64) -> Text {
        if self.0.is_some() {
            self.at(ts)
        } else {
            clock_label(ts)
        }
    }

    // Keep stale and missing readings distinguishable when localizing a
    // stored observation. A missing measurement has no time to convert.
    pub(super) fn reading(&self, message: &Text, ts: i64) -> Text {
        let mut line = message.clone();
        if self.0.is_some()
            && ts > 0
            && let Some(time) = line.args.get_mut("time")
        {
            if time["key"] == "server.report.stale" {
                time["args"]["time"] = json!(self.at(ts));
            } else if time["key"] == "server.report.time" {
                *time = json!(self.at(ts));
            }
        }
        line
    }
}

// Keep audit records independent of the delivery layout. Capture the source
// time once so each recipient sees the same observation in their own zone.
#[derive(Clone, Copy)]
pub(crate) enum ReportKind {
    Summary,
    Traffic,
    Load(u16),
    Agent,
    Probe,
    Disks,
    Cleanup,
    Backup,
    Rule,
    Care,
}

pub(crate) struct Report {
    pub(super) kind: ReportKind,
    pub(super) at: i64,
    pub(super) lines: Vec<Text>,
    pub(super) local: String,
}

impl ReportKind {
    pub(crate) fn at(self, at: i64, line: Text) -> Scheduled {
        self.on_host(at, line, "")
    }

    pub(crate) fn on_host(self, at: i64, line: Text, host: &str) -> Scheduled {
        Scheduled::Report(Report {
            kind: self,
            at,
            lines: vec![line],
            local: host.to_owned(),
        })
    }

    pub(crate) fn task(self, node: &Node, lines: Vec<Text>) -> Scheduled {
        Scheduled::Report(Report {
            kind: self,
            at: now(),
            lines,
            local: node.metrics.latest.borrow().host.name.clone(),
        })
    }
}

fn server_name(db: &rusqlite::Connection, node: &str, local: &str) -> String {
    // Resolve only the destination's routed target. In particular, never
    // look up the name of a different probe observer or a sibling server.
    let name = if node == "local" {
        local.to_owned()
    } else {
        db.query_row(
            "SELECT json_extract(v,'$.name') FROM kv WHERE k=?1",
            [format!("device:{node}")],
            |row| row.get::<_, String>(0),
        )
        .unwrap_or_default()
    };
    if name.trim().is_empty() || name.len() > 255 || name.chars().any(char::is_control) {
        node.to_owned()
    } else {
        name
    }
}

impl Report {
    pub(super) fn render(
        &self,
        language: Language,
        clock: &DisplayClock,
        db: &rusqlite::Connection,
        node: &str,
    ) -> String {
        use ReportKind::*;
        let Some(first) = self.lines.first() else {
            return String::new();
        };
        let label = |key| language.format(key, &json!({}));
        let value = |key, text: &str| language.format(key, &json!({"value":text}));
        let time = || value("delivery.when", &clock.at(self.at).render(language));
        let server = || server_name(db, node, &self.local);
        let details = || {
            self.lines
                .iter()
                .map(|line| line.render(language))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut lines = Vec::new();
        let step = match self.kind {
            Summary | Traffic | Load(_) => {
                lines.push(clock.reading(first, self.at).render(language));
                match self.kind {
                    Summary if first.args["time"]["key"] != "server.report.time" => {
                        "delivery.review_stale"
                    }
                    Summary => "delivery.review_summary",
                    Load(minutes) if first.key == "server.report.alarm" => {
                        lines.push(
                            language.format("delivery.load_window", &json!({"minutes":minutes})),
                        );
                        "delivery.review_load"
                    }
                    Load(_) => "delivery.review_recovery",
                    _ => "delivery.review_traffic",
                }
            }
            Agent => {
                lines.extend([first.render(language), time()]);
                if first.key == "delivery.offline" {
                    "delivery.review_agent"
                } else {
                    "delivery.review_agent_up"
                }
            }
            Probe => {
                // The audit identifies both endpoints. A destination that
                // monitors the target does not gain access to the observer.
                let failed = first.key == "server.availability.down";
                let title = if failed {
                    "delivery.unreachable"
                } else {
                    "delivery.restored"
                };
                lines.extend([
                    language.format(title, &json!({"site":first.args["site"]})),
                    value("delivery.server", &server()),
                    time(),
                ]);
                if failed {
                    if let Some(reason) = Text::from_server(&first.args["reason"]) {
                        lines.push(reason.render(language));
                    }
                    "delivery.review_probe"
                } else {
                    lines.push(if let Some(seconds) = first.args.get("seconds") {
                        language.format("delivery.downtime", &json!({"seconds":seconds}))
                    } else {
                        label("delivery.downtime_unknown")
                    });
                    "delivery.review_probe_up"
                }
            }
            Disks | Cleanup => {
                let (title, hint) = if matches!(self.kind, Disks) {
                    ("delivery.disk_scan", "delivery.review_disks")
                } else {
                    ("delivery.cleanup", "delivery.review_cleanup")
                };
                lines.extend([
                    label(title),
                    value("delivery.server", &server()),
                    time(),
                    String::new(),
                    details(),
                ]);
                hint
            }
            Backup => {
                let title = match first.key {
                    "server.scheduled_run.skipped" => "delivery.backup_skipped",
                    "server.scheduled_run.unknown" => "delivery.backup_unknown",
                    _ => "delivery.backup_failed",
                };
                lines.extend([
                    label(title),
                    value("delivery.server", &server()),
                    value("delivery.instance", field(&first.args, "instance")),
                    time(),
                    String::new(),
                ]);
                let reason = Text::from_server(&first.args["message"]);
                lines.push(reason.map_or_else(details, |text| text.render(language)));
                "delivery.review_backup"
            }
            Rule => {
                // Update inventories already carry versions, server and a
                // dedicated next step. Retain the complete original evidence.
                if first.key != "server.trigger.event" && first.key != "server.trigger.unknown" {
                    return format!("{}\n{}", details(), time());
                }
                lines.extend([
                    value("delivery.rule", field(&first.args, "name")),
                    value("delivery.server", &server()),
                    time(),
                    String::new(),
                ]);
                if let Some(condition) = Text::from_server(&first.args["condition"]) {
                    lines.push(condition.render(language));
                }
                let result = Text::from_server(&first.args["message"]);
                lines.push(result.map_or_else(details, |text| text.render(language)));
                "delivery.review_rule"
            }
            Care => {
                lines.extend([label("delivery.care"), time(), String::new(), details()]);
                "delivery.review_care"
            }
        };
        lines.extend([String::new(), label(step)]);
        lines.join("\n")
    }
}

pub(super) fn clock_label(ts: i64) -> Text {
    let Some(t) = crate::util::moscow_time(ts) else {
        return Msg("server.report.time_unknown").into();
    };
    Text {
        key: "server.report.time",
        args: json!({"month":format!("{:02}",t.month() as u8),
                     "day":format!("{:02}",t.day()),
                     "time":format!("{:02}:{:02}",t.hour(),t.minute())}),
    }
}

fn reading_time(s: &Snapshot, clock: &DisplayClock) -> Text {
    if s.ts == 0 {
        Msg("server.report.missing").into()
    } else if now().saturating_sub(s.ts) >= 60 {
        Text {
            key: "server.report.stale",
            args: json!({"time":clock.report_time(s.ts)}),
        }
    } else {
        clock.report_time(s.ts)
    }
}

pub(super) fn header(
    language: Language,
    s: &Snapshot,
    title: &str,
    clock: &DisplayClock,
) -> String {
    let title = language.format(title, &json!({}));
    format!(
        "{title}\n{} · {}",
        s.host.name,
        reading_time(s, clock).render(language)
    )
}

fn uptime(seconds: u64) -> Text {
    let days = seconds / 86400;
    let hours = seconds / 3600 % 24;
    let minutes = seconds / 60 % 60;
    match (days, hours) {
        (0, 0) => Text {
            key: "server.report.minutes",
            args: json!({"minutes":minutes}),
        },
        (0, _) => Text {
            key: "server.report.hours",
            args: json!({"hours":hours,"minutes":minutes}),
        },
        _ => Text {
            key: "server.report.days",
            args: json!({"days":days,"hours":hours,"minutes":minutes}),
        },
    }
}

pub(super) fn percent_text(n: Option<f64>) -> Text {
    match n.filter(|v| v.is_finite() && v.abs() <= 9_007_199_254_740_991.) {
        Some(n) => Text {
            key: "server.report.percent",
            args: json!({"value":(n*10.).round()/10.}),
        },
        None => Text::literal("—"),
    }
}

pub(super) fn ratio_text(n: Option<u64>, total: u64) -> Text {
    percent_text(
        n.filter(|_| total > 0)
            .map(|v| 100. * v as f64 / total as f64),
    )
}

pub(super) use crate::util::size_text;

pub(super) fn server_summary(s: &Snapshot, name: &str) -> Text {
    if s.ts == 0 {
        let waiting = Msg("server.report.first").presentation();
        return if name.trim().is_empty() {
            waiting
        } else {
            Text {
                key: "server.detail.node",
                args: json!({"node":name,"message":waiting}),
            }
        };
    }
    let title = if now().saturating_sub(s.ts) >= 60 {
        Msg("server.report.summary")
    } else {
        Msg("server.report.online")
    };
    let memory = s.usage.ram.map_or_else(
        || Msg("server.report.missing").into(),
        |n| Text {
            key: "server.report.memory",
            args: json!({"used":size_text(n),"total":size_text(s.host.total)}),
        },
    );
    let free = if s.host.capacity > 0 {
        size_text(s.free)
    } else {
        Msg("server.report.unavailable").into()
    };
    Text {
        key: "server.report.status",
        args: json!({"title":title.presentation(),"server":name,"time":reading_time(s,&DisplayClock::new("")),
                    "cpu":percent_text(s.usage.cpu),"cores":s.host.cores,
                    "ram":ratio_text(s.usage.ram,s.host.total),"memory":memory,
                    "disk":ratio_text(s.usage.disk,s.host.capacity),"free":free,"uptime":uptime(s.uptime)}),
    }
}

// Ignore any display strings rendered by the caller or a remote panel.
// Only known message contracts and approved labels can describe an event.
pub(super) fn event_for(language: Language, e: &Value, clock: &DisplayClock) -> String {
    let raw = field(e, "message");
    let presentation = Text::from_server(&e["presentation"]);
    let title = presentation.as_ref().map_or_else(
        || language.format("delivery.original", &json!({"text":raw})),
        |text| text.render(language),
    );
    let mut lines = vec![title.clone()];
    let target = field(e, "target");
    // A project can be called "login" or match a word in the English
    // description. Only an explicit argument identifies it in the title.
    let omit_target = match (field(e, "kind"), &presentation) {
        ("project", Some(text)) => ["id", "project", "target"]
            .iter()
            .any(|key| text.args[*key] == target),
        _ => target == "login" || raw.contains(target),
    };
    if !target.is_empty() && !omit_target {
        lines.push(language.format("delivery.target", &json!({"value":target})));
    }
    let label = |key: &str| {
        let value = field(e, key);
        if value.is_empty() {
            return String::new();
        }
        if key == "reason"
            && let Some(text) = crate::trace::port_reason(&e["reason_presentation"])
        {
            return text.render(language);
        }
        let name = field(&e["labels"], key);
        if matches!(key, "client" | "reason")
            && crate::trace::Trace::label_allowed(key, name)
            && let Some(msg) = Msg::known(name)
        {
            return msg.presentation().render(language);
        }
        if key == "reason" {
            Text::original(value).render(language)
        } else {
            value.to_owned()
        }
    };
    let detailed =
        matches!(field(e, "kind"), "security" | "error") || field(e, "outcome") == "failed";
    if detailed {
        let why = label("reason");
        if !why.is_empty() && !title.contains(&why) {
            lines.push(why);
        }
        for (key, message) in [
            ("login", "delivery.user"),
            ("ip", "delivery.ip"),
            ("client", "delivery.client"),
        ] {
            let value = label(key);
            if !value.is_empty() {
                lines.push(language.format(message, &json!({"value":value})));
            }
        }
    }
    if let Some(ts) = e["ts"].as_i64() {
        lines.push(clock.report_time(ts).render(language));
    }
    lines.join("\n")
}

pub(super) fn list(language: Language, title: &str, rows: Vec<String>) -> String {
    if rows.is_empty() {
        return format!(
            "{title}\n\n{}",
            language.format("telegram.empty", &json!({}))
        );
    }
    let mut out = title.to_string();
    for (i, row) in rows.iter().enumerate() {
        // Keep complete rows including full target names. Chats receive
        // oversized reports as a single UTF-8 attachment.
        if out.len() + row.len() + 2 > MAX_DELIVERY_BYTES - 1024 {
            out.push_str("\n\n");
            out.push_str(&language.format("telegram.more", &json!({"count":rows.len()-i})));
            break;
        }
        out.push_str("\n\n");
        out.push_str(row);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Style {
    Title,
    Heading,
    Detail,
    Value,
    Text,
}

pub(super) fn lines(message: &str) -> impl Iterator<Item = (Style, &str, &str)> {
    let mut after_gap = false;
    message.split('\n').enumerate().map(move |(i, line)| {
        let heading = after_gap;
        after_gap = line.is_empty();
        if i == 0 {
            return (Style::Title, "", line);
        }
        // A short time stamp is secondary information regardless of its
        // language or time-zone abbreviation.
        if line.split_whitespace().any(|word| {
            let bytes = word.as_bytes();
            bytes.len() == 5
                && bytes[2] == b':'
                && bytes[..2].iter().chain(&bytes[3..]).all(u8::is_ascii_digit)
        }) {
            return (Style::Detail, "", line);
        }
        if let Some((label, value)) = line.split_once("  ")
            && !label.is_empty()
            && !value.is_empty()
        {
            return (Style::Value, &line[..label.len() + 2], value);
        }
        if heading && !line.starts_with('/') {
            (Style::Heading, "", line)
        } else {
            (Style::Text, "", line)
        }
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// Images have neutral numbered marks. These captions carry every legend
// in the destination's script without a host font or a network dependency.
pub(super) fn legend(language: Language, page: &str, zone: &str) -> String {
    let metric = match page {
        "/cpu" => "delivery.chart_cpu",
        "/ram" => "delivery.chart_ram",
        "/disk" => "delivery.chart_disk",
        "/traffic" => "delivery.network_legend",
        _ => "delivery.legend",
    };
    let mut label = language.format(metric, &json!({}));
    label.push('\n');
    if zone.is_empty() {
        label.push_str(&language.format("delivery.clock", &json!({})));
    } else {
        label.push_str(&language.format("delivery.zone", &json!({"value":zone})));
    }
    if page == "/start" {
        label.push('\n');
        label.push_str(&language.format("delivery.freshness", &json!({})));
    }
    label
}

pub(super) fn mail_subject(message: &str, fallback: &str) -> String {
    let title = message.lines().next().unwrap_or_default().trim();
    // The full first line always remains in the plain and HTML bodies.
    // Avoid splitting a target, a Unicode grapheme or an encoded header.
    if title.is_empty() || title.len() > 240 || title.chars().any(char::is_control) {
        return fallback.to_owned();
    }
    if title.starts_with("Arivo · ") {
        title.to_owned()
    } else {
        format!("Arivo · {title}")
    }
}

pub(super) fn mail_body(message: &str, language: &str) -> String {
    // Pre-localization deliveries have no trustworthy tag. A language
    // removed by a later build may still describe a frozen message.
    let tag = if (2..=32).contains(&language.len())
        && language
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        language
    } else {
        "und"
    };
    let mut out = format!(
        r#"<!doctype html><html lang="{tag}"><body dir="auto" style="margin:0;background:#f2f4f7;color:#16202e;font:16px/1.5 Arial,sans-serif"><div style="max-width:520px;margin:20px auto;background:#fff;border:1px solid #dfe4eb;border-radius:14px;padding:24px;overflow-wrap:anywhere"><div style="font-size:14px;font-weight:bold;color:#ad4200;margin-bottom:12px">Arivo</div>"#,
    );
    for (style, before, text) in lines(message) {
        let text = escape(text);
        if text.is_empty() {
            out.push_str("<div style=\"height:16px\"></div>");
            continue;
        }
        let line = match style {
            Style::Title => format!("<div style=\"font-size:21px;font-weight:bold\">{text}</div>"),
            Style::Heading => format!("<div style=\"font-weight:bold\">{text}</div>"),
            Style::Detail => format!("<div style=\"font-size:14px;color:#516077\">{text}</div>"),
            Style::Value => format!("<div>{} <strong>{text}</strong></div>", escape(before)),
            Style::Text => format!("<div>{text}</div>"),
        };
        out.push_str(&line);
    }
    out.push_str("</div></body></html>");
    out
}

pub(super) fn discord_body(message: &str) -> Option<String> {
    let safe = |s: &str| {
        let mut out = String::new();
        for ch in s.chars() {
            // Escaping a URL fragment breaks the selected server on links
            // to the sign-in log. It cannot start a Markdown heading.
            let fragment = ch == '#' && s.starts_with("https://") && out.ends_with('/');
            if !fragment && "\\*_~|><#[]\x60".contains(ch) {
                out.push('\\');
            }
            out.push(ch);
        }
        out
    };
    let mut out = String::new();
    let mut length = 0;
    for (i, (style, before, body)) in lines(message).enumerate() {
        let text = safe(body);
        let mut row = if i > 0 {
            String::from("\n")
        } else {
            String::new()
        };
        row.push_str(&safe(before));
        if !text.is_empty() {
            match style {
                Style::Title | Style::Heading | Style::Value => {
                    row.push_str(&format!("**{text}**"))
                }
                Style::Detail => row.push_str(&format!("_{text}_")),
                Style::Text => row.push_str(&text),
            }
        }
        length += row.encode_utf16().count();
        if length > 2000 {
            return None;
        }
        out.push_str(&row);
    }
    Some(out)
}
