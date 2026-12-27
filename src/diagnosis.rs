//! Evidence only. A missing measurement is never presented as the cause.
use crate::{
    broker::{Task, output, program},
    deploy::{Deployment, Method},
    node::Node,
    now, observation, runtime,
    util::{field, text},
};
use anyhow::{Context, Result, ensure};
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

async fn process(item: &Deployment) -> Result<(bool, u64, bool)> {
    if item.config.method == Method::Systemd {
        let unit = item.config.runtime() + ".service";
        let raw = output(
            program("/usr/bin/systemctl").args([
                "show",
                "--no-pager",
                "-p",
                "ActiveState,NRestarts,Result",
                &unit,
            ]),
            10,
            4096,
        )
        .await?;
        let body = std::str::from_utf8(&raw)?;
        let get = |key: &str| body.lines().find_map(|s| s.strip_prefix(key)).unwrap_or("");
        Ok((
            get("ActiveState=") == "active",
            get("NRestarts=").parse().unwrap_or_default(),
            get("Result=") == "oom-kill",
        ))
    } else {
        let mut count = 0_u64;
        let mut oom = false;
        let active = crate::containers::running(item).await?;
        if active {
            for id in item.runtime.targets.iter().take(16) {
                let container =
                    crate::util::ident(id.strip_prefix("docker:").context("Ожидался контейнер")?)?;
                let row = crate::versions::docker(
                    &[
                        "inspect",
                        "--format",
                        "{{.RestartCount}} {{.State.OOMKilled}}",
                        container,
                    ],
                    6,
                )
                .await?;
                if let Some((n, flag)) = row.split_once(' ') {
                    count = count.saturating_add(n.parse().unwrap_or_default());
                    oom |= flag == "true";
                }
            }
        }
        Ok((active, count, oom))
    }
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
fn process_rows(running: Option<bool>, restarts: u64, oom: bool) -> Vec<Value> {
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
    if running.is_some() {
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
    }
    if oom {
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
        crate::util::ident(name)?;
        let mut cmd = if kind == "systemd" {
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
            let mut c = program("/usr/bin/docker");
            c.args(["logs", "--since=15m", "--tail=100", name]);
            c
        } else {
            continue;
        };
        let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut stdout = child.stdout.take().context("Нет журнала")?.take(65537);
        let mut stderr = child
            .stderr
            .take()
            .context("Нет журнала ошибок")?
            .take(65537);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        tokio::try_join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))?;
        ensure!(
            out.len() <= 65536 && err.len() <= 65536 && child.wait().await?.success(),
            "Нет полного ответа журнала"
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
    let (active, count, oom) = process(&item)
        .await
        .map(|(ok, n, m)| (Some(ok), n, m))
        .unwrap_or_default();
    let mut rows = process_rows(active, count, oom);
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
            "Инстанс сменил версию. Повторите проверку"
        );
        std::mem::take(
            reply["items"]
                .as_array_mut()
                .context("Нет результатов диагностики")?,
        )
    } else {
        process_rows(None, 0, false)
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
    #[test]
    fn dns_and_process_are_independent_and_workers_have_no_http_failure() -> Result<()> {
        let rows = process_rows(Some(true), 0, false);
        assert!(rows.iter().all(|r| r["status"] == "ok"));
        assert!(!rows.iter().any(|r| field(r, "detail").contains("HTTP")));
        let bad = dns(
            "example.org",
            &["1.1.1.1".parse()?],
            Some("8.8.8.8".parse()?),
        );
        assert_eq!(bad["status"], "warning");
        assert_eq!(rows[0]["status"], "ok");
        assert_eq!(process_rows(None, 0, false)[0]["status"], "unknown");
        Ok(())
    }
}
