//! Consume the engine's bounded event history during inventory refresh.
//! Keep normalized transitions in the existing journal. No second log stream.
use crate::{
    broker::{Task, output, program},
    language::{Msg, Text},
    now,
    services::Service,
    store::{self, Store},
    util::{digest, docker_name, field},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const CURSOR: &str = "docker-events-cursor";
pub(crate) const EPISODES: &str = "docker-episodes:local";
const FORMAT: &str = r#"[{{.TimeNano}},{{json .Actor.ID}},{{json .Action}},{{json (index .Actor.Attributes "name")}},{{json (index .Actor.Attributes "exitCode")}}]"#;

#[derive(Clone, Serialize, Deserialize)]
struct Change {
    ns: i64,
    hash: String,
    action: String,
    name: String,
    exit: Option<i32>,
}
impl Change {
    fn parse(line: &[u8]) -> Option<Self> {
        let (ns, hash, action, name, code): (i64, String, String, String, String) =
            serde_json::from_slice(line).ok()?;
        if !crate::docker_inventory::valid_id(&hash) || docker_name(&name).is_err() || ns <= 0 {
            return None;
        }
        let row = Self {
            ns,
            hash,
            action,
            name,
            exit: code.parse().ok(),
        };
        row.title()?;
        Some(row)
    }
    fn title(&self) -> Option<Msg> {
        Some(match self.action.as_str() {
            "create" => Msg("server.docker_event.create"),
            "start" => Msg("server.docker_event.start"),
            "restart" => Msg("server.docker_event.restart"),
            "stop" => Msg("server.docker_event.stop"),
            "die" => Msg("server.docker_event.die"),
            "oom" => Msg("server.docker_event.oom"),
            "destroy" => Msg("server.docker_event.destroy"),
            "health_status: unhealthy" => Msg("server.docker_event.unhealthy"),
            "health_status: healthy" => Msg("server.docker_event.healthy"),
            _ => return None,
        })
    }
    fn key(&self) -> String {
        digest(format!("{}:{}:{}", self.hash, self.ns, self.action))
    }
}
pub(crate) async fn collect(since: i64) -> Result<Value> {
    let end = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let to = end.as_secs() as i64;
    ensure!(
        since >= to - 3605 && since <= to,
        crate::language::Msg("server.ops.observation")
    );
    let mut cmd = program("/usr/bin/docker");
    cmd.args([
        "events",
        "--filter",
        "type=container",
        "--since",
        &since.to_string(),
        "--until",
        &format!("{}.{:09}", to, end.subsec_nanos()),
        "--format",
        FORMAT,
    ]);
    for name in [
        "create",
        "start",
        "restart",
        "stop",
        "die",
        "oom",
        "destroy",
        "health_status",
    ] {
        cmd.args(["--filter", &format!("event={name}")]);
    }
    let raw = output(&mut cmd, 5, 256 * 1024).await?;
    let events = raw
        .split(|b| *b == b'\n')
        .filter_map(Change::parse)
        .take(256)
        .collect::<Vec<_>>();
    Ok(json!({"to":to,"events":events}))
}

#[derive(Default, Serialize, Deserialize)]
struct Cursor {
    checked: i64,
    missing: Option<i64>,
    seen: BTreeSet<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct Episode {
    target: String,
    hash: String,
    token: i64,
    check: String,
    first: i64,
    last: i64,
    count: u64,
    times: Vec<i64>,
    resolved: Option<i64>,
}

fn signal(
    episodes: &mut Vec<Episode>,
    target: &str,
    hash: &str,
    check: &str,
    failed: bool,
    ns: i64,
) {
    let at = ns / 1_000_000_000;
    if let Some(active) = episodes
        .iter_mut()
        .rev()
        .find(|e| e.hash == hash && e.check == check && e.resolved.is_none())
    {
        if at < active.last {
            return;
        }
        active.last = at;
        if failed {
            active.count = active.count.saturating_add(1);
            active.times.push(at);
            if active.times.len() > 64 {
                active.times.remove(0);
            }
        } else {
            active.resolved = Some(at);
        }
    } else if failed {
        episodes.push(Episode {
            target: target.into(),
            hash: hash.into(),
            token: ns,
            check: check.into(),
            first: at,
            last: at,
            count: 1,
            times: vec![at],
            resolved: None,
        });
    }
}
fn record(
    db: &rusqlite::Connection,
    target: &str,
    title: Text,
    at: i64,
    changes: Value,
) -> Result<()> {
    Store::text_writer(
        "observation",
        Some((target, "observed", "observed")),
        title,
        changes,
    )(db)?;
    db.execute("UPDATE events SET ts=?1 WHERE id=last_insert_rowid()", [at])?;
    Ok(())
}

fn ingest(
    c: &mut rusqlite::Connection,
    events: Vec<Change>,
    complete: bool,
    to: i64,
    recovered: BTreeSet<String>,
    replaced: Vec<(String, String, String)>,
) -> Result<bool> {
    let tx = c.transaction()?;
    let mut cursor = store::get::<Cursor>(&tx, CURSOR)?.unwrap_or_default();
    let prior = store::get::<Vec<Episode>>(&tx, EPISODES)?;
    let mut episodes = prior.clone().unwrap_or_default();
    if !complete || events.len() >= 256 || cursor.checked > 0 && to - cursor.checked > 3600 {
        if cursor.missing.is_none() {
            cursor.missing = Some(if cursor.checked > 0 {
                cursor.checked
            } else {
                to
            });
            record(
                &tx,
                "docker",
                Msg("server.docker_event.gap").into(),
                to,
                Value::Null,
            )?;
        }
    } else if let Some(start) = cursor.missing.take() {
        record(
            &tx,
            "docker",
            Text {
                key: "server.docker_event.restored",
                args: json!({"start":crate::util::utc_stamp(jiff::Timestamp::from_second(start)?.as_second())}),
            },
            to,
            Value::Null,
        )?;
    }
    for (name, old, new) in replaced {
        record(
            &tx,
            &name,
            Text {
                key: "server.docker_event.replacement",
                args: json!({"name":name}),
            },
            to,
            json!([{"field":"container","before":old,"after":new}]),
        )?;
    }
    if complete {
        let mut recent = BTreeSet::new();
        for row in events {
            let at = row.ns / 1_000_000_000;
            if at > to || at < cursor.checked - 1 {
                continue;
            }
            let key = row.key();
            if at >= to - 1 {
                recent.insert(key.clone());
            }
            if !cursor.seen.insert(key) {
                continue;
            }
            let Some(title) = row.title() else {
                continue;
            };
            let target = format!("docker:{}", row.name);
            // Exit codes are identifiers, not localized measurements.
            let action = title.presentation();
            let message = if let Some(code) = row.exit {
                Text {
                    key: "server.docker_event.exit",
                    args: json!({"action":action,"name":row.name,"code":code.to_string()}),
                }
            } else {
                Text {
                    key: "server.docker_event.event",
                    args: json!({"action":action,"name":row.name}),
                }
            };
            let changes = json!([{"field":"container","after":row.hash},{"field":"docker_event","after":row.ns.to_string()}]);
            record(&tx, &target, message, at, changes)?;
            match row.action.as_str() {
                "die" if row.exit.is_some() => signal(
                    &mut episodes,
                    &target,
                    &row.hash,
                    "exit",
                    row.exit != Some(0),
                    row.ns,
                ),
                "health_status: unhealthy" => {
                    signal(&mut episodes, &target, &row.hash, "health", true, row.ns)
                }
                "health_status: healthy" => {
                    signal(&mut episodes, &target, &row.hash, "health", false, row.ns)
                }
                _ => {}
            }
        }
        // A healthy Docker check and a stable process are distinct recoveries.
        for e in &mut episodes {
            if e.check == "exit"
                && e.resolved.is_none()
                && recovered.contains(&e.hash)
                && to - e.last >= 60
            {
                e.last = to;
                e.resolved = Some(to);
            }
        }
        cursor.checked = to;
        cursor.seen = recent;
    }
    episodes.retain(|e| e.last >= to - 90 * 86400);
    episodes.sort_by_key(|e| (e.resolved.is_none(), e.last));
    if episodes.len() > 64 {
        episodes.drain(..episodes.len() - 64);
    }
    store::put(&tx, CURSOR, &cursor)?;
    let changed = prior.as_ref() != Some(&episodes);
    if changed {
        store::put(&tx, EPISODES, &episodes)?;
    }
    tx.commit()?;
    Ok(changed)
}

pub(crate) fn replacements(before: &[Service], after: &[Service]) -> Vec<(String, String, String)> {
    let known = before
        .iter()
        .filter_map(|s| Some((&s.id, field(s.docker.as_ref()?, "id"))))
        .collect::<BTreeMap<_, _>>();
    after
        .iter()
        .filter_map(|s| {
            let old = *known.get(&s.id)?;
            let new = field(s.docker.as_ref()?, "id");
            (old != new).then(|| (s.id.clone(), old.into(), new.into()))
        })
        .take(64)
        .collect()
}
pub(crate) async fn observe(
    node: &crate::node::Node,
    complete: bool,
    replaced: Vec<(String, String, String)>,
    deadline: tokio::time::Instant,
) -> Result<()> {
    let cursor = node.db.load::<Cursor>(CURSOR).await?;
    let current = now();
    let (active, recovered) = {
        let items = node.services.all.read().await;
        let has_engine = items
            .iter()
            .any(|s| s.docker.as_ref().is_some_and(|d| d["engine"].is_string()));
        let stable = items
            .iter()
            .filter(|s| s.running)
            .filter_map(|s| {
                let d = s.docker.as_ref()?;
                let at = field(d, "started")
                    .parse::<jiff::Timestamp>()
                    .ok()?
                    .as_second();
                (current - at >= 60).then(|| field(d, "id").to_owned())
            })
            .collect();
        (has_engine, stable)
    };
    if !active && cursor.is_none() {
        return Ok(());
    }
    let since = cursor
        .map_or(current - 120, |c| c.checked - 1)
        .clamp(current - 3600, current);
    // Bound the read, including the IPC handshake. Once ingestion starts,
    // let the database transaction and its revision finish together.
    let response = if complete && tokio::time::Instant::now() < deadline {
        tokio::time::timeout_at(deadline, node.broker.run(Task::DockerEvents { since }))
            .await
            .ok()
            .and_then(Result::ok)
    } else {
        None
    };
    let (events, to, ok) = if let Some(mut response) = response {
        (
            serde_json::from_value(response["events"].take())?,
            response["to"].as_i64().unwrap_or(current),
            true,
        )
    } else {
        (vec![], current, false)
    };
    // Inventory is already visible. Publish the episode revision only after
    // the transaction commits and while the same database lock is still held.
    let version = node.services.episode_version.clone();
    node.db
        .finish_write(move |db| {
            if ingest(db, events, ok, to, recovered, replaced)? {
                version.fetch_add(1, std::sync::atomic::Ordering::Release);
            }
            Ok(())
        })
        .await
}

pub(crate) fn notices(
    db: &rusqlite::Connection,
    owner: bool,
    member: Option<&crate::auth::members::Member>,
) -> Result<Vec<Value>> {
    let mut query=db.prepare_cached("SELECT substr(k,17),v FROM kv WHERE k GLOB 'docker-episodes:*' AND (k='docker-episodes:local' OR EXISTS(SELECT 1 FROM kv n WHERE n.k='device:'||substr(kv.k,17)))")?;
    let mut rows = query.query([])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let node: String = row.get(0)?;
        let entries: Vec<Episode> = serde_json::from_str(&row.get::<_, String>(1)?)?;
        for e in entries.into_iter().rev().take(64) {
            if !owner
                && !member.is_some_and(|m| {
                    m.assignments()
                        .any(|(_, p)| p.metric_visible(&node, &e.target))
                })
            {
                continue;
            }
            let title = Text {
                key: if e.check == "exit" {
                    "server.docker_event.exit_alert"
                } else {
                    "server.docker_event.health_alert"
                },
                args: json!({"target":e.target}),
            };
            let id = digest(format!("{node}:{}:{}:{}", e.hash, e.check, e.token));
            result.push(json!({"id":format!("docker-{id}-{}-{}",e.count,e.resolved.is_some()),"node":node,"target":e.target,
                "container":e.hash,"title":title.english(),"presentation":title,"kind":"alert","state":"info","destination":"workload",
                "created":e.last,"first":e.first,"times":e.times,"repeats":e.count,"resolved":e.resolved}));
        }
    }
    result.sort_by_key(|r| std::cmp::Reverse(r["created"].as_i64()));
    result.truncate(64);
    Ok(result)
}
pub(crate) fn import_writer(
    node: &str,
    payload: &[u8],
    stopped: tokio::sync::watch::Receiver<bool>,
) -> Result<impl FnOnce(&mut rusqlite::Connection) -> Result<()> + Send + 'static + use<>> {
    ensure!(
        payload.len() <= 128 * 1024 && uuid::Uuid::parse_str(node).is_ok(),
        crate::language::Msg("server.ops.invalid_node")
    );
    let rows: Vec<Episode> = serde_json::from_slice(payload)?;
    ensure!(
        rows.len() <= 64
            && rows.iter().all(|e| {
                e.target
                    .strip_prefix("docker:")
                    .is_some_and(|n| docker_name(n).is_ok())
                    && crate::docker_inventory::valid_id(&e.hash)
                    && matches!(e.check.as_str(), "exit" | "health")
                    && e.times.len() <= 64
                    && e.count > 0
                    && e.first > 0
                    && e.last >= e.first
                    && e.last <= now() + 600
            }),
        crate::language::Msg("server.ops.state_report")
    );
    let key = format!("docker-episodes:{node}");
    Ok(move |db: &mut rusqlite::Connection| {
        // The session may have been replaced while this write was queued.
        // Check under the store lock, which also serializes the new session's writes.
        if *stopped.borrow() {
            return Ok(());
        }
        store::put(db, &key, &rows)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(ns: i64, action: &str, hash: &str) -> Change {
        Change {
            ns,
            hash: hash.into(),
            action: action.into(),
            name: "worker".into(),
            exit: Some(137),
        }
    }
    #[tokio::test]
    async fn episodes_and_exact_events_survive_replay_restart_and_disconnect() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("test.db");
        let at = now() - 60;
        let ns = at * 1_000_000_000;
        let hash = "a".repeat(64);
        let db = Store::open(&path)?;
        let log = (0..8)
            .map(|i| event(ns + i, "die", &hash))
            .collect::<Vec<_>>();
        let mut batch = log.clone();
        batch.extend([
            event(ns + 20, "restart", &hash),
            event(ns + 21, "restart", &hash),
        ]);
        db.run(move |c| ingest(c, batch, true, at, BTreeSet::new(), vec![]))
            .await?;
        drop(db);
        let db = Store::open(&path)?;
        let first=db.run(move|c|{
            assert!(!ingest(c,log,true,at,BTreeSet::new(),vec![])?);
            ingest(c,vec![],false,at+1,BTreeSet::new(),vec![])?;
            assert_eq!(c.query_row("SELECT COUNT(*) FROM event_text WHERE json_extract(meta,'$.presentation.args.action.key')='server.docker_event.restart'",[],|r|r.get::<_,i64>(0))?,2);
            assert_eq!(c.query_row("SELECT COUNT(*) FROM events WHERE actor='observed' AND target='docker:worker' AND login IS NULL",[],|r|r.get::<_,i64>(0))?,10);
            notices(c,true,None)
        }).await?;
        assert_eq!(first.len(), 1);
        assert_eq!(
            first[0]["presentation"]["key"],
            "server.docker_event.exit_alert"
        );
        assert_eq!(first[0]["presentation"]["args"]["target"], "docker:worker");
        assert_eq!(first[0]["repeats"], 8);
        assert_eq!(first[0]["times"].as_array().unwrap().len(), 8);
        assert!(first[0]["resolved"].is_null());
        let other = uuid::Uuid::new_v4().to_string();
        db.save(&format!("device:{other}"), &json!({})).await?;
        let copy = db.load::<Vec<Episode>>(EPISODES).await?.unwrap();
        let (_stop, live) = tokio::sync::watch::channel(false);
        db.run(import_writer(&other, &serde_json::to_vec(&copy)?, live)?)
            .await?;
        let next = db
            .run(move |c| {
                let mut up = event(ns + 30, "die", &hash);
                up.exit = Some(0);
                ingest(
                    c,
                    vec![
                        up,
                        event(ns + 31, "die", &hash),
                        event(ns + 32, "die", &"b".repeat(64)),
                    ],
                    true,
                    at + 2,
                    BTreeSet::new(),
                    vec![],
                )?;
                notices(c, true, None)
            })
            .await?;
        assert_eq!(next.len(), 4);
        assert_eq!(next.iter().filter(|v| !v["resolved"].is_null()).count(), 1);
        assert_eq!(
            next.iter()
                .map(|v| field(v, "id"))
                .collect::<BTreeSet<_>>()
                .len(),
            4
        );
        Ok(())
    }

    #[tokio::test]
    async fn captions_do_not_change_event_identity_timestamps_or_evidence() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::open(&home.path().join("db"))?;
        let hash = "a".repeat(64);
        let at = now() - 70;
        let ns = at * 1_000_000_000 + 42;
        let mut start = event(ns, "start", &hash);
        start.exit = None;
        let mut bad = event(ns + 1, "health_status: unhealthy", &hash);
        bad.exit = None;
        let batch = vec![start, bad, event(ns + 2, "die", &hash)];
        let before = hash.clone();
        let alerts = store
            .run(move |db| {
                ingest(db, vec![], false, at - 2, BTreeSet::new(), vec![])?;
                ingest(
                    db,
                    batch.clone(),
                    true,
                    at,
                    BTreeSet::new(),
                    vec![("docker:worker".into(), "b".repeat(64), before)],
                )?;
                ingest(db, batch, true, at, BTreeSet::new(), vec![])?;
                assert!(notices(db, false, None)?.is_empty());
                notices(db, true, None)
            })
            .await?;
        assert_eq!(alerts.len(), 2);
        let alert = alerts
            .iter()
            .find(|row| row["presentation"]["key"] == "server.docker_event.health_alert")
            .unwrap();
        assert_eq!(alert["target"], "docker:worker");
        let node = crate::node::Node::new(store.clone(), home.path().into(), None);
        let query = json!({"target":"docker:worker","actor":"observed"});
        let timeline = crate::timeline::query(&node, query.clone()).await?;
        let rows = timeline["items"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        for (index, key) in ["exit", "event", "event", "replacement", "restored", "gap"]
            .into_iter()
            .enumerate()
        {
            let row = &rows[index];
            assert_eq!(row["ts"], if key == "gap" { at - 2 } else { at });
            assert_eq!(
                row["presentation"]["key"],
                format!("server.docker_event.{key}")
            );
            let text = Text::from_server(&row["presentation"]).unwrap();
            assert_eq!(text.english(), row["message"]);
        }
        let recovered = &rows[4]["presentation"]["args"]["start"];
        assert_eq!(*recovered, json!(crate::util::utc_stamp(at - 2)));
        let recovered = Text::from_server(recovered).unwrap();
        let original = time::OffsetDateTime::from_unix_timestamp(at - 2)?;
        let clock = format!(
            "{:02}:{:02}:{:02} UTC",
            original.hour(),
            original.minute(),
            original.second()
        );
        let exit = &rows[0];
        assert_eq!(exit["changes"][0]["after"], hash);
        assert_eq!(exit["changes"][1]["after"], (ns + 2).to_string());
        assert_eq!(exit["presentation"]["args"]["code"], "137");
        let text = Text::from_server(&exit["presentation"]).unwrap();
        let title = Text::from_server(&alert["presentation"]).unwrap();
        for (tag, code, check) in [
            ("en", "exit code 137", "Docker health check"),
            ("de", "Exit-Code 137", "Docker-Zustandsprüfung"),
            ("ru", "код 137", "Проверка Docker"),
        ] {
            let language = crate::language::resolve("panel", tag);
            assert!(text.render(language).ends_with(code));
            assert!(recovered.render(language).ends_with(&clock));
            assert_eq!(title.render(language), format!("{check} · docker:worker"));
            let mut reply = language
                .scope(crate::timeline::query(&node, query.clone()))
                .await?;
            assert_eq!(reply["items"], timeline["items"]);
            language
                .scope(async { store::present("timeline", &mut reply) })
                .await;
            assert_eq!(
                reply["items"][0]["display"]["message"],
                text.render(language)
            );
            assert_eq!(reply["items"][0]["message"], exit["message"]);
        }
        let again = store.run(|db| notices(db, true, None)).await?;
        assert_eq!(again, alerts);
        Ok(())
    }

    #[test]
    fn only_docker_lifecycle_fields_reach_the_journal() {
        let id = "f".repeat(64);
        assert!(
            Change::parse(
                json!([12, id, "exec_create: private", "api", ""])
                    .to_string()
                    .as_bytes()
            )
            .is_none()
        );
        assert!(
            Change::parse(json!([13, id, "die", "api", "137"]).to_string().as_bytes()).is_some()
        );
    }
}
