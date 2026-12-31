//! Render only selected reports. No remote rendering, uploads to image hosts
//! or on-disk files. Every image uses the same server as its text.
use super::*;

pub(super) async fn picture(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    server: &str,
    page: &str,
    hours: u16,
) -> Option<Vec<u8>> {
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
            return tokio::task::spawn_blocking(move || crate::chart::cover(&snapshot, now()))
                .await?;
        }
        let range = i64::from(hours) * 3600;
        let points = if server == "local" {
            node.metrics.history("host", range).await?
        } else {
            let points = fleet
                .call(server, "history", &json!({"series":"host","range":range}))
                .await?;
            serde_json::from_value(points)?
        };
        let page = page.to_owned();
        tokio::task::spawn_blocking(move || {
            crate::chart::render(&points, &snapshot.host, &page, now(), hours)
        })
        .await?
    })
    .await
    .ok()?
    .ok()
}

pub(super) async fn report_picture(
    node: &Node,
    fleet: &crate::fleet::Fleet,
    id: i64,
    hours: u16,
) -> Option<Vec<u8>> {
    let (server, cover) = node
        .db
        .load::<(String, bool)>(&format!("discord-summary:{id}"))
        .await
        .ok()??;
    picture(
        node,
        fleet,
        &server,
        if cover { "/start" } else { "/status" },
        hours,
    )
    .await
}

pub(super) fn upload(
    client: &reqwest::Client,
    url: &str,
    fields: &[(&str, String)],
    field_name: &str,
    png: &[u8],
) -> reqwest::RequestBuilder {
    let boundary = format!("arivo-{}", uuid::Uuid::new_v4().simple());
    let mut body = Vec::with_capacity(png.len() + 4096);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"arivo.png\"\r\nContent-Type: image/png\r\n\r\n").as_bytes());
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
