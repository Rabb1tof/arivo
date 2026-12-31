//! Evidence only. A missing measurement is never presented as the cause.
use crate::{
    broker::{Task, program},
    deploy::{Deployment, Method},
    node::Node,
    now, observation, runtime,
    util::{field, text},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{net::IpAddr, path::Path, time::Duration};
use tokio::time::timeout;

fn entry(area: &str, status: &str, detail: &str, next: &str) -> Value {
    json!({"area":area,"status":status,"detail":detail,"next":next})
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
            "DNS",
            "warning",
            &format!("{domain} → {ips}. Адрес сервера {ip} отсутствует в ответе."),
            "Сверьте A и AAAA. Если перед сервером стоит внешний прокси или CDN, проверьте его назначение.",
        )
    } else {
        entry("DNS", "ok", &format!("{domain} → {ips}"), "")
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
            "Порт приложения",
            "unknown",
            "Внутренний адрес не определён",
            "Проверьте выбранный сервис и его порт.",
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
            "Порт приложения",
            "failed",
            &format!("Нет соединения на внутреннем порту {}", address.port()),
            "Проверьте порт и адрес, который слушает приложение.",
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
                    "Проверка приложения",
                    "ok",
                    &format!("HTTP {}", r.status().as_u16()),
                    "",
                ),
                Ok(r) => entry(
                    "Проверка приложения",
                    "failed",
                    &format!("HTTP {}", r.status().as_u16()),
                    "Проверьте путь проверки и журнал приложения.",
                ),
                Err(_) => entry(
                    "Проверка приложения",
                    "failed",
                    "Внутренний HTTP не отвечает",
                    "Проверьте маршрут и время запуска приложения.",
                ),
            };
        }
    }
    entry(
        "Порт приложения",
        "ok",
        &format!("TCP {} доступен с сервера", address.port()),
        "",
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
            "Прокси",
            "unknown",
            "Режим прокси недоступен",
            "Откройте настройки сети.",
        ))
    } else if !ready || !route_ok {
        list.push(entry(
            "Прокси",
            "failed",
            &format!("Нет активного маршрута к инстансу · {domain}"),
            "Проверьте раздел «Сеть → Прокси» и привязку домена.",
        ))
    } else if let Some(engine) = mode {
        list.push(entry(
            "Прокси",
            "ok",
            &format!("{} · {domain}", engine.as_str()),
            "",
        ));
    }
    if domain.ends_with(".test") || domain.ends_with(".local") {
        list.push(entry(
            "Адрес",
            "unknown",
            "Локальный домен. Публичный DNS и TLS не проверялись.",
            "Проверьте разрешение имени на устройстве клиента.",
        ));
        return list;
    }
    match observation::addresses(domain, 443).await {
        Err(e) => list.push(entry(
            "DNS",
            "failed",
            &e.to_string(),
            "Сверьте записи и доступность DNS с этого сервера.",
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
                        "TLS",
                        "ok",
                        "Имя и сертификат подтверждены на порту 443",
                        "",
                    )
                } else {
                    entry(
                        "TLS",
                        "failed",
                        "Соединение TLS с сервером не установлено",
                        "Проверьте сертификат и доступ к TCP 443 с этого узла.",
                    )
                });
            } else {
                list.push(entry(
                    "TLS",
                    "unknown",
                    "Адрес не подтверждён как локальный публичный IP. Сертификат не проверялся.",
                    "Сверьте внешний прокси или добавьте наблюдателя.",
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
        Some(true) => entry("Процесс", "ok", "Приложение запущено", ""),
        Some(false) => entry(
            "Процесс",
            "failed",
            "Служба или контейнер остановлены",
            "Проверьте журнал запуска и причину остановки.",
        ),
        None => entry(
            "Процесс",
            "unknown",
            "Исполнитель не подтвердил состояние",
            "Проверьте связь с узлом.",
        ),
    }];
    if process.expected > 0 && process.inspected == process.expected {
        rows.push(entry(
            "Перезапуски",
            if restarts > 0 { "warning" } else { "ok" },
            &format!("По счётчикам текущего процесса · {restarts}"),
            if restarts > 0 {
                "Проверьте журнал завершений и политику перезапуска."
            } else {
                ""
            },
        ));
    } else {
        let known = if restarts > 0 {
            format!(". Подтверждено не менее {restarts}")
        } else {
            String::new()
        };
        rows.push(entry(
            "Перезапуски",
            "unknown",
            &format!(
                "Полного счётчика нет. Проверено целей · {} из {}{known}",
                process.inspected, process.expected
            ),
            "Обновите список контейнеров и проверьте доступность исполнителя.",
        ));
    }
    if process.oom {
        rows.push(entry(
            "Память",
            "failed",
            "Система сообщила о завершении из-за нехватки памяти",
            "Проверьте лимит инстанса и потребление памяти.",
        ));
    }
    rows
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
            total += String::from_utf8_lossy(&raw)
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
                .count() as u32;
        }
    }
    Ok(total)
}
pub async fn executor(root: &Path, id: &str) -> Result<Value> {
    let mut item = runtime::active(root, id)?;
    let process = process(&item).await;
    let active = process.running();
    let mut rows = process_rows(&process);
    if active.is_some() && !item.runtime.targets.is_empty() {
        rows.push(match timeout(Duration::from_secs(8),recent_errors(&item)).await{
            Ok(Ok(n))=>entry("Журнал за 15 минут",if n>0{"warning"}else{"ok"},&format!("Строк с признаками ошибок · {n}. До 100 последних строк на службу, до шести служб."),if n>0{"Откройте логи и проверьте контекст."}else{""}),
            _=>entry("Журнал за 15 минут","unknown","Нет полного ответа от источника логов","Откройте журнал службы вручную."),
        });
    }
    if active == Some(true) && item.config.port > 0 {
        if item.config.method != Method::Systemd
            && crate::containers::resolve_endpoints(&mut item)
                .await
                .is_err()
        {
            rows.push(entry(
                "Порт приложения",
                "unknown",
                "Не удалось подтвердить адрес контейнера",
                "Проверьте состав приложения и сеть Docker.",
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
            "Домены",
            "unknown",
            "Проверены первые два адреса",
            "Проверьте остальные домены в разделе «Сеть».",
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
                "Диск",
                "warning",
                "Осталось менее 4% или 200 МиБ на диске",
                "Откройте «Диски и очистка» и проверьте крупные каталоги.",
            ));
        }
        if snapshot.host.total > 0
            && snapshot
                .usage
                .ram
                .is_some_and(|used| used > snapshot.host.total * 95 / 100)
        {
            list.push(entry(
                "Память",
                "warning",
                "Занято более 95% памяти сервера",
                "Сопоставьте график с потреблением отдельных служб.",
            ));
        }
    } else {
        list.push(entry(
            "Ресурсы",
            "unknown",
            "Свежий снимок ресурсов недоступен",
            "Проверьте связь с сервером.",
        ));
    }
    let events = node.db.event_list(None, Some(id.into()), 100, None).await?;
    let failed = events
        .iter()
        .filter(|e| e["outcome"] == "failed" && e["ts"].as_i64().is_some_and(|t| t >= now() - 3600))
        .count();
    list.push(entry(
        "События",
        if failed == 0 { "ok" } else { "warning" },
        &format!("Ошибок действий Arivo за последний час среди последних 100 записей · {failed}"),
        if failed == 0 {
            ""
        } else {
            "Откройте историю изменений инстанса."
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
        list.push(match change{
            Some(true)=>entry("После изменения","warning","В первые 15 минут выросла средняя нагрузка CPU или память. Причинная связь не установлена.","Сравните метрики и события вокруг изменения."),
            Some(false)=>entry("После изменения","ok","Заметного роста CPU и памяти в 15-минутных интервалах не обнаружено.",""),
            None=>entry("После изменения","unknown","Недостаточно сохранённых измерений до или после изменения.","Повторите после накопления истории."),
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
        assert!(
            rows.iter()
                .any(|r| r["area"] == "Память" && r["status"] == "failed")
        );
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
        assert!(field(&rows[1], "detail").contains("18 из 20"));
        assert!(field(&rows[1], "detail").contains("не менее 3"));
        item.runtime.targets = vec!["docker:missing".into()];
        let missing = inspect_containers(&item, &inspect).await;
        assert!(missing.running().is_none());
        assert_eq!(process_rows(&missing)[1]["status"], "unknown");
        Ok(())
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
