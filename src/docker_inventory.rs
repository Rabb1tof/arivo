//! Docker's list supplies immutable IDs. Read the selected fields in batches;
//! never send environment, health command/output or arbitrary labels over IPC.
use crate::broker::{MAX_PACKET, output, program};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const FORMAT: &str = r#"{"id":{{json .Id}},"name":{{json .Name}},"state":{{json .State.Status}},"started":{{json .State.StartedAt}},"health":{{with index .State "Health"}}{{json .Status}},"checks":[{{range .Log}}{{json .End}},{{end}}null]{{else}}"none"{{end}},"ports":{{json .NetworkSettings.Ports}},"driver":{{json .HostConfig.LogConfig.Type}},"finished":{{json .State.FinishedAt}},"exit":{{json .State.ExitCode}},"oom":{{json .State.OOMKilled}},"restarts":{{json .RestartCount}},"restart_policy":{{json .HostConfig.RestartPolicy}},"mounts":{{json .Mounts}},"addresses":[{{range .NetworkSettings.Networks}}{{json (index . "IPAddress")}},{{json (index . "GlobalIPv6Address")}},{{end}}null],"exposed":{{json (index .Config "ExposedPorts")}},"tmpfs":[{{with index .HostConfig "Tmpfs"}}{{range $path,$options := .}}{{json $path}},{{end}}{{end}}null]{{with .Config.Labels}},"oneoff":{{json (index . "com.docker.compose.oneoff")}},"replica":{{json (index . "com.docker.compose.container-number")}},"directory":{{json (index . "com.docker.compose.project.working_dir")}},"files":{{json (index . "com.docker.compose.project.config_files")}}{{end}}}"#;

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
        if bindings.is_null()
            || bindings.as_array().is_some_and(Vec::is_empty)
            || bindings.as_object().is_some_and(serde_json::Map::is_empty)
        {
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

fn mounts(details: &Value) -> Vec<Value> {
    let mut list = Vec::new();
    for m in details["mounts"].as_array().into_iter().flatten() {
        let kind = crate::util::field(m, "Type");
        let source = match kind {
            "volume" => crate::util::field(m, "Name"),
            "bind" => crate::util::field(m, "Source"),
            _ => "",
        };
        let destination = crate::util::field(m, "Destination");
        if destination.is_empty() {
            continue;
        }
        list.push(json!({"kind":kind,"source":source,"destination":destination,"write":m["RW"]}));
    }
    for path in details["tmpfs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !list.iter().any(|m| m["destination"] == path) {
            list.push(json!({"kind":"tmpfs","destination":path}));
        }
    }
    // A different iteration order must not invalidate an unchanged snapshot.
    list.sort_by(|a, b| {
        crate::util::field(a, "destination").cmp(crate::util::field(b, "destination"))
    });
    list
}

async fn volume_keys(rows: &mut [Value]) {
    let names: Vec<_> = rows
        .iter()
        .flat_map(|row| row["mounts"].as_array().into_iter().flatten())
        .filter(|m| m["kind"] == "volume")
        .filter_map(|m| m["source"].as_str())
        .filter(|s| !s.is_empty() && s.len() <= 255)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .take(512)
        .collect();
    let mut keys = BTreeMap::new();
    for batch in names.chunks(128) {
        let mut cmd = program("/usr/bin/docker");
        cmd.args(["volume", "inspect", "--format", "{{json .}}", "--"])
            .args(batch);
        let Ok(raw) = output(&mut cmd, 4, MAX_PACKET).await else {
            continue;
        };
        for line in raw.split(|b| *b == b'\n') {
            let Ok(v) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let name = crate::util::field(&v, "Name");
            if let Ok((stamp, _)) = crate::uninstall::local_volume(&v, name) {
                keys.insert(name.to_owned(), crate::disks::volume_key(name, &stamp));
            }
        }
    }
    for row in rows {
        for m in row["mounts"].as_array_mut().into_iter().flatten() {
            if m["kind"] == "volume"
                && let Some(key) = keys.get(crate::util::field(m, "source"))
            {
                m["key"] = json!(key);
            }
        }
    }
}

pub(crate) async fn engine() -> Result<String> {
    let bytes = output(
        program("/usr/bin/docker").args(["info", "--format", "{{.ID}}"]),
        4,
        1024,
    )
    .await?;
    let id = std::str::from_utf8(&bytes)?.trim();
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":-".contains(&b)),
        "Не удалось определить движок Docker"
    );
    Ok(crate::util::digest(id))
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
    let mut bindings = ports(&details["ports"]);
    for exposed in ports(&details["exposed"]) {
        if !bindings
            .iter()
            .any(|p| p["port"] == exposed["port"] && p["protocol"] == exposed["protocol"])
        {
            bindings.push(exposed);
        }
    }
    row["ports"] = json!(bindings);
    row["mounts"] = json!(mounts(details));
    row["addresses"] = json!(
        details["addresses"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str()?.parse::<std::net::IpAddr>().ok())
            .collect::<Vec<_>>()
    );
    for field in ["driver", "restarts", "restart_policy", "replica"] {
        row[field] = details[field].clone();
    }
    row["oneoff"] = json!(crate::util::field(details, "oneoff").eq_ignore_ascii_case("true"));
    if details["files"].is_string() || details["directory"].is_string() {
        row["origin"] = json!(crate::util::digest(
            json!([details["directory"], details["files"]]).to_string()
        ));
    }
    if matches!(
        crate::util::field(details, "state"),
        "exited" | "dead" | "restarting"
    ) && details["finished"]
        .as_str()
        .is_some_and(|s| !s.is_empty() && !s.starts_with("0001-"))
    {
        row["completion"] =
            json!({"at":details["finished"],"code":details["exit"],"oom":details["oom"]});
    }
    true
}

// Docker can clear ExitCode and OOMKilled on the next start. Keep only a
// previously witnessed completion on the very same engine and container.
pub(crate) fn retain_exit(old: &Value, now: &mut Value) {
    if old["id"].is_string()
        && old["id"] == now["id"]
        && old["engine"].is_string()
        && old["engine"] == now["engine"]
        && old["completion"].is_object()
        && now["completion"].is_null()
    {
        now["completion"] = old["completion"].clone();
    }
}

pub async fn inspect(mut listing: Value) -> Result<Value> {
    let mut partial = listing["partial"] == true;
    let rows = if listing.is_array() {
        listing.as_array_mut()
    } else {
        listing["items"].as_array_mut()
    }
    .unwrap();
    let engine = if rows.is_empty() {
        None
    } else {
        engine().await.ok()
    };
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
            row["engine"] = json!(engine);
        }
    }
    volume_keys(rows).await;
    for row in rows.iter_mut() {
        let size = serde_json::to_vec(row)?.len() + 1;
        if size > left {
            partial = true;
            *row = Value::Null;
        } else {
            left -= size;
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
    fn completion_and_storage_are_facts_from_the_selected_id() {
        let mut row = json!({"name":"test","container":"a".repeat(64)});
        let mut details = json!({"name":"/test","id":"a".repeat(64),"state":"created","exit":0,
            "finished":"0001-01-01T00:00:00Z","directory":"/secret/source","files":"secret.yaml",
            "mounts":[{"Type":"volume","Name":"shop","Source":"/var/lib/docker/volumes/shop/_data","Destination":"/db","RW":true},
                {"Type":"bind","Source":"/srv/dir","Destination":"/srv","RW":false}],
            "tmpfs":["/temp",null],"exposed":{"53/udp":{}}});
        assert!(enrich(&mut row, &details));
        assert!(row.get("completion").is_none());
        assert_eq!(row["mounts"][0]["source"], "shop");
        assert_eq!(row["mounts"][1]["write"], false);
        assert_eq!(row["mounts"][2]["kind"], "tmpfs");
        details["mounts"].as_array_mut().unwrap().reverse();
        assert_eq!(json!(mounts(&details)), row["mounts"]);
        assert_eq!(row["ports"][0], json!({"port":53,"protocol":"udp"}));
        assert!(!row.to_string().contains("secret"));
        assert!(!row.to_string().contains("/var/lib/docker"));
        details["state"] = json!("exited");
        details["finished"] = json!("2026-01-01T00:00:00Z");
        details["exit"] = json!(137);
        for oom in [false, true] {
            details["oom"] = json!(oom);
            assert!(enrich(&mut row, &details));
            assert_eq!(row["completion"]["oom"], oom);
            assert_eq!(row["completion"]["code"], 137);
        }
    }

    #[test]
    fn observed_exit_is_not_copied_to_a_namesake_or_another_engine() {
        let old = json!({"id":"first","engine":"local","completion":{"code":137,"oom":true}});
        for (engine, id, same) in [
            ("local", "first", true),
            ("local", "replacement", false),
            ("remote", "first", false),
        ] {
            let mut now = json!({"engine":engine,"id":id});
            retain_exit(&old, &mut now);
            assert_eq!(now["completion"].is_object(), same);
        }
    }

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
