//! Plain text is the durable representation. Telegram entities and email
//! styles are generated from the same short headings and label/value rows.
use super::*;

pub(super) fn size(n: u64) -> String {
    if n < 1024 {
        return format!("{n} Б");
    }
    let mut value = n as f64;
    let mut unit = "Б";
    for next in ["КиБ", "МиБ", "ГиБ", "ТиБ", "ПиБ"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    let number = format!("{value:.2}").replace('.', ",");
    format!(
        "{} {unit}",
        number.trim_end_matches('0').trim_end_matches(',')
    )
}

pub(super) fn percent(n: Option<f64>) -> String {
    n.filter(|v| v.is_finite()).map_or_else(
        || "—".into(),
        |v| {
            let number = format!("{v:.1}").replace('.', ",");
            format!("{}%", number.trim_end_matches(",0"))
        },
    )
}

pub(super) fn fraction(n: Option<u64>, total: u64) -> String {
    percent(
        n.filter(|_| total > 0)
            .map(|v| 100. * v as f64 / total as f64),
    )
}

pub(super) fn clock_label(ts: i64) -> String {
    crate::util::moscow_time(ts).map_or_else(
        || "Время неизвестно".into(),
        |t| {
            format!(
                "{:02}.{:02} · {:02}:{:02} МСК",
                t.day(),
                t.month() as u8,
                t.hour(),
                t.minute()
            )
        },
    )
}

pub(super) fn header(s: &Snapshot, title: &str) -> String {
    server_heading(s, title, &s.host.name)
}
fn server_heading(s: &Snapshot, title: &str, name: &str) -> String {
    let state = if s.ts == 0 {
        "Нет измерений".to_string()
    } else if now().saturating_sub(s.ts) >= 60 {
        format!("Данные устарели · {}", clock_label(s.ts))
    } else {
        clock_label(s.ts)
    };
    format!("{title}\n{name} · {state}")
}

pub(super) fn uptime(seconds: u64) -> String {
    let days = seconds / 86400;
    let hours = seconds / 3600 % 24;
    let minutes = seconds / 60 % 60;
    match (days, hours) {
        (0, 0) => format!("{minutes} мин"),
        (0, _) => format!("{hours} ч {minutes} мин"),
        _ => format!("{days} д {hours} ч {minutes} мин"),
    }
}

pub(super) fn summary(s: &Snapshot) -> String {
    server_summary(s, &s.host.name)
}
pub(super) fn server_summary(s: &Snapshot, name: &str) -> String {
    if s.ts == 0 {
        return "Arivo\nОжидаем первые измерения".into();
    }
    let cpu = percent(s.usage.cpu);
    let ram = fraction(s.usage.ram, s.host.total);
    let disk = fraction(s.usage.disk, s.host.capacity);
    let title = if now().saturating_sub(s.ts) >= 60 {
        "Сводка сервера"
    } else {
        "🟢 Сводка сервера"
    };
    let memory = s.usage.ram.map_or_else(
        || "Нет измерений".into(),
        |n| format!("{} из {}", size(n), size(s.host.total)),
    );
    format!(
        "{}\n\nПроцессор · {cpu}\n{} vCPU\n\nПамять · {ram}\n{memory}\n\nДиск · {disk}\nСвободно  {}\n\nАптайм  {}",
        server_heading(s, title, name),
        s.host.cores,
        if s.host.capacity > 0 {
            size(s.free)
        } else {
            "нет данных".to_owned()
        },
        uptime(s.uptime)
    )
}

pub(super) fn event_line(e: &Value) -> String {
    let title = field(e, "message");
    let mut lines = vec![];
    if let Some((action, target)) = title.split_once(" · ") {
        lines.push(action.to_string());
        lines.push(target.to_string());
    } else {
        lines.push(title.to_string());
    }
    let target = field(e, "target");
    if !target.is_empty() && target != "login" && !title.contains(target) {
        lines.push(target.into());
    }
    let why = field(e, "reason");
    let detailed =
        matches!(field(e, "kind"), "security" | "error") || field(e, "outcome") == "failed";
    if detailed {
        if !why.is_empty() && !title.contains(why) {
            lines.push(why.into());
        }
        for (key, label) in [
            ("login", "Пользователь"),
            ("ip", "IP"),
            ("client", "Клиент"),
        ] {
            let v = field(e, key);
            if !v.is_empty() {
                lines.push(format!("{label}  {v}"));
            }
        }
    }
    if let Some(ts) = e["ts"].as_i64() {
        lines.push(clock_label(ts));
    }
    lines.join("\n")
}

pub(super) fn list(title: &str, rows: Vec<String>) -> String {
    if rows.is_empty() {
        return format!("{title}\n\nПока нет данных");
    }
    let mut out = title.to_string();
    let mut length = out.chars().count();
    for (i, row) in rows.iter().enumerate() {
        let next = row.chars().count() + 2;
        if length + next > 1450 {
            out.push_str(&format!("\n\nЕщё {}", rows.len() - i));
            break;
        }
        out.push_str("\n\n");
        out.push_str(row);
        length += next;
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
        if line.ends_with("МСК") {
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

pub(super) fn mail_body(message: &str) -> String {
    let mut out = String::from(
        r#"<!doctype html><html lang="ru"><body style="margin:0;background:#f2f4f7;color:#16202e;font:16px/1.5 Arial,sans-serif"><div style="max-width:520px;margin:20px auto;background:#fff;border:1px solid #dfe4eb;border-radius:14px;padding:24px;overflow-wrap:anywhere"><div style="font-size:14px;font-weight:bold;color:#ad4200;margin-bottom:12px">Arivo</div>"#,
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

pub(super) fn discord_body(message: &str) -> String {
    let safe = |s: &str| {
        let mut out = String::new();
        for ch in s.chars() {
            if "\\*_~|><#[\x60".contains(ch) {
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
        if length > 1995 {
            out.push_str("\n…");
            break;
        }
        out.push_str(&row);
    }
    out
}
