//! Render only selected reports. No remote rendering, uploads to image hosts
//! or on-disk files. Every image uses the same server as its text.
use super::*;

pub(super) async fn picture(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    server: &str,
    page: &str,
    hours: u16,
    zone: &str,
) -> Option<Vec<u8>> {
    let zone = if zone.is_empty() {
        None
    } else {
        Some(jiff::tz::TimeZone::get(zone).ok()?)
    };
    tokio::time::timeout(Duration::from_secs(2), async {
        let snapshot = if server == "local" {
            node.metrics.latest.borrow().clone()
        } else {
            fleet
                .snapshots()
                .await?
                .into_iter()
                .find(|(id, _, _)| id == server)
                .and_then(|(_, _, s)| s)
                .filter(|s| s.ts > 0 && now().saturating_sub(s.ts) < 60)
                .context(crate::language::Msg("server.ops.agent_data"))?
        };
        if page == "/start" {
            return tokio::task::spawn_blocking(move || {
                crate::chart::cover(&snapshot, now(), zone.as_ref())
            })
            .await?;
        }
        ensure!(
            snapshot.ts > 0 && snapshot.ts.abs_diff(now()) < 60,
            Msg("server.delivery.snapshot")
        );
        let range = i64::from(hours) * 3600;
        let points = if server == "local" {
            node.metrics.history("host", range).await?
        } else {
            let points = fleet
                .call(server, "history", &json!({"series":"host","range":range}))
                .await?;
            serde_json::from_value(points)?
        };
        let current = now();
        // The last completed minute (ten minutes for a week) can start
        // almost two buckets ago. Older history is not a current chart.
        ensure!(
            points.iter().any(|point| {
                point.ts <= current
                    && point.ts.abs_diff(current) <= (2 * point.step.clamp(60, 600)) as u64
            }),
            Msg("server.delivery.empty")
        );
        let page = page.to_owned();
        tokio::task::spawn_blocking(move || {
            crate::chart::render(&points, &snapshot.host, &page, now(), hours, zone.as_ref())
        })
        .await?
    })
    .await
    .ok()?
    .ok()
}

// Older summaries and cleanup reports share the same routing metadata.
// Without a measured instant only the welcome cover, which has its own
// freshness indicator, is eligible for a new image or Telegram menu reuse.
pub(super) fn can_illustrate(page: &str, chart_at: Option<i64>) -> bool {
    chart_at.map_or(page == "/start", |at| at > 0 && at.abs_diff(now()) < 60)
}

// Freeze the first rendered bytes (or the absence of an image) before
// contacting the provider. A retry must not show a different measurement.
pub(super) async fn delivery_picture(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    id: i64,
    server: &str,
    page: &str,
    hours: u16,
    (language, wording): (Language, &locales::Wording),
) -> Result<Option<Vec<u8>>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let key = format!("delivery-image:{id}");
    if let Some(raw) = node.db.load::<String>(&key).await? {
        ensure!(raw.len() <= 96 * 1024, Msg("server.delivery.oversize"));
        return if raw.is_empty() {
            Ok(None)
        } else {
            Ok(Some(STANDARD.decode(raw)?))
        };
    }
    // A queued report may be hours old. Never attach a fresh chart to an
    // older reading. Retries reuse their original cached result above.
    let zone = &wording.timezone;
    let png = if !can_illustrate(page, wording.chart_at) {
        None
    } else {
        picture(node, fleet, server, page, hours, zone)
            .await
            .and_then(|mut data| {
                crate::chart::describe(&mut data, language.tag(), &legend(language, page, zone))
                    .ok()?;
                (data.len() <= 64 * 1024).then_some(data)
            })
    };
    let encoded = png
        .as_ref()
        .map(|bytes| STANDARD.encode(bytes))
        .unwrap_or_default();
    node.db.finish_write(move|db|{
        db.execute(
            "INSERT INTO kv(k,v) SELECT ?1,?2 WHERE EXISTS(SELECT 1 FROM deliveries WHERE id=?3 AND state='waiting')
             ON CONFLICT(k) DO NOTHING",
            rusqlite::params![key,serde_json::to_string(&encoded)?,id],
        )?;
        Ok(())
    }).await?;
    Ok(png)
}

pub(super) async fn report_picture(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    id: i64,
    hours: u16,
    wording: &locales::Wording,
) -> Result<Option<Vec<u8>>> {
    let Some((server, cover)) = node
        .db
        .load::<(String, bool)>(&format!("discord-summary:{id}"))
        .await?
    else {
        return Ok(None);
    };
    delivery_picture(
        node,
        fleet,
        id,
        &server,
        if cover { "/start" } else { "/status" },
        hours,
        (crate::language::resolve("discord", &wording.tag), wording),
    )
    .await
}

pub(super) enum File<'a> {
    Png(&'a [u8]),
    Text(&'a str),
}

pub(super) fn upload(
    client: &reqwest::Client,
    url: &str,
    fields: &[(&str, String)],
    field_name: &str,
    file: File<'_>,
) -> reqwest::RequestBuilder {
    let (name, mime, bytes) = match file {
        File::Png(png) => ("arivo.png", "image/png", png),
        File::Text(message) => ("arivo.txt", "text/plain; charset=utf-8", message.as_bytes()),
    };
    let boundary = format!("arivo-{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::with_capacity(bytes.len() + 4096);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    client
        .post(url)
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
}
