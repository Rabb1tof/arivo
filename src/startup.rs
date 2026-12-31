//! Read-only projection of startup mechanisms. It never submits a job.
use crate::{
    broker::{self, Task},
    node::Node,
    util::field,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Units = BTreeMap<String, Value>;
const CORE: [&str; 3] = ["arivo.service", "arivo-agent.service", "docker.service"];

fn parse(text: &str) -> Units {
    text.split("\n\n")
        .filter_map(|block| {
            let fields = block
                .lines()
                .filter_map(|l| l.split_once('='))
                .collect::<BTreeMap<_, _>>();
            let name = fields.get("Id")?;
            if fields.get("LoadState") != Some(&"loaded") {
                return None;
            }
            let by = fields
                .get("TriggeredBy")
                .into_iter()
                .flat_map(|s| s.split_ascii_whitespace())
                .filter(|s| s.ends_with(".socket") || s.ends_with(".timer"))
                .take(16)
                .collect::<Vec<_>>();
            let row = json!({
                "state":fields.get("ActiveState"),
                "autostart":fields.get("UnitFileState"),
                "by":by
            });
            Some((name.to_string(), row))
        })
        .collect()
}
async fn show(names: &[String]) -> Result<Units> {
    if names.is_empty() {
        return Ok(Units::new());
    }
    let mut cmd = broker::program("/usr/bin/systemctl");
    cmd.args([
        "show",
        "--no-pager",
        "--property=Id,LoadState,ActiveState,UnitFileState,TriggeredBy",
        "--",
    ])
    .args(names);
    let bytes = broker::output(&mut cmd, 8, 512 * 1024).await?;
    Ok(parse(std::str::from_utf8(&bytes)?))
}
pub(crate) async fn mechanisms(names: Vec<String>) -> Result<Value> {
    ensure!(
        names.len() <= 512,
        crate::language::Msg("server.ops.too_many_services")
    );
    for name in &names {
        broker::unit(&format!("systemd:{name}"))?;
    }
    let units = show(&names).await?;
    let activators = units
        .values()
        .flat_map(|u| u["by"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .filter(|s| {
            s.len() <= 255
                && !s.starts_with('-')
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.@:-".contains(&c))
        })
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(256)
        .collect::<Vec<_>>();
    let activation = show(&activators).await.unwrap_or_default();
    Ok(json!({"units":units,"activation":activation}))
}

fn forecast(row: &Value, shown: &Value) -> Value {
    let name = field(row, "name");
    let mut current = if row["running"] == true {
        "running"
    } else {
        field(row, "state")
    };
    let (mechanism, verdict) = if row["kind"] == "docker" {
        let policy = field(&row["docker"]["restart_policy"], "Name");
        let engine = field(&shown["units"]["docker.service"], "autostart");
        let verdict = match policy {
            "always" if engine == "enabled" && matches!(current, "running" | "exited") => "enabled",
            "unless-stopped" if engine == "enabled" && current == "running" => "enabled",
            "no" => "manual",
            // on-failure depends on how the workload exits during shutdown.
            "on-failure" => "conditional",
            "unless-stopped" if current == "exited" => "manual",
            _ => "unknown",
        };
        (
            format!(
                "Docker · {} · docker.service · {}",
                nonempty(policy),
                nonempty(engine)
            ),
            verdict,
        )
    } else {
        let unit = &shown["units"][name];
        let mode = field(unit, "autostart");
        if let Some(state) = unit["state"].as_str() {
            current = state;
        }
        let mut enabled = false;
        let mut mechanism = format!("systemd · {}", nonempty(mode));
        for id in unit["by"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let activation = field(&shown["activation"][id], "autostart");
            enabled |= activation == "enabled";
            mechanism.push_str(&format!(" · {id} ({})", nonempty(activation)));
        }
        let verdict = match mode {
            "enabled" => "enabled",
            "masked" => "manual",
            "masked-runtime" => "unknown",
            _ if enabled => "activation",
            "disabled" | "enabled-runtime" => "manual",
            _ => "unknown",
        };
        (mechanism, verdict)
    };
    json!({"id":row["id"],"container":row["docker"]["id"],"name":name,"current":current,"mechanism":mechanism,"verdict":verdict})
}
fn nonempty(v: &str) -> &str {
    if v.is_empty() {
        "нет данных"
    } else {
        v
    }
}

pub(crate) async fn report(node: &Node, rows: &[Value]) -> Result<Value> {
    let important = |r: &&Value| {
        r["kind"] == "docker"
            || r["monitor"] == true
            || r["manage"] == true
            || r["restart"] == true
            || CORE.contains(&field(r, "name"))
    };
    let names = rows
        .iter()
        .filter(important)
        .filter(|r| r["kind"] == "systemd")
        .map(|r| field(r, "name").to_owned())
        .filter(|n| broker::unit(&format!("systemd:{n}")).is_ok())
        .map(|name| (!CORE.contains(&name.as_str()), name))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(512)
        .map(|(_, name)| name)
        .collect::<Vec<_>>();
    let details = if node.broker.enabled() {
        node.broker.run(Task::BootSources { names }).await
    } else {
        mechanisms(names).await
    };
    let shown = details.unwrap_or_default();
    let items = rows
        .iter()
        .filter(important)
        .map(|row| forecast(row, &shown))
        .collect::<Vec<_>>();
    let partial = shown.is_null() || items.iter().any(|row| row["verdict"] == "unknown");
    Ok(json!({"items":items,"partial":partial}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_state_and_startup_are_independent() {
        let shown = json!({"units":{
            "off.service":{"state":"active","autostart":"disabled"},
            "on.service":{"state":"inactive","autostart":"enabled"},
            "docker.service":{"autostart":"enabled"},
            "event.service":{"state":"inactive","autostart":"static","by":["event.timer","event.socket"]}
        },"activation":{"event.timer":{"autostart":"enabled"},"event.socket":{"autostart":"disabled"}}});
        for (name, expected) in [
            ("off", "manual"),
            ("on", "enabled"),
            ("event", "activation"),
            ("unknown", "unknown"),
        ] {
            let view = forecast(
                &json!({"kind":"systemd","name":format!("{name}.service")}),
                &shown,
            );
            assert_eq!(view["verdict"], expected);
            if name == "event" {
                assert!(
                    view.to_string().contains(".timer") && view.to_string().contains(".socket")
                );
            }
        }
        for (policy, running, verdict) in [
            ("on-failure", true, "conditional"),
            ("no", true, "manual"),
            ("always", false, "enabled"),
            ("unless-stopped", false, "manual"),
            ("unless-stopped", true, "enabled"),
            ("other", true, "unknown"),
        ] {
            let container = json!({"kind":"docker","name":"job","running":running,"state":"exited","docker":{"restart_policy":{"Name":policy}}});
            assert_eq!(forecast(&container, &shown)["verdict"], verdict);
            if verdict == "enabled" {
                assert_eq!(forecast(&container, &Value::Null)["verdict"], "unknown");
            }
        }
        let stale = json!({"name":"absent.service","kind":"systemd","autostart":"enabled"});
        assert_eq!(forecast(&stale, &shown)["verdict"], "unknown");
        let created = json!({"name":"new","kind":"docker","state":"created","docker":{"restart_policy":{"Name":"always"}}});
        assert_eq!(forecast(&created, &shown)["verdict"], "unknown");
        let units = parse(
            "Id=app.service\nLoadState=loaded\nActiveState=active\nUnitFileState=disabled\nTriggeredBy=app.socket app.timer\n",
        );
        assert_eq!(
            units["app.service"]["by"],
            json!(["app.socket", "app.timer"])
        );
    }
}
