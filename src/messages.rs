//! Plain text is the durable representation. Telegram entities and email
//! styles are generated from the same short headings and label/value rows.
use super::*;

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

fn reading_time(s: &Snapshot) -> Text {
    if s.ts == 0 {
        Msg("server.report.missing").into()
    } else if now().saturating_sub(s.ts) >= 60 {
        Text {
            key: "server.report.stale",
            args: json!({"time":clock_label(s.ts)}),
        }
    } else {
        clock_label(s.ts)
    }
}

pub(super) fn header(language: Language, s: &Snapshot, title: &str) -> String {
    let title = language.format(title, &json!({}));
    format!(
        "{title}\n{} · {}",
        s.host.name,
        reading_time(s).render(language)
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

pub(super) fn size_text(n: u64) -> Text {
    let mut value = n as f64;
    let mut key = "server.report.bytes";
    for next in [
        "server.report.kib",
        "server.report.mib",
        "server.report.gib",
        "server.report.tib",
        "server.report.pib",
        "server.report.eib",
    ] {
        if value < 1024. {
            break;
        }
        key = next;
        value /= 1024.;
    }
    Text {
        key,
        args: json!({"value":(value*100.).round()/100.}),
    }
}

pub(super) fn server_summary(s: &Snapshot, name: &str) -> Text {
    if s.ts == 0 {
        return Msg("server.report.first").into();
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
        args: json!({"title":title.presentation(),"server":name,"time":reading_time(s),
                    "cpu":percent_text(s.usage.cpu),"cores":s.host.cores,
                    "ram":ratio_text(s.usage.ram,s.host.total),"memory":memory,
                    "disk":ratio_text(s.usage.disk,s.host.capacity),"free":free,"uptime":uptime(s.uptime)}),
    }
}

// Ignore any display strings rendered by the caller or a remote panel.
// Only known message contracts and approved labels can describe an event.
pub(super) fn event_for(language: Language, e: &Value) -> String {
    let raw = field(e, "message");
    let title = Text::from_server(&e["presentation"]).map_or_else(
        || language.format("delivery.original", &json!({"text":raw})),
        |text| text.render(language),
    );
    let mut lines = vec![title.clone()];
    let target = field(e, "target");
    if !target.is_empty() && target != "login" && !raw.contains(target) {
        lines.push(target.into());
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
        lines.push(clock_label(ts).render(language));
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
pub(super) fn legend(language: Language, page: &str) -> String {
    let metric = match page {
        "/cpu" => "delivery.chart_cpu",
        "/ram" => "delivery.chart_ram",
        "/disk" => "delivery.chart_disk",
        "/traffic" => "delivery.network_legend",
        _ => "delivery.legend",
    };
    let mut label = language.format(metric, &json!({}));
    label.push('\n');
    label.push_str(&language.format("delivery.clock", &json!({})));
    if page == "/start" {
        label.push('\n');
        label.push_str(&language.format("delivery.freshness", &json!({})));
    }
    label
}

pub(super) fn append_legend(body: &mut String, language: Language, page: &str) -> bool {
    let label = legend(language, page);
    if body.encode_utf16().count() + 2 + label.encode_utf16().count() <= 1024 {
        body.push_str("\n\n");
        body.push_str(&label);
        true
    } else {
        false
    }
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
            if "\\*_~|><#[]\x60".contains(ch) {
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
