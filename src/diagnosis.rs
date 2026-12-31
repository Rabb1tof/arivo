//! Evidence only. A missing measurement is never presented as the cause.
use crate::{
    broker::{Task, program},
    deploy::{Deployment, Method},
    language::{Labels, Msg, Text},
    node::Node,
    now, observation, runtime,
    util::{field, text},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{net::IpAddr, path::Path, time::Duration};
use tokio::time::timeout;

fn entry(area: Msg, status: &str, detail: impl Into<Text>, next: Option<Msg>) -> Value {
    let mut labels = Labels::default();
    let area = labels.set("area", area);
    let detail = labels.set("detail", detail);
    let next = next
        .map(|value| labels.set("next", value))
        .unwrap_or_default();
    json!({"area":area,"status":status,"detail":detail,"next":next,"labels":labels})
}

// The report can cross two version boundaries (executor and agent).
// Only validated captions reach another reader. Never use a display label
// to choose an action or infer the cause or status of a check.
pub(crate) fn present(report: &mut Value) {
    for row in report
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if !row.is_object() {
            continue;
        }
        let mut labels = Labels::default();
        for field in ["area", "detail", "next"] {
            let Some(original) = row[field].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let label = match Text::from_server(&row["labels"][field]) {
                Some(value)
                    if value.key.starts_with("server.diagnosis.")
                        || matches!(
                            value.key,
                            "server.ops.invalid_tld"
                                | "server.ops.dns_time"
                                | "server.ops.dns_address"
                                | "server.ops.resolve"
                                | "server.ops.private_address"
                        ) =>
                {
                    value
                }
                Some(value) if value.key == "server.value.literal" => Text::literal(original),
                _ => Text::original(original),
            };
            row[field] = json!(label.to_string());
            labels.set(field, label);
        }
        row["labels"] = json!(labels);
    }
}
fn dns(domain: &str, records: &[IpAddr], expected: Option<IpAddr>) -> Value {
    let ips = records
        .iter()
        .map(|ip| ip.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if let Some(ip) = expected.filter(|v| observation::public(*v))
        && !records.contains(&ip)
    {
        entry(
            Msg("server.diagnosis.dns"),
            "warning",
            crate::language::Text {
                key: "server.diagnosis.dns_missing",
                args: serde_json::json!({"domain":domain,"ips":ips,"ip":ip.to_string()}),
            },
            Some(Msg("server.diagnosis.dns_records")),
        )
    } else {
        entry(
            Msg("server.diagnosis.dns"),
            "ok",
            Text::literal(format!("{domain} → {ips}")),
            None,
        )
    }
}

#[derive(Default)]
struct Processes {
    expected: usize,
    inspected: usize,
    stopped: bool,
    restarts: u64,
    oom: bool,
}

impl Processes {
    fn running(&self) -> Option<bool> {
        if self.stopped {
            Some(false)
        } else if self.expected > 0 && self.inspected == self.expected {
            Some(true)
        } else {
            None
        }
    }

    fn observe(&mut self, active: bool, count: u64, oom: bool) {
        self.inspected += 1;
        self.stopped |= !active;
        self.restarts = self.restarts.saturating_add(count);
        self.oom |= oom;
    }
}

async fn inspect_containers(
    item: &Deployment,
    query: impl AsyncFn(&[&str], u64) -> Result<String>,
) -> Processes {
    use futures_util::{StreamExt, stream};
    let mut totals = Processes {
        expected: item.runtime.targets.len(),
        ..Default::default()
    };
    let owner = item.config.runtime();
    let release = item.runtime.release.get(..12);
    let work=stream::iter(item.runtime.targets.iter()).map(|id|{
        let query=&query;
        let owner=&owner;
        async move{
            let name=crate::util::docker_name(id.strip_prefix("docker:")?).ok()?;
            let row=query(&["container","inspect","--format",
                r#"{{.Name}}|{{index .Config.Labels "io.arivo.instance"}}|{{index .Config.Labels "io.arivo.release"}}|{{.State.Status}}|{{.RestartCount}}|{{.State.OOMKilled}}"#,
                "--",name],6).await.ok()?;
            let parts=row.trim().split('|').collect::<Vec<_>>();
            let [actual,instance,tag,state,count,oom]=parts.as_slice()else{return None};
            if actual.strip_prefix('/')!=Some(name)||*instance!=owner||
               (item.config.method==Method::Compose&&Some(*tag)!=release){return None}
            let active=match *state{
                "running"=>true,
                "exited"|"dead"|"paused"|"created"|"restarting"=>false,
                _=>return None,
            };
            Some((active,count.parse::<u64>().ok()?,oom.parse::<bool>().ok()?))
        }
    }).buffer_unordered(4);
    tokio::pin!(work);
    let until = tokio::time::Instant::now() + Duration::from_secs(12);
    while let Ok(Some(row)) = tokio::time::timeout_at(until, work.next()).await {
        if let Some((running, restarts, oom)) = row {
            totals.observe(running, restarts, oom);
        }
    }
    totals
}

async fn process(item: &Deployment) -> Processes {
    if item.config.method != Method::Systemd {
        return inspect_containers(item, crate::versions::docker).await;
    }
    let mut totals = Processes {
        expected: 1,
        ..Default::default()
    };
    let name = item.config.runtime() + ".service";
    if let Ok(status) = crate::systemd::show(&name).await
        && status.get("Id") == Some(&name)
        && let Some(active) = status.get("ActiveState")
        && let Some(count) = status.get("NRestarts").and_then(|v| v.parse::<u64>().ok())
        && let Some(result) = status.get("Result")
    {
        totals.observe(active == "active", count, result == "oom-kill");
    }
    totals
}
async fn endpoint(item: &Deployment) -> Value {
    let addr = item
        .runtime
        .endpoint
        .as_deref()
        .and_then(|s| crate::routes::upstream(s).ok());
    let Some(address) = addr else {
        return entry(
            Msg("server.diagnosis.port"),
            "unknown",
            Msg("server.diagnosis.internal"),
            Some(Msg("server.diagnosis.inspect_service")),
        );
    };
    if !matches!(
        timeout(
            Duration::from_secs(3),
            tokio::net::TcpStream::connect(address)
        )
        .await,
        Ok(Ok(_))
    ) {
        return entry(
            Msg("server.diagnosis.port"),
            "failed",
            crate::language::Text {
                key: "server.diagnosis.unreachable",
                args: serde_json::json!({"port":address.port().to_string()}),
            },
            Some(Msg("server.diagnosis.check_binding")),
        );
    }
    if !item.config.health.is_empty() {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .redirect(reqwest::redirect::Policy::none())
            .build();
        if let Ok(client) = client {
            return match client
                .get(format!("http://{address}{}", item.config.health))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => entry(
                    Msg("server.diagnosis.health"),
                    "ok",
                    Text::literal(format!("HTTP {}", r.status().as_u16())),
                    None,
                ),
                Ok(r) => entry(
                    Msg("server.diagnosis.health"),
                    "failed",
                    Text::literal(format!("HTTP {}", r.status().as_u16())),
                    Some(Msg("server.diagnosis.check_path")),
                ),
                Err(_) => entry(
                    Msg("server.diagnosis.health"),
                    "failed",
                    Msg("server.diagnosis.no_http"),
                    Some(Msg("server.diagnosis.check_route")),
                ),
            };
        }
    }
    entry(
        Msg("server.diagnosis.port"),
        "ok",
        crate::language::Text {
            key: "server.diagnosis.available",
            args: serde_json::json!({"port":address.port().to_string()}),
        },
        None,
    )
}
async fn web(root: &Path, item: &Deployment, domain: &str) -> Vec<Value> {
    let mut list = Vec::new();
    let route = crate::routes::list(root)
        .ok()
        .and_then(|mut t| t.remove(domain));
    let mode = crate::gateway::engine(root).ok();
    let route_ok = route.as_ref().is_some_and(|r| {
        r.enabled
            && r.instance == item.config.id()
            && !r.external
            && (r.redirect_to.is_some()
                || item
                    .runtime
                    .endpoint
                    .as_ref()
                    .is_some_and(|e| *e == r.target))
    });
    let ready =
        mode.is_some_and(|m| m != crate::gateway::Engine::None && crate::gateway::running(m));
    if mode.is_none() {
        list.push(entry(
            Msg("server.diagnosis.proxy"),
            "unknown",
            Msg("server.diagnosis.no_mode"),
            Some(Msg("server.diagnosis.network")),
        ))
    } else if !ready || !route_ok {
        list.push(entry(
            Msg("server.diagnosis.proxy"),
            "failed",
            crate::language::Text {
                key: "server.diagnosis.no_route",
                args: serde_json::json!({"domain":domain}),
            },
            Some(Msg("server.diagnosis.proxy_link")),
        ))
    } else if let Some(engine) = mode {
        list.push(entry(
            Msg("server.diagnosis.proxy"),
            "ok",
            Text::literal(format!("{} · {domain}", engine.as_str())),
            None,
        ));
    }
    if domain.ends_with(".test") || domain.ends_with(".local") {
        list.push(entry(
            Msg("server.diagnosis.address"),
            "unknown",
            Msg("server.diagnosis.local"),
            Some(Msg("server.diagnosis.local_help")),
        ));
        return list;
    }
    match observation::addresses(domain, 443).await {
        Err(error) => list.push(entry(
            Msg("server.diagnosis.dns"),
            "failed",
            observation::dns_error(&error),
            Some(Msg("server.diagnosis.dns_help")),
        )),
        Ok(ips) => {
            let ip = crate::install::local_ip().filter(|v| observation::public(*v));
            list.push(dns(domain, &ips, ip));
            if let Some(selected) = ip.filter(|addr| ips.contains(addr)) {
                let result = timeout(
                    Duration::from_secs(6),
                    observation::tls(domain, (selected, 443).into()),
                )
                .await;
                list.push(if matches!(result, Ok(Ok(()))) {
                    entry(
                        Msg("server.diagnosis.tls"),
                        "ok",
                        Msg("server.diagnosis.valid"),
                        None,
                    )
                } else {
                    entry(
                        Msg("server.diagnosis.tls"),
                        "failed",
                        Msg("server.diagnosis.tls_failed"),
                        Some(Msg("server.diagnosis.tls_help")),
                    )
                });
            } else {
                list.push(entry(
                    Msg("server.diagnosis.tls"),
                    "unknown",
                    Msg("server.diagnosis.no_certificate"),
                    Some(Msg("server.diagnosis.observer")),
                ));
            }
        }
    }
    list
}
fn process_rows(process: &Processes) -> Vec<Value> {
    let running = process.running();
    let restarts = process.restarts;
    let mut rows = vec![match running {
        Some(true) => entry(
            Msg("server.diagnosis.process"),
            "ok",
            Msg("server.diagnosis.running"),
            None,
        ),
        Some(false) => entry(
            Msg("server.diagnosis.process"),
            "failed",
            Msg("server.diagnosis.stopped"),
            Some(Msg("server.diagnosis.inspect_log")),
        ),
        None => entry(
            Msg("server.diagnosis.process"),
            "unknown",
            Msg("server.diagnosis.unconfirmed"),
            Some(Msg("server.diagnosis.node")),
        ),
    }];
    if process.expected > 0 && process.inspected == process.expected {
        rows.push(entry(
            Msg("server.diagnosis.restarts"),
            if restarts > 0 { "warning" } else { "ok" },
            crate::language::Text {
                key: "server.diagnosis.restart_count",
                args: serde_json::json!({"restarts":restarts}),
            },
            if restarts > 0 {
                Some(Msg("server.diagnosis.restart_help"))
            } else {
                None
            },
        ));
    } else {
        let mut detail = Text {
            key: "server.diagnosis.partial",
            args: json!({"checked":process.inspected,"total":process.expected}),
        };
        if restarts > 0 {
            detail.key = "server.diagnosis.partial_min";
            detail.args["restarts"] = json!(restarts);
        }
        rows.push(entry(
            Msg("server.diagnosis.restarts"),
            "unknown",
            detail,
            Some(Msg("server.diagnosis.restart_refresh")),
        ));
    }
    if process.oom {
        rows.push(entry(
            Msg("server.diagnosis.memory"),
            "failed",
            Msg("server.diagnosis.oom"),
            Some(Msg("server.diagnosis.limit")),
        ));
    }
    rows
}
// Existing upstream log markers, independent of the viewer language.
// Only return the aggregate. Never store raw samples in presentation data.
fn error_lines(raw: &[u8]) -> u32 {
    String::from_utf8_lossy(raw)
        .lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            lower.split(|c: char| !c.is_alphabetic()).any(|word| {
                matches!(
                    word,
                    "panic" | "error" | "exception" | "fatal" | "failed" | "ошибка"
                )
            })
        })
        .count() as u32
}

/// Inspect at most the last 100 lines per source. Only an aggregate count
/// crosses the executor socket. Neither raw logs nor snippets enter the audit.
async fn recent_errors(item: &Deployment) -> Result<u32> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let mut total = 0;
    for target in item.runtime.targets.iter().take(6) {
        let Some((kind, name)) = target.split_once(':') else {
            continue;
        };
        let mut cmd = if kind == "systemd" {
            crate::util::ident(name)?;
            let mut c = program("/usr/bin/journalctl");
            c.args([
                "--no-pager",
                "-q",
                "--since=-15min",
                "-u",
                name,
                "-n",
                "100",
                "--output=cat",
            ]);
            c
        } else if kind == "docker" {
            crate::util::docker_name(name)?;
            let mut c = program("/usr/bin/docker");
            c.args(["logs", "--since=15m", "--tail=100", name]);
            c
        } else {
            continue;
        };
        let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or(crate::language::Msg("server.automation.no_log"))?
            .take(65537);
        let mut stderr = child
            .stderr
            .take()
            .ok_or(crate::language::Msg("server.automation.error_log"))?
            .take(65537);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        tokio::try_join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))?;
        ensure!(
            out.len() <= 65536 && err.len() <= 65536 && child.wait().await?.success(),
            crate::language::Msg("server.automation.partial")
        );
        for raw in [out, err] {
            total += error_lines(&raw);
        }
    }
    Ok(total)
}
fn log_count(count: u32) -> Value {
    entry(
        Msg("server.diagnosis.logs"),
        if count > 0 { "warning" } else { "ok" },
        Text {
            key: "server.diagnosis.log_count",
            args: json!({"count":count}),
        },
        (count > 0).then_some(Msg("server.diagnosis.logs_help")),
    )
}

pub async fn executor(root: &Path, id: &str) -> Result<Value> {
    let mut item = runtime::active(root, id)?;
    let process = process(&item).await;
    let active = process.running();
    let mut rows = process_rows(&process);
    if active.is_some() && !item.runtime.targets.is_empty() {
        rows.push(
            match timeout(Duration::from_secs(8), recent_errors(&item)).await {
                Ok(Ok(n)) => log_count(n),
                _ => entry(
                    Msg("server.diagnosis.logs"),
                    "unknown",
                    Msg("server.diagnosis.logs_missing"),
                    Some(Msg("server.diagnosis.open_logs")),
                ),
            },
        );
    }
    if active == Some(true) && item.config.port > 0 {
        if item.config.method != Method::Systemd
            && crate::containers::resolve_endpoints(&mut item)
                .await
                .is_err()
        {
            rows.push(entry(
                Msg("server.diagnosis.port"),
                "unknown",
                Msg("server.diagnosis.no_container"),
                Some(Msg("server.diagnosis.docker")),
            ));
        } else {
            rows.push(endpoint(&item).await);
        }
    }
    for domain in item.config.domains.iter().take(2) {
        rows.extend(web(root, &item, domain).await);
    }
    if item.config.domains.len() > 2 {
        rows.push(entry(
            Msg("server.diagnosis.domains"),
            "unknown",
            Msg("server.diagnosis.first_two"),
            Some(Msg("server.diagnosis.other_domains")),
        ));
    }
    Ok(json!({"items":rows,"release":item.runtime.release}))
}

pub async fn diagnose(node: &Node, data: &Value) -> Result<Value> {
    let id = text(data, "id")?;
    let item = node.deployment(id).await?;
    let mut list = if node.broker.enabled() {
        let mut reply = node.broker.run(Task::Diagnosis { id: id.into() }).await?;
        ensure!(
            reply["release"] == item.runtime.release,
            crate::language::Msg("server.automation.version_drift")
        );
        std::mem::take(
            reply["items"]
                .as_array_mut()
                .ok_or(crate::language::Msg("server.automation.diagnostics"))?,
        )
    } else {
        process_rows(&Processes::default())
    };
    let snapshot = node.metrics.latest.borrow().clone();
    if snapshot.ts > 0 && now() - snapshot.ts < 90 {
        if snapshot.host.capacity > 0
            && (snapshot.free < 200 * 1024 * 1024 || snapshot.free < snapshot.host.capacity / 25)
        {
            list.push(entry(
                Msg("server.diagnosis.disk"),
                "warning",
                Msg("server.diagnosis.space"),
                Some(Msg("server.diagnosis.space_help")),
            ));
        }
        if snapshot.host.total > 0
            && snapshot
                .usage
                .ram
                .is_some_and(|used| used > snapshot.host.total * 95 / 100)
        {
            list.push(entry(
                Msg("server.diagnosis.memory"),
                "warning",
                Msg("server.diagnosis.usage"),
                Some(Msg("server.diagnosis.usage_help")),
            ));
        }
    } else {
        list.push(entry(
            Msg("server.diagnosis.resources"),
            "unknown",
            Msg("server.diagnosis.stale"),
            Some(Msg("server.diagnosis.server")),
        ));
    }
    let events = node.db.event_list(None, Some(id.into()), 100, None).await?;
    let failed = events
        .iter()
        .filter(|e| e["outcome"] == "failed" && e["ts"].as_i64().is_some_and(|t| t >= now() - 3600))
        .count();
    list.push(entry(
        Msg("server.diagnosis.events"),
        if failed == 0 { "ok" } else { "warning" },
        crate::language::Text {
            key: "server.diagnosis.failures",
            args: serde_json::json!({"count":failed}),
        },
        if failed == 0 {
            None
        } else {
            Some(Msg("server.diagnosis.history"))
        },
    ));
    let latest = events
        .iter()
        .find(|e| {
            matches!(field(e, "kind"), "deploy" | "project" | "domain") && e["outcome"] == "done"
        })
        .and_then(|e| e["ts"].as_i64())
        .unwrap_or(item.runtime.changed);
    let series = item
        .runtime
        .primary
        .or_else(|| item.runtime.targets.first().cloned())
        .unwrap_or_default();
    if !series.is_empty() && latest > 0 {
        let change=node.db.run(move|c|{
            let average=|from:i64,to:i64|->rusqlite::Result<(i64,Option<f64>,Option<f64>)>{
                c.query_row("SELECT count(*),avg(cpu),avg(ram) FROM samples WHERE series=?1 AND resolution=60 AND ts>=?2 AND ts<?3",
                    rusqlite::params![series,from,to],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
            };
            let (n,cpu,ram)=average(latest-900,latest)?;
            let (m,cpu_after,ram_after)=average(latest,latest.saturating_add(900))?;
            if n<3||m<3{return Ok(None)}
            let spike=cpu.zip(cpu_after).is_some_and(|(a,b)|b>a+30.0)||
                ram.zip(ram_after).is_some_and(|(a,b)|b>a*1.5 && b-a>128.0*1024.0*1024.0);
            Ok(Some(spike))
        }).await?;
        list.push(match change {
            Some(true) => entry(
                Msg("server.diagnosis.after"),
                "warning",
                Msg("server.diagnosis.spike"),
                Some(Msg("server.diagnosis.compare")),
            ),
            Some(false) => entry(
                Msg("server.diagnosis.after"),
                "ok",
                Msg("server.diagnosis.stable"),
                None,
            ),
            None => entry(
                Msg("server.diagnosis.after"),
                "unknown",
                Msg("server.diagnosis.short"),
                Some(Msg("server.diagnosis.later")),
            ),
        });
    }
    let settings = node
        .requests
        .call(&node.db, &node.broker, "access-log-settings", json!({}))
        .await
        .unwrap_or_default();
    let policy = &settings["settings"];
    let recorded = policy["enabled"] == true && policy["proxy"] == true;
    Ok(
        json!({"id":id,"checked":now(),"changed":latest,"access_log":recorded,"items":list,
        "type":if item.config.port==0{"worker"}else{"web"}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    #[tokio::test]
    async fn stopped_oom_and_missing_containers_do_not_hide_sibling_restarts() -> Result<()> {
        let mut item: Deployment = serde_json::from_value(
            json!({"config":{"method":"compose","service":"web","project":"app","instance":"prod","source":"app.yaml"},
            "runtime":{"release":"a".repeat(32),"running":true,"changed":1,"revision":"","targets":[]}}),
        )?;
        item.runtime.targets = (0..18).map(|id| format!("docker:service{id}")).collect();
        let owner = item.config.runtime();
        let inspect = async |args: &[&str], _: u64| -> Result<String> {
            let selected = args.last().context("missing target")?;
            let release = "a".repeat(12);
            let metrics = match *selected {
                "service16" => "exited|0|true",
                "service17" => "running|3|false",
                "missing" => anyhow::bail!("removed"),
                "other" => return Ok(format!("/{selected}|foreign|{release}|running|42|false")),
                _ => "running|0|false",
            };
            Ok(format!("/{selected}|{owner}|{release}|{metrics}"))
        };
        let report = inspect_containers(&item, &inspect).await;
        assert_eq!(report.running(), Some(false));
        assert_eq!(report.inspected, 18);
        let rows = process_rows(&report);
        assert!(rows.iter().any(|r| r["area"] == "Memory"
            && r["labels"]["area"]["key"] == "server.diagnosis.memory"
            && r["status"] == "failed"));
        assert_eq!(rows[1]["status"], "warning");
        assert_eq!(report.restarts, 3);
        item.runtime
            .targets
            .extend(["docker:missing".into(), "docker:other".into()]);
        let partial = inspect_containers(&item, &inspect).await;
        assert_eq!(partial.running(), Some(false));
        assert!(partial.oom);
        let rows = process_rows(&partial);
        assert_eq!(rows[1]["status"], "unknown");
        for (tag, count, minimum) in [
            ("en", "18 of 20", "at least 3"),
            ("ru", "18 из 20", "не менее 3"),
            ("de", "18 von 20", "mindestens 3"),
        ] {
            let mut view = json!({"items":rows,"release":item.runtime.release});
            crate::language::resolve("panel", tag)
                .scope(async { present(&mut view) })
                .await;
            let translated = &view["items"][1];
            assert!(field(translated, "detail").contains(count));
            assert!(field(translated, "detail").contains(minimum));
            assert_eq!(translated["labels"], rows[1]["labels"]);
            assert_eq!(translated["status"], "unknown");
            assert_eq!(view["release"], item.runtime.release);
            assert!(!view.to_string().contains("L-"));
        }
        item.runtime.targets = vec!["docker:missing".into()];
        let missing = inspect_containers(&item, &inspect).await;
        assert!(missing.running().is_none());
        assert_eq!(process_rows(&missing)[1]["status"], "unknown");
        Ok(())
    }

    #[tokio::test]
    async fn legacy_diagnosis_keeps_only_the_original_public_evidence() {
        let mut view = json!({"id":"shop:prod","checked":123,"access_log":false,
          "items":[{"area":"DNS","status":"unknown","detail":"legacy format","next":"",
          "labels":{"detail":{"key":"server.secret.future","args":{"secret":"private"}},"token":"not-public"}}]});
        crate::language::resolve("panel", "de")
            .scope(async { present(&mut view) })
            .await;
        assert_eq!(
            view["items"][0]["labels"]["detail"]["args"]["text"],
            "legacy format"
        );
        assert_eq!(view["items"][0]["status"], "unknown");
        assert_eq!(view["items"][0]["next"], "");
        assert_eq!(view["checked"], 123);
        assert_eq!(view["access_log"], false);
        for value in ["private", "not-public", "secret.future", "L-"] {
            assert!(!view.to_string().contains(value));
        }
    }

    #[tokio::test]
    async fn private_log_fragments_do_not_cross_the_executor_or_language_boundary() {
        let raw =
            "ERROR Authorization: Bearer synthetic-secret\ninfo ok\nошибка Name=private-name\n";
        let count = error_lines(raw.as_bytes());
        assert_eq!(count, 2);
        let source = json!({"items":[log_count(count)]});
        for (tag, marker) in [
            ("en", "error indicators"),
            ("ru", "признаками ошибок"),
            ("de", "Fehlerhinweisen"),
        ] {
            let mut view = source.clone();
            crate::language::resolve("panel", tag)
                .scope(async { present(&mut view) })
                .await;
            let row = &view["items"][0];
            assert_eq!(row["status"], "warning");
            assert_eq!(row["labels"]["detail"]["args"], json!({"count":2}));
            assert!(field(row, "detail").contains(marker));
            assert!(
                !view.to_string().contains("synthetic-secret")
                    && !view.to_string().contains("private-name")
            );
        }
    }

    #[test]
    fn dns_and_process_are_independent_and_workers_have_no_http_failure() -> Result<()> {
        let rows = process_rows(&Processes {
            expected: 1,
            inspected: 1,
            ..Default::default()
        });
        assert!(rows.iter().all(|r| r["status"] == "ok"));
        assert!(!rows.iter().any(|r| field(r, "detail").contains("HTTP")));
        let bad = dns(
            "example.org",
            &["1.1.1.1".parse()?],
            Some("8.8.8.8".parse()?),
        );
        assert_eq!(bad["status"], "warning");
        assert_eq!(rows[0]["status"], "ok");
        assert_eq!(process_rows(&Processes::default())[0]["status"], "unknown");
        Ok(())
    }
}
