//! Only service properties explicitly listed here may cross the broker.
//! Preserve the local per-service management grant and protect unit aliases.
use crate::{
    broker::{self, Task, output, program},
    external,
    node::Node,
    runtime,
    util::{digest, field, text},
};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const CLI: &str = "/usr/bin/systemctl";
type Properties = BTreeMap<String, String>;
const FIELDS: &str = "Id,Names,LoadState,ActiveState,SubState,Type,UnitFileState,Result,ExecMainCode,ExecMainStatus,NRestarts,StateChangeTimestamp,ExecMainExitTimestamp,ActiveEnterTimestamp,Requires,Wants,After,Before,TriggeredBy,CPUQuotaPerSecUSec,MemoryCurrent,MemoryHigh,MemoryMax,TasksCurrent,TasksMax,NeedDaemonReload,FragmentPath,DropInPaths,CanStart,CanStop";
pub fn protected(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let unit = name.trim_end_matches(".service");
    let prefix = unit.split('@').next().unwrap_or(unit);
    [
        "arivo",
        "systemd-",
        "sshd-",
        "ssh-",
        "network",
        "netplan",
        "dhcp",
        "connman",
        "wpa_supplicant",
        "openvpn",
        "firewalld",
        "netfilter",
        "cloud-init",
        "dbus-",
        "tailscale",
        "zerotier",
        "wg-quick",
        "strongswan",
        "wicked",
    ]
    .iter()
    .any(|entry| prefix.starts_with(entry))
        || matches!(
            prefix,
            "ssh"
                | "sshd"
                | "dropbear"
                | "dbus"
                | "docker"
                | "containerd"
                | "wsl-pro"
                | "ufw"
                | "nftables"
                | "iptables"
                | "ip6tables"
                | "systemd"
                | "polkit"
                | "getty"
                | "emergency"
                | "rescue"
                | "kmod"
                | "reboot"
                | "shutdown"
                | "firewall"
                | "resolved"
                | "ifup"
                | "ifdown"
                | "netctl"
                | "ipsec"
        )
}
fn parse(raw: &str) -> Properties {
    raw.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(k, _)| FIELDS.split(',').any(|field| field == *k))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}
fn get<'a>(props: &'a Properties, key: &str) -> &'a str {
    props.get(key).map(String::as_str).unwrap_or_default()
}
pub(crate) async fn show(name: &str) -> Result<Properties> {
    let out = output(
        program(CLI).args(["show", "--no-pager", "--property", FIELDS, "--", name]),
        12,
        128 * 1024,
    )
    .await
    .map_err(|error| crate::language::Msg("server.ops.unit_status").because(error))?;
    let props = parse(std::str::from_utf8(&out)?);
    ensure!(
        !get(&props, "Id").is_empty()
            && !matches!(get(&props, "LoadState"), "" | "not-found" | "error"),
        crate::language::Msg("server.ops.unit_gone")
    );
    Ok(props)
}
fn writable(props: &Properties, name: &str) -> bool {
    let canonical = get(props, "Id");
    canonical == name
        && !protected(name)
        && !get(props, "Names").split_ascii_whitespace().any(protected)
        && get(props, "LoadState") == "loaded"
        && !matches!(
            get(props, "UnitFileState"),
            "masked" | "masked-runtime" | "alias"
        )
        && !name.ends_with("@.service")
}
pub async fn check_target(name: &str) -> Result<()> {
    let unit = show(name).await?;
    ensure!(
        writable(&unit, name),
        crate::language::Msg("server.ops.unit_protected")
    );
    Ok(())
}
pub(crate) fn stopped(props: &Properties, name: &str) -> bool {
    if !writable(props, name) || get(props, "CanStart") != "yes" {
        return false;
    }
    let state = (get(props, "ActiveState"), get(props, "SubState"));
    match get(props, "Type") {
        // A successful oneshot is expected to exit. Treat only an explicit
        // failure of that run as a fault, never an inactive/dead snapshot.
        "oneshot" => {
            state == ("failed", "failed") && !matches!(get(props, "Result"), "" | "success")
        }
        "simple" | "exec" | "forking" | "notify" | "notify-reload" | "dbus" | "idle" => {
            matches!(state, ("failed", "failed") | ("inactive", "dead"))
        }
        _ => false,
    }
}

fn numeric(s: &str) -> Option<u64> {
    s.parse().ok().filter(|n| *n != u64::MAX)
}
fn quota(s: &str) -> Option<u64> {
    if s.is_empty() || s == "infinity" {
        return None;
    }
    let mut seconds = 0.0;
    for word in s.split_whitespace() {
        let (part, scale) = [
            ("min", 60.0),
            ("ms", 0.001),
            ("us", 0.000001),
            ("µs", 0.000001),
            ("s", 1.0),
        ]
        .into_iter()
        .find_map(|(suffix, n)| word.strip_suffix(suffix).map(|p| (p, n)))?;
        seconds += part.parse::<f64>().ok()? * scale;
    }
    (seconds.is_finite() && seconds >= 0.0).then_some((seconds * 100.0).round() as u64)
}
fn names(props: &Properties, field: &str) -> Vec<String> {
    get(props, field)
        .split_ascii_whitespace()
        .filter(|u| u.len() <= 205 && !u.contains(['/', ':', '?']))
        .take(80)
        .map(str::to_owned)
        .collect()
}
fn settings(props: &Properties) -> Value {
    json!({"autostart":get(props,"UnitFileState"),"state":get(props,"ActiveState"),"sub":get(props,"SubState"),
        "cpu_percent":quota(get(props,"CPUQuotaPerSecUSec")),"memory_high":numeric(get(props,"MemoryHigh")),
        "memory_max":numeric(get(props,"MemoryMax")),"tasks_max":numeric(get(props,"TasksMax"))})
}
async fn timers(name: &str) -> Result<Value> {
    let output = output(
        program(CLI).args(["list-timers", "--all", "--output=json", "--no-pager"]),
        8,
        1024 * 1024,
    )
    .await?;
    let rows: Vec<Value> = serde_json::from_slice(&output)?;
    Ok(json!(
        rows.iter()
            .filter(|r| r["activates"] == name)
            .take(32)
            .map(|r| json!({
        "unit":r["unit"],"last":r["last"],"next":r["next"],"activates":r["activates"]}))
            .collect::<Vec<_>>()
    ))
}
async fn describe(props: &Properties, managed: bool) -> Value {
    let name = get(props, "Id");
    let (timers, ports) = tokio::join!(timers(name), crate::ports::for_unit(name));
    let mut data = settings(props);
    data["unit"] = json!(name);
    data["load"] = json!(get(props, "LoadState"));
    data["managed"] = json!(managed);
    data["protected"] = json!(!writable(props, name));
    data["result"] = json!(get(props, "Result"));
    data["exit"] = json!({"code":numeric(get(props,"ExecMainCode")),"status":numeric(get(props,"ExecMainStatus")),"time":get(props,"ExecMainExitTimestamp")});
    data["restarts"] = json!(numeric(get(props, "NRestarts")));
    data["changed"] = json!(get(props, "StateChangeTimestamp"));
    data["memory_current"] = json!(numeric(get(props, "MemoryCurrent")));
    data["tasks_current"] = json!(numeric(get(props, "TasksCurrent")));
    for key in ["Wants", "After", "Before", "Requires", "TriggeredBy"] {
        data[key] = json!(names(props, key));
    }
    data["timers"] = timers.unwrap_or(Value::Null);
    data["ports"] = ports.unwrap_or(Value::Null);
    data
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Limits {
    cpu_percent: Option<u32>,
    memory_high_mib: Option<u64>,
    tasks_max: Option<u32>,
}
fn properties(p: &Properties, d: &Value) -> Result<Vec<String>> {
    let limits: Limits = serde_json::from_value(d.clone())
        .map_err(|error| crate::language::Msg("server.ops.limits").because(error))?;
    let mut list = Vec::new();
    if let Some(percent) = limits.cpu_percent {
        ensure!(
            percent == 0 || (5..=102400).contains(&percent),
            crate::language::Msg("server.ops.cpu_limit")
        );
        list.push(if percent == 0 {
            "CPUQuota=".into()
        } else {
            format!("CPUQuota={percent}%")
        });
    }
    if let Some(mib) = limits.memory_high_mib {
        ensure!(
            mib == 0 || (32..=16_777_216).contains(&mib),
            crate::language::Msg("server.ops.memory_limit")
        );
        let bytes = mib * 1024 * 1024;
        ensure!(
            bytes == 0 || numeric(get(p, "MemoryMax")).is_none_or(|max| bytes <= max),
            crate::language::Msg("server.ops.memory_max")
        );
        list.push(if mib == 0 {
            "MemoryHigh=infinity".into()
        } else {
            format!("MemoryHigh={bytes}")
        });
    }
    if let Some(max) = limits.tasks_max {
        ensure!(
            max == 0
                || ((16..=4_000_000).contains(&max)
                    && numeric(get(p, "TasksCurrent")).is_none_or(|v| u64::from(max) > v)),
            crate::language::Msg("server.ops.task_limit")
        );
        list.push(if max == 0 {
            "TasksMax=infinity".into()
        } else {
            format!("TasksMax={max}")
        });
    }
    ensure!(
        !list.is_empty(),
        crate::language::Msg("server.ops.select_limit")
    );
    Ok(list)
}

fn review(props: &Properties, id: &str, data: &Value) -> Result<(String, Vec<String>)> {
    let name = id
        .strip_prefix("systemd:")
        .ok_or(crate::language::Msg("server.ops.systemd"))?;
    ensure!(
        writable(props, name),
        crate::language::Msg("server.ops.control_protected")
    );
    let action = text(data, "action")?;
    let args = match action {
        "enable" | "disable" => {
            let old = get(props, "UnitFileState");
            ensure!(
                matches!(old, "enabled" | "enabled-runtime" | "disabled"),
                crate::language::Msg("server.ops.autostart_unavailable")
            );
            ensure!(
                !((action == "enable" && old == "enabled")
                    || (action == "disable" && old == "disabled")),
                crate::language::Msg("server.ops.mode")
            );
            vec![action.into(), "--".into(), name.into()]
        }
        "limits" => {
            let mut args = vec!["set-property".into(), "--".into(), name.into()];
            args.extend(properties(props, &data["limits"])?);
            args
        }
        _ => bail!(crate::language::Msg("server.ops.immutable")),
    };
    ensure!(
        get(props, "NeedDaemonReload") != "yes",
        crate::language::Msg("server.ops.reload")
    );
    let mut files = Vec::new();
    for path in get(props, "FragmentPath")
        .split_whitespace()
        .chain(get(props, "DropInPaths").split_whitespace())
    {
        ensure!(
            files.len() < 100,
            crate::language::Msg("server.ops.unit_files")
        );
        let body = runtime::read_limited(Path::new(path), 1024 * 1024)
            .map_err(|error| crate::language::Msg("server.ops.drop_ins").because(error))?;
        if action != "limits" {
            // systemctl enable/disable can silently modify *other* units
            // via Also=. Never extend one service's grant to a linked unit.
            ensure!(
                !String::from_utf8_lossy(&body)
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .any(|(key, value)| {
                        let key = key.trim().trim_start_matches('\u{feff}');
                        !value.trim().is_empty()
                            && (key == "Also"
                                || (key == "Alias"
                                    && value
                                        .split_whitespace()
                                        .any(|name| protected(name) || name.contains('%'))))
                    }),
                crate::language::Msg("server.ops.install_section")
            );
        }
        files.push((path, digest(&body)));
    }
    ensure!(
        action == "limits" || !files.is_empty(),
        crate::language::Msg("server.ops.autostart_file")
    );
    let hash = digest(serde_json::to_vec(&(
        id,
        &args,
        files,
        settings(props),
        get(props, "StateChangeTimestamp"),
        get(props, "Names"),
    ))?);
    Ok((hash, args))
}

pub async fn executor(root: Option<&Path>, op: &str, data: &Value) -> Result<Value> {
    let id = text(data, "id")?;
    let (kind, name) = broker::unit(id)?;
    ensure!(
        kind == "systemd",
        crate::language::Msg("server.ops.systemd")
    );
    let _hold = if op == "unit-apply" {
        Some(runtime::lock(
            root.ok_or(crate::language::Msg("server.ops.need_executor"))?,
        )?)
    } else {
        None
    };
    let p = show(name).await?;
    let grant = root.is_some_and(|r| external::granted(r, id, id)) && writable(&p, name);
    if op == "unit-info" {
        return Ok(describe(&p, grant).await);
    }
    ensure!(grant, crate::language::Msg("server.ops.manage_first"));
    broker::restart_target(id)?;
    let (token, args) = review(&p, id, data)?;
    if op == "unit-plan" {
        return Ok(
            json!({"id":id,"plan":token,"action":data["action"],"before":settings(&p),"limits":data["limits"]}),
        );
    }
    ensure!(
        op == "unit-apply" && data["confirm"] == true && data["plan"] == token,
        crate::language::Msg("server.ops.plan_changed")
    );
    output(program(CLI).args(&args), 90, 128 * 1024)
        .await
        .map_err(|error| crate::language::Msg("server.ops.systemd_reply").because(error))?;
    let after = show(name).await?;
    let action = text(data, "action")?;
    let next = settings(&after);
    let ok = if action == "limits" {
        let l: Limits = serde_json::from_value(data["limits"].clone())?;
        l.cpu_percent.is_none_or(|v| {
            if v == 0 {
                get(&after, "CPUQuotaPerSecUSec") == "infinity"
            } else {
                next["cpu_percent"] == v
            }
        }) && l.memory_high_mib.is_none_or(|v| {
            if v == 0 {
                get(&after, "MemoryHigh") == "infinity"
            } else {
                next["memory_high"] == v * 1024 * 1024
            }
        }) && l.tasks_max.is_none_or(|v| {
            if v == 0 {
                get(&after, "TasksMax") == "infinity"
            } else {
                next["tasks_max"] == v
            }
        })
    } else {
        next["autostart"]
            == if action == "enable" {
                "enabled"
            } else {
                "disabled"
            }
    };
    ensure!(ok, crate::language::Msg("server.ops.systemd_values"));
    Ok(json!({"id":id,"before":settings(&p),"after":next,"action":action,"verified":true}))
}

pub async fn call(node: &Node, op: &str, data: Value) -> Result<Value> {
    let id = text(&data, "id")?.to_owned();
    node.refresh_if_needed().await?;
    let service = node.service(&id).await?;
    ensure!(
        service.kind == "systemd",
        crate::language::Msg("server.ops.systemd")
    );
    if op != "unit-info" {
        ensure!(
            service.managed_by.is_none() && service.policy.manage,
            crate::language::Msg("server.ops.enable_control")
        );
    }
    if !node.broker.enabled() && op == "unit-info" {
        return executor(None, op, &data).await;
    }
    let _hold = if op == "unit-apply" {
        Some(node.write_slot().await?)
    } else {
        None
    };
    let change = (op == "unit-apply").then(|| node.services.changing());
    let result = node
        .broker
        .run(Task::Systemd {
            action: op.into(),
            data,
        })
        .await?;
    drop(change);
    if op == "unit-apply" {
        let changes = crate::timeline::delta(&result["before"], &result["after"]);
        let key = match field(&result, "action") {
            "enable" => "server.service_action.enable",
            "disable" => "server.service_action.disable",
            _ => "server.service_action.limits",
        };
        node.db
            .record_change_text(
                "service",
                Some((&id, "owner", "done")),
                crate::language::Text {
                    key,
                    args: json!({"id":id}),
                },
                changes,
            )
            .await?;
        let _ = node.refresh_if_needed().await;
    }
    Ok(result)
}

pub fn merge_files(items: &mut Vec<Value>, files: Vec<Value>) {
    let by_name = files
        .into_iter()
        .filter_map(|r| {
            let name = field(&r, "unit_file");
            (name.ends_with(".service")
                && !name.ends_with("@.service")
                && !name.starts_with("arivo-broker@")
                && broker::unit(&format!("systemd:{name}")).is_ok())
            .then(|| (name.to_owned(), field(&r, "state").to_owned()))
        })
        .collect::<BTreeMap<_, _>>();
    merge_states(items, by_name);
}

pub(crate) fn merge_states(items: &mut Vec<Value>, mut by_name: BTreeMap<String, String>) {
    for item in items.iter_mut() {
        if let Some(state) = by_name.remove(field(item, "unit")) {
            item["autostart"] = json!(state);
        }
    }
    for (name, state) in by_name {
        if matches!(
            state.as_str(),
            "enabled" | "enabled-runtime" | "disabled" | "masked" | "masked-runtime"
        ) {
            items.push(json!({"unit":name,"autostart":state,"load":"loaded","sub":"not-loaded","active":"inactive"}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_start_requires_a_current_failure_not_a_successful_oneshot() {
        let name = "work.service";
        let base = "Id=work.service\nNames=work.service\nLoadState=loaded\nCanStart=yes";
        for (kind, active, sub, result, expected) in [
            ("simple", "active", "running", "success", false),
            ("simple", "activating", "start", "success", false),
            ("oneshot", "active", "exited", "success", false),
            ("oneshot", "inactive", "dead", "success", false),
            ("", "failed", "failed", "exit-code", false),
            ("simple", "inactive", "dead", "success", true),
            ("simple", "failed", "failed", "exit-code", true),
            ("oneshot", "failed", "failed", "exit-code", true),
        ] {
            let status = parse(&format!(
                "{base}\nType={kind}\nActiveState={active}\nSubState={sub}\nResult={result}"
            ));
            assert_eq!(stopped(&status, name), expected, "{kind} {active}/{sub}");
            assert!(!stopped(&status, "alias.service"));
        }
    }
    fn unit() -> Properties {
        parse(
            "Id=demo.service\nNames=demo.service\nLoadState=loaded\nActiveState=active\nUnitFileState=disabled\nMemoryHigh=67108864\nTasksCurrent=24\nTasksMax=120\nCPUQuotaPerSecUSec=250ms\nEnvironment=TOKEN=never-return",
        )
    }
    #[test]
    fn disabled_does_not_mean_stopped_and_changes_expire() -> Result<()> {
        let mut p = unit();
        let data = json!({"action":"enable"});
        assert_eq!(settings(&p)["state"], "active");
        assert_eq!(settings(&p)["autostart"], "disabled");
        assert_eq!(settings(&p)["cpu_percent"], 25);
        assert_eq!(quota("1s 500ms"), Some(150));
        assert!(!p.contains_key("Environment"));
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("demo.service");
        std::fs::write(&file, "[Install]\nWantedBy=multi-user.target\n")?;
        p.insert("FragmentPath".into(), file.display().to_string());
        let (token, args) = review(&p, "systemd:demo.service", &data)?;
        assert_eq!(args, ["enable", "--", "demo.service"]);
        p.insert("ActiveState".into(), "failed".into());
        assert_ne!(token, review(&p, "systemd:demo.service", &data)?.0);
        p.insert("ActiveState".into(), "active".into());
        std::fs::write(&file, "[Install]\nWantedBy=default.target\n")?;
        assert_ne!(token, review(&p, "systemd:demo.service", &data)?.0);
        std::fs::write(&file, "[Install]\nAlso = ssh.service\n")?;
        assert!(review(&p, "systemd:demo.service", &data).is_err());
        std::fs::write(&file, "[Install]\nAlias=NetworkManager.service\n")?;
        assert!(review(&p, "systemd:demo.service", &data).is_err());
        std::fs::write(&file, "[Install]\nWantedBy=multi-user.target\n")?;
        p.insert("UnitFileState".into(), "static".into());
        assert!(review(&p, "systemd:demo.service", &data).is_err());
        Ok(())
    }
    #[test]
    fn only_listed_limits_and_unprotected_units_can_change() -> Result<()> {
        let mut p = unit();
        for name in [
            "ssh@client.service",
            "sshd.service",
            "systemd-networkd.service",
            "arivo.service",
            "NetworkManager.service",
            "ufw.service",
            "docker.service",
            "wg-quick@vpn.service",
        ] {
            p.insert("Names".into(), format!("demo.service {name}"));
            assert!(!writable(&p, "demo.service"));
        }
        let p = unit();
        assert_eq!(
            properties(
                &p,
                &json!({"cpu_percent":25,"memory_high_mib":128,"tasks_max":80})
            )?,
            ["CPUQuota=25%", "MemoryHigh=134217728", "TasksMax=80"]
        );
        for request in [
            json!({"tasks_max":20}),
            json!({"memory_high_mib":2}),
            json!({"cpu_percent":1}),
            json!({"ExecStart":"/bin/other"}),
            json!({}),
        ] {
            assert!(properties(&p, &request).is_err());
        }
        let mut items = vec![json!({"unit":"demo.service","active":"active"})];
        merge_files(
            &mut items,
            vec![
                json!({"unit_file":"demo.service","state":"disabled"}),
                json!({"unit_file":"idle.service","state":"disabled"}),
                json!({"unit_file":"skip@.service","state":"enabled"}),
            ],
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["autostart"], "disabled");
        assert_eq!(items[1]["active"], "inactive");
        Ok(())
    }
}
