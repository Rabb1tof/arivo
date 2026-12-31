//! Telegram keeps one view for the single configured private chat. A queued
//! answer retains its node and range even if the next tap changes the view.
use super::*;

const BATCH: usize = 6;
pub(super) const CHARTS: &[&str] = &["/status", "/cpu", "/ram", "/disk", "/traffic"];

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub(super) struct Choice {
    pub server: String,
    hours: Option<u16>,
    page: usize,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            server: "local".into(),
            hours: None,
            page: 0,
        }
    }
}
pub(super) enum Press {
    Open(&'static str),
    Select(String),
    Range(&'static str, u16),
    Servers(usize),
}
pub(super) fn known(page: &str) -> Option<&'static str> {
    PAGES.iter().find(|(cmd, _)| *cmd == page).map(|p| p.0)
}
pub(super) fn parse(value: &str) -> Option<Press> {
    let value = value.strip_prefix("arivo:")?;
    if let Some(page) = known(value) {
        return Some(Press::Open(page));
    }
    if let Some(id) = value.strip_prefix("pick:") {
        return (id == "local" || (id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())))
            .then(|| Press::Select(id.into()));
    }
    if let Some(page) = value.strip_prefix("nodes:") {
        return Some(Press::Servers(usize::from(page.parse::<u16>().ok()?)));
    }
    let (page, h) = value.strip_prefix("range:")?.split_once(':')?;
    let hours = h.parse::<u16>().ok()?;
    if !matches!(hours, 1 | 6 | 24 | 168) || !CHARTS.contains(&page) {
        return None;
    }
    Some(Press::Range(known(page)?, hours))
}

type Row = (String, String, Option<Arc<Snapshot>>);
async fn servers(node: &Node, fleet: &crate::fleet::Fleet) -> Result<Vec<Row>> {
    let s = node.metrics.latest.borrow().clone();
    let mut list = vec![("local".into(), s.host.name.clone(), Some(s))];
    let mut other = fleet.snapshots().await?;
    other.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    list.extend(other);
    Ok(list)
}

fn current(s: &Snapshot) -> bool {
    s.ts != 0 && now().saturating_sub(s.ts) < 60
}

impl Choice {
    pub(super) fn hours(&self, ch: &Channel) -> u16 {
        self.hours.unwrap_or_else(|| ch.hours())
    }
    pub(super) fn select(&mut self, press: Press) -> &'static str {
        self.page = 0;
        match press {
            Press::Open(cmd) => cmd,
            Press::Range(cmd, h) => {
                self.hours = Some(h);
                cmd
            }
            Press::Select(id) => {
                self.server = id;
                "/status"
            }
            Press::Servers(page) => {
                self.page = page;
                "/nodes"
            }
        }
    }

    fn offset(&self, count: usize) -> usize {
        self.page.min(count.saturating_sub(1) / BATCH) * BATCH
    }

    pub(super) async fn keyboard(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        cmd: &str,
        ch: &Channel,
        language: Language,
    ) -> Result<Value> {
        let mut keys = keyboard(language, cmd);
        let label = |key: &str| language.format(key, &json!({}));
        let rows = keys["inline_keyboard"].as_array_mut().unwrap();
        let button =
            |key: String, text: String| json!({"text":text,"callback_data":format!("arivo:{key}")});
        if cmd == "/nodes" {
            let all = servers(node, fleet).await?;
            let start = self.offset(all.len());
            let mut list = vec![];
            for (id, name, s) in all.iter().skip(start).take(BATCH) {
                let marker = if !s.as_deref().is_some_and(current) {
                    "⚪ "
                } else if id == &self.server {
                    "✓ "
                } else {
                    ""
                };
                // Keep the full name in the overview and both ends of a
                // long label on the button so similarly named nodes differ.
                let title = if name.chars().count() > 35 {
                    let end = name.chars().rev().take(12).collect::<Vec<_>>();
                    format!(
                        "{}…{}",
                        name.chars().take(22).collect::<String>(),
                        end.into_iter().rev().collect::<String>()
                    )
                } else {
                    name.clone()
                };
                list.push(json!([button(
                    format!("pick:{id}"),
                    format!("{marker}{title}")
                )]));
            }
            if all.len() > BATCH {
                let mut nav = vec![];
                if start > 0 {
                    nav.push(button(
                        format!("nodes:{}", start / BATCH - 1),
                        label("telegram.previous"),
                    ));
                }
                if start + BATCH < all.len() {
                    nav.push(button(
                        format!("nodes:{}", start / BATCH + 1),
                        label("telegram.next"),
                    ));
                }
                list.push(Value::Array(nav));
            }
            list.push(json!([
                button("/start".into(), format!("‹ {}", label("telegram.menu"))),
                button(
                    format!("nodes:{}", start / BATCH),
                    label("telegram.refresh")
                )
            ]));
            *rows = list;
        } else if cmd != "/start" && cmd != "/help" {
            if ch.charts && CHARTS.contains(&cmd) {
                let ranges = [1, 6, 24, 168];
                rows.insert(
                    0,
                    Value::Array(
                        ranges
                            .map(|h| {
                                let title = if h == 168 {
                                    language.format("telegram.range_days", &json!({"days":7}))
                                } else {
                                    language.format("telegram.range_hours", &json!({"hours":h}))
                                };
                                let mark = if self.hours(ch) == h { "✓ " } else { "" };
                                button(format!("range:{cmd}:{h}"), format!("{mark}{title}"))
                            })
                            .into(),
                    ),
                );
            }
            rows.insert(
                rows.len() - 1,
                json!([button("/nodes".into(), label("telegram.change"))]),
            );
        }
        Ok(keys)
    }
    pub(super) async fn overview(
        &self,
        node: &Node,
        fleet: &crate::fleet::Fleet,
        language: Language,
    ) -> Result<String> {
        let all = servers(node, fleet).await?;
        let online = all
            .iter()
            .filter_map(|(_, _, s)| s.as_deref())
            .filter(|s| current(s))
            .collect::<Vec<_>>();
        let mut header = language.format(
            "telegram.nodes_title",
            &json!({"online":online.len(),"total":all.len()}),
        );
        let mut weighted = 0.;
        let mut cores = 0;
        let mut ram = (0u64, 0u64);
        let mut disk = (0u64, 0u64);
        for s in online {
            if let Some(cpu) = s.usage.cpu {
                weighted += cpu * s.host.cores as f64;
                cores += s.host.cores;
            }
            if let Some(used) = s.usage.ram {
                ram.0 = ram.0.saturating_add(used);
                ram.1 = ram.1.saturating_add(s.host.total);
            }
            if let Some(used) = s.usage.disk {
                disk.0 = disk.0.saturating_add(used);
                disk.1 = disk.1.saturating_add(s.host.capacity);
            }
        }
        let size = |n| size_text(n).render(language);
        let ratio = |n, total| ratio_text(n, total).render(language);
        let percent = |v| percent_text(v).render(language);
        let mut line = |key: &str, args: Value| {
            header.push('\n');
            header.push_str(&language.format(key, &args));
        };
        if cores > 0 {
            line(
                "telegram.nodes_cpu",
                json!({"usage":percent(Some(weighted / cores as f64)),"cores":cores}),
            );
        }
        for (key, (used, total)) in [("telegram.nodes_ram", ram), ("telegram.nodes_disk", disk)] {
            if total > 0 {
                line(key, json!({"used":size(used),"total":size(total)}));
            }
        }
        let start = self.offset(all.len());
        if all.len() > BATCH {
            line(
                "telegram.page",
                json!({"page":start/BATCH+1,"total":all.len().div_ceil(BATCH)}),
            );
        }
        let rows = all
            .iter()
            .skip(start)
            .take(BATCH)
            .map(|(id, name, s)| {
                let mark = if id == &self.server { "✓ " } else { "" };
                let state=match s {
                    Some(v) if current(v) => language.format("telegram.node",&json!({
                        "cpu":percent(v.usage.cpu),"ram":ratio(v.usage.ram,v.host.total),"disk":ratio(v.usage.disk,v.host.capacity)
                    })),
                    Some(_) => language.format("telegram.stale",&json!({})),
                    None => language.format("telegram.offline",&json!({})),
                };
                format!("{mark}{name}\n{state}")
            })
            .collect();
        Ok(list(language, &header, rows))
    }
}
