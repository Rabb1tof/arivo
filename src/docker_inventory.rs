//! Docker's list supplies immutable IDs. Read the selected fields in batches;
//! never send environment, health command/output or arbitrary labels over IPC.
use crate::broker::{MAX_PACKET, output, program};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const FORMAT: &str = r#"{"id":{{json .Id}},"name":{{json .Name}},"state":{{json .State.Status}},"started":{{json .State.StartedAt}},"health":{{with index .State "Health"}}{{json .Status}},"checks":[{{range .Log}}{{json .End}},{{end}}null]{{else}}"none"{{end}},"ports":{{json .NetworkSettings.Ports}},"driver":{{json .HostConfig.LogConfig.Type}}}"#;

pub fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
pub struct Expected {
    pub container: String,
    pub phase: String,
}

impl Expected {
    pub fn verify(&self, item: &Value) -> Result<()> {
        ensure!(
            valid_id(&self.container)
                && item["Id"] == self.container
                && item["State"]["Status"] == self.phase,
            "Контейнер заменён или состояние изменилось. Обновите список и подтвердите действие заново"
        );
        Ok(())
    }
}

pub fn permits(phase: &str, op: crate::external::Operation) -> bool {
    use crate::external::Operation::*;
    match op {
        Start => matches!(phase, "created" | "exited"),
        Stop | Restart => phase == "running",
        Check | Update => matches!(phase, "running" | "created" | "exited"),
        Grant | Revoke => true,
    }
}

fn ports(raw: &Value) -> Vec<Value> {
    let mut result = Vec::new();
    for (key, bindings) in raw.as_object().into_iter().flatten() {
        let Some((number, protocol)) = key.split_once('/') else {
            continue;
        };
        let Ok(port) = number.parse::<u16>() else {
            continue;
        };
        if !matches!(protocol, "tcp" | "udp" | "sctp") || port == 0 {
            continue;
        }
        if bindings.is_null() || bindings.as_array().is_some_and(Vec::is_empty) {
            result.push(json!({"port":port,"protocol":protocol}));
        }
        for bind in bindings.as_array().into_iter().flatten() {
            if let Some(host) = bind["HostPort"]
                .as_str()
                .and_then(|v| v.parse::<u16>().ok())
                && let Some(ip) = bind["HostIp"]
                    .as_str()
                    .and_then(|v| v.parse::<std::net::IpAddr>().ok())
            {
                result.push(
                    json!({"port":port,"protocol":protocol,"host":host,"address":ip.to_string()}),
                );
            }
        }
    }
    result
}

fn enrich(row: &mut Value, details: &Value) -> bool {
    if row["container"] != details["id"]
        || details["name"].as_str().and_then(|s| s.strip_prefix('/')) != row["name"].as_str()
        || !details["state"].is_string()
    {
        return false;
    }
    row["state"] = details["state"].clone();
    row["health"] = details["health"].clone();
    row["checked"] = json!(
        details["checks"]
            .as_array()
            .and_then(|a| a.iter().rev().find_map(Value::as_str))
    );
    row["started"] = details["started"].clone();
    row["ports"] = json!(ports(&details["ports"]));
    row["driver"] = details["driver"].clone();
    true
}

pub async fn inspect(mut listing: Value) -> Result<Value> {
    let mut partial = listing["partial"] == true;
    let rows = if listing.is_array() {
        listing.as_array_mut()
    } else {
        listing["items"].as_array_mut()
    }
    .unwrap();
    let mut left = MAX_PACKET - 8192;
    for chunk in rows.chunks_mut(256) {
        let mut cmd = program("/usr/bin/docker");
        cmd.args(["container", "inspect", "--format", FORMAT]);
        for row in chunk.iter() {
            cmd.arg(crate::util::text(row, "container")?);
        }
        let bytes = output(&mut cmd, 6, 2 * MAX_PACKET)
            .await
            .unwrap_or_default();
        let details = bytes
            .split(|&b| b == b'\n')
            .filter_map(|line| {
                let v = serde_json::from_slice::<Value>(line).ok()?;
                Some((v["id"].as_str()?.to_owned(), v))
            })
            .collect::<BTreeMap<_, _>>();
        for row in chunk {
            if !details
                .get(row["container"].as_str().unwrap_or_default())
                .is_some_and(|v| enrich(row, v))
            {
                partial = true;
            }
            let size = serde_json::to_vec(row)?.len() + 1;
            if size > left {
                partial = true;
                *row = Value::Null;
            } else {
                left -= size;
            }
        }
    }
    if partial {
        rows.retain(|v| !v.is_null());
        Ok(json!({"items":rows,"partial":true}))
    } else {
        Ok(listing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::external::Operation::*;

    #[test]
    fn exact_phase_and_identity_guard_docker_changes() {
        let a = "a".repeat(64);
        let mut item = json!({"Id":a,"State":{"Status":"running"}});
        let expected = Expected {
            container: a,
            phase: "running".into(),
        };
        assert!(expected.verify(&item).is_ok());
        item["Id"] = json!("b".repeat(64));
        assert!(expected.verify(&item).is_err());
        item["Id"] = json!(expected.container);
        item["State"]["Status"] = json!("paused");
        assert!(expected.verify(&item).is_err());
        for phase in ["paused", "restarting", "removing", "dead", "unknown", ""] {
            for op in [Start, Stop, Restart, Update] {
                assert!(!permits(phase, op));
            }
        }
        assert!(permits("created", Start) && permits("exited", Start));
        assert!(permits("running", Stop) && permits("running", Restart));
        assert!(!permits("running", Start) && !permits("exited", Restart));
    }

    #[test]
    fn checked_ports_and_health_belong_only_to_the_observed_container() {
        let mut row = json!({"name":"api","container":"a".repeat(64)});
        let mut data = json!({"name":"/api","id":"b".repeat(64),"state":"running","health":"unhealthy","checks":["first","last",null],
            "ports":{"80/tcp":[{"HostIp":"127.0.0.1","HostPort":"8080"},{"HostIp":"::1","HostPort":"8080"}],"80/udp":null},"secret":"never"});
        assert!(!enrich(&mut row, &data));
        data["id"] = row["container"].clone();
        assert!(enrich(&mut row, &data));
        assert_eq!(row["health"], "unhealthy");
        assert_eq!(row["state"], "running");
        assert_eq!(row["checked"], "last");
        assert_eq!(row["ports"][1]["address"], "::1");
        assert_eq!(row["ports"][2], json!({"port":80,"protocol":"udp"}));
        assert!(row.get("secret").is_none());
    }
}
