//! Read-only Docker projections for an explicit owner review. Never pass an
//! untrusted reference to a network client. Only inspect the selected local
//! engine, the exact member IDs and resources they already use.
use super::bundle::{Bundle, Labels};
use super::*;
use crate::{
    docker_inventory::{engine, valid_id},
    language::Text,
    runtime::deploy_review::labels::Line,
    util::docker_name,
    versions::{docker, image_id},
};
use std::{net::IpAddr, os::unix::fs::MetadataExt};

const PROJECT: &str = "com.docker.compose.project";
const SERVICE: &str = "com.docker.compose.service";
const INSPECT: &str = r#"{"id":{{json .Id}},"name":{{json .Name}},"image":{{json .Image}},"config":{{json .Config}},"state":{{json .State.Status}},"pid":{{.State.Pid}},"started":{{json .State.StartedAt}},"finished":{{json .State.FinishedAt}},"restarts":{{.RestartCount}},"policy":{{json .HostConfig.RestartPolicy}},"readonly":{{.HostConfig.ReadonlyRootfs}},"init":{{json (index .HostConfig "Init")}},"privileged":{{.HostConfig.Privileged}},"auto_remove":{{.HostConfig.AutoRemove}},"bindings":{{json .HostConfig.PortBindings}},"networks":{{json .NetworkSettings.Networks}},"mounts":{{json .Mounts}},"host_mounts":{{json (index .HostConfig "Mounts")}}}"#;

pub(super) fn image_name(name: &str) -> bool {
    crate::deploy::image(name) && name.split_once('@').is_none_or(|(_, v)| image_id(v))
}

async fn group(selection: &Selection) -> Result<()> {
    let list = docker(
        &[
            "ps",
            "--all",
            "--no-trunc",
            "--filter",
            &format!("label={PROJECT}={}", selection.project),
            "--format",
            r#"{{.ID}}|{{.Label "io.arivo.instance"}}|{{.Label "io.arivo.panel.owner"}}"#,
        ],
        12,
    )
    .await?;
    let ids = list
        .lines()
        .map(|line| line.strip_suffix("||").context("owner"))
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(
        ids.len() == selection.ids.len()
            && ids
                .iter()
                .copied()
                .eq(selection.ids.iter().map(String::as_str)),
        "members"
    );
    Ok(())
}

async fn objects(
    kind: &str,
    keys: impl IntoIterator<Item = impl AsRef<str>>,
    format: &str,
) -> Result<Vec<Value>> {
    let keys = keys
        .into_iter()
        .map(|v| v.as_ref().to_owned())
        .collect::<Vec<_>>();
    ensure!(keys.len() <= 128, "limit");
    if keys.is_empty() {
        return Ok(vec![]);
    }
    let mut args = vec![kind, "inspect", "--format", format, "--"];
    args.extend(keys.iter().map(String::as_str));
    let out = docker(&args, 20).await?;
    let rows = out
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(rows.len() == keys.len(), "incomplete");
    Ok(rows)
}

fn source_labels(row: &Value, selection: &Selection) -> Result<Labels> {
    let labels = &row["config"]["Labels"];
    ensure!(
        labels[PROJECT] == selection.project
            && labels.get("io.arivo.instance").is_none()
            && labels.get("io.arivo.panel.owner").is_none()
            && labels.get("com.docker.swarm.service.id").is_none()
            && field(labels, "com.docker.compose.oneoff").eq_ignore_ascii_case("false")
            && matches!(
                field(row, "state"),
                "exited" | "running" | "created" | "paused"
            )
            && row["auto_remove"] == false
            && row["privileged"] == false,
        "owner"
    );
    ident(text(labels, SERVICE)?)?;
    docker_name(text(row, "name")?.trim_start_matches('/'))?;
    ensure!(
        image_name(text(&row["config"], "Image")?) && image_id(text(row, "image")?),
        "image"
    );
    Ok(Labels {
        directory: field(labels, "com.docker.compose.project.working_dir").into(),
        files: field(labels, "com.docker.compose.project.config_files").into(),
        environment: field(labels, "com.docker.compose.project.environment_file").into(),
    })
}

fn variables(list: &Value) -> Result<BTreeMap<String, String>> {
    ensure!(list.is_array() || list.is_null(), "env");
    let mut result = BTreeMap::new();
    for item in list.as_array().into_iter().flatten() {
        let (key, value) = item
            .as_str()
            .and_then(|v| v.split_once('='))
            .context("environment")?;
        ensure!(
            result.insert(key.into(), value.into()).is_none(),
            "duplicate"
        );
    }
    Ok(result)
}

fn environment(base: &Value, service: &Value, actual: &Value) -> Result<(Vec<String>, bool)> {
    let mut expected = variables(&base["Env"])?;
    let mut names = vec![];
    if let Some(fields) = service["environment"].as_object() {
        for (name, value) in fields {
            ensure!(
                name.len() <= 128 && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
                "name"
            );
            names.push(name.clone());
            expected.insert(name.clone(), value.as_str().context("missing")?.to_owned());
        }
    }
    Ok((names, expected == variables(&actual["Env"])?))
}

fn command_matches(base: &Value, spec: &Value, actual: &Value) -> bool {
    let same = |a: &Value, b: &Value| {
        a == b
            || (a.is_null() || a.as_array().is_some_and(Vec::is_empty))
                && (b.is_null() || b.as_array().is_some_and(Vec::is_empty))
    };
    let entry = if spec["entrypoint"].is_null() {
        &base["Entrypoint"]
    } else {
        &spec["entrypoint"]
    };
    let cmd = if spec["command"].is_null() && spec["entrypoint"].is_null() {
        &base["Cmd"]
    } else {
        &spec["command"]
    };
    same(entry, &actual["Entrypoint"]) && same(cmd, &actual["Cmd"])
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Port {
    Published(String),
    Internal(String),
}
impl Port {
    fn caption(&self) -> Line {
        match self {
            Self::Published(address) => address.clone().into(),
            Self::Internal(port) => Line::new(Text {
                key: "server.compose.internal",
                args: json!({"port":port}),
            }),
        }
    }
}

fn port(host: &str, published: &str, target: &str, proto: &str) -> Result<Port> {
    ensure!(
        matches!(proto, "tcp" | "udp" | "sctp")
            && published.parse::<u16>()? > 0
            && target.parse::<u16>()? > 0,
        "port"
    );
    let addr = if host.is_empty() {
        "*".into()
    } else {
        host.parse::<IpAddr>()?.to_string()
    };
    Ok(Port::Published(format!(
        "{addr}:{published} → {target}/{proto}"
    )))
}

// Docker merges ports declared by the image with Compose expose and
// published targets. A port without a host binding is still part of the
// application description, but must never look like a public address.
fn ports(spec: &Value, row: &Value, base: &Value) -> Result<(BTreeSet<Port>, BTreeSet<Port>)> {
    let internal = |raw: &str| -> Result<Port> {
        let (target, proto) = raw.split_once('/').unwrap_or((raw, "tcp"));
        let target = target.parse::<u16>()?;
        ensure!(
            target > 0 && matches!(proto, "tcp" | "udp" | "sctp"),
            "expose"
        );
        Ok(Port::Internal(format!("{target}/{proto}")))
    };
    let exposed = |cfg: &Value| -> Result<BTreeSet<Port>> {
        ensure!(
            cfg["ExposedPorts"].is_null() || cfg["ExposedPorts"].is_object(),
            "exposed"
        );
        cfg["ExposedPorts"]
            .as_object()
            .into_iter()
            .flat_map(|map| map.keys())
            .map(|key| internal(key))
            .collect()
    };
    let mut expected = exposed(base)?;
    for item in spec["expose"].as_array().into_iter().flatten() {
        let raw = item
            .as_str()
            .map(str::to_owned)
            .or_else(|| item.as_u64().map(|n| n.to_string()))
            .context("expose")?;
        expected.insert(internal(&raw)?);
    }
    for item in spec["ports"].as_array().into_iter().flatten() {
        let target = item["target"].as_u64().context("target")?.to_string();
        expected.insert(internal(&format!("{target}/{}", text(item, "protocol")?))?);
        ensure!(
            expected.insert(port(
                field(item, "host_ip"),
                text(item, "published")?,
                &target,
                text(item, "protocol")?
            )?),
            "duplicate"
        );
    }
    let mut active = exposed(&row["config"])?;
    for (binding, values) in row["bindings"].as_object().into_iter().flatten() {
        let (target, protocol) = binding.split_once('/').context("port")?;
        for route in values.as_array().context("binding")? {
            ensure!(
                active.insert(port(
                    field(route, "HostIp"),
                    text(route, "HostPort")?,
                    target,
                    protocol
                )?),
                "duplicate"
            );
        }
    }
    Ok((active, expected))
}

fn aliases<'a>(list: &'a Value, row: &Value) -> Result<BTreeSet<&'a str>> {
    // Compose supplies the container and service names. Older engines may
    // also include the short container ID among the endpoint aliases.
    let defaults = [
        field(row, "name").trim_start_matches('/'),
        field(&row["config"]["Labels"], SERVICE),
        field(row, "id").get(..12).unwrap_or_default(),
    ];
    let mut extra = BTreeSet::new();
    if !list.is_null() {
        for value in list.as_array().context("aliases")? {
            let alias = value.as_str().context("alias")?;
            if !defaults.contains(&alias) {
                extra.insert(alias);
            }
        }
    }
    Ok(extra)
}

fn network_names(model: &Value, service: &Value, row: &Value) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for (key, options) in service["networks"].as_object().context("networks")? {
        let name = docker_name(text(&model["networks"][key], "name")?)?;
        ensure!(names.insert(name.to_owned()), "duplicate network");
        let Some(endpoint) = row["networks"].get(name) else {
            continue; // The caller reports missing networks by name.
        };
        ensure!(
            options.is_null()
                || options.as_object().is_some_and(|o| o
                    .keys()
                    .all(|k| matches!(k.as_str(), "ipv4_address" | "ipv6_address" | "aliases"))),
            "network options"
        );
        // A dynamic address can happen to equal the requested fixed IP. Verify
        // the assignment as well as the live address, separately per network.
        let ipam = &endpoint["IPAMConfig"];
        ensure!(
            endpoint.is_object()
                && (ipam.is_null()
                    || ipam.as_object().is_some_and(|o| o
                        .keys()
                        .all(|k| matches!(k.as_str(), "IPv4Address" | "IPv6Address"))))
                && (endpoint["DriverOpts"].is_null()
                    || endpoint["DriverOpts"]
                        .as_object()
                        .is_some_and(|o| o.is_empty()))
                && endpoint.get("GwPriority").is_none_or(|v| v == 0)
                && (endpoint["Links"].is_null()
                    || endpoint["Links"].as_array().is_some_and(Vec::is_empty))
                && aliases(&options["aliases"], row)? == aliases(&endpoint["Aliases"], row)?,
            "endpoint options"
        );
        for (option, configured, live) in [
            ("ipv4_address", "IPv4Address", "IPAddress"),
            ("ipv6_address", "IPv6Address", "GlobalIPv6Address"),
        ] {
            let Some(requested) = options.get(option) else {
                ensure!(ipam.get(configured).is_none_or(|v| v == ""), "static IP");
                continue;
            };
            let ip = requested.as_str().context("address")?.parse::<IpAddr>()?;
            ensure!(
                ip.is_ipv4() == (option == "ipv4_address")
                    && text(ipam, configured)?.parse::<IpAddr>()? == ip,
                "configured IP"
            );
            if matches!(field(row, "state"), "running" | "paused")
                || !field(endpoint, live).is_empty()
            {
                ensure!(text(endpoint, live)?.parse::<IpAddr>()? == ip, "active IP");
            }
        }
    }
    Ok(names)
}

fn display(set: &BTreeSet<String>) -> String {
    set.iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn volume(kind: &str, name: &str, target: &str, read_only: bool) -> Result<String> {
    ensure!(
        target.starts_with('/') && target.len() <= 512 && !target.chars().any(char::is_control),
        "target"
    );
    Ok(format!(
        "{kind} {name} → {target} {}",
        if read_only { "ro" } else { "rw" }
    ))
}

// Physical verification pins the root of a local volume or an existing
// directory. It cannot attest a subdirectory or a different propagation mode.
fn check_mount(mount: &Value, host: bool) -> Result<()> {
    let kind = text(mount, if host { "Type" } else { "type" })?;
    ensure!(matches!(kind, "volume" | "bind"), "mount type");
    for (key, value) in mount.as_object().context("mount")? {
        let supported = match (host, key.as_str()) {
            (false, "type" | "source" | "target") | (true, "Type" | "Source" | "Target") => true,
            (false, "read_only") | (true, "ReadOnly") => value.is_boolean(),
            (false, "volume") | (true, "VolumeOptions") if kind == "volume" => {
                let copy = if host { "NoCopy" } else { "nocopy" };
                value
                    .as_object()
                    .is_some_and(|o| o.iter().all(|(k, v)| k == copy && v == false))
            }
            (false, "bind") | (true, "BindOptions") if kind == "bind" => {
                // Directory::bind requires the source to exist even if Compose
                // would normally create it during startup.
                value.as_object().is_some_and(|o| {
                    o.iter().all(|(key, v)| match (host, key.as_str()) {
                        (false, "create_host_path") | (true, "CreateMountpoint") => v.is_boolean(),
                        (false, "propagation") | (true, "Propagation") => v == "rprivate",
                        _ => false,
                    })
                })
            }
            _ => false,
        };
        ensure!(supported, "mount options");
    }
    Ok(())
}

fn storage(
    bundle: &Bundle,
    spec: &Value,
    row: &Value,
) -> Result<(BTreeSet<String>, BTreeSet<String>, Vec<Value>)> {
    let mut expected = BTreeSet::new();
    let mut stamps = Vec::new();
    ensure!(
        spec["volumes"].is_null() || spec["volumes"].is_array(),
        "volumes"
    );
    for m in spec["volumes"].as_array().into_iter().flatten() {
        let kind = text(m, "type")?;
        let source = text(m, "source")?;
        check_mount(m, false)?;
        let name = match kind {
            "volume" => docker_name(text(&bundle.model["volumes"][source], "name")?)?.to_owned(),
            "bind" => {
                let (path, dev, ino) = bundle.folder.bind(source)?;
                stamps.push(json!([path, dev, ino]));
                path
            }
            _ => bail!("type"),
        };
        ensure!(
            expected.insert(volume(
                kind,
                &name,
                text(m, "target")?,
                m["read_only"] == true
            )?),
            "duplicate mount"
        );
    }
    let mut active = BTreeSet::new();
    // Docker reports the volume root in Mounts even when HostConfig selects
    // a subpath. Short bind syntax can leave HostConfig.Mounts empty.
    let host = row.get("host_mounts").context("mount options")?;
    if !host.is_null() {
        for mount in host.as_array().context("mount options")? {
            check_mount(mount, true)?;
        }
    }
    for m in row["mounts"].as_array().context("mount list")? {
        let kind = text(m, "Type")?;
        ensure!(
            m.get("Mode")
                .is_none_or(|v| matches!(v.as_str(), Some("" | "ro" | "rw")))
                && m.get("Propagation")
                    .is_none_or(|v| v == "" || v == "rprivate"),
            "mount mode"
        );
        let source = match kind {
            "volume" => docker_name(text(m, "Name")?)?.to_owned(),
            "bind" => bundle.folder.bind(text(m, "Source")?)?.0,
            _ => bail!("type"),
        };
        ensure!(
            active.insert(volume(
                kind,
                &source,
                text(m, "Destination")?,
                !m["RW"].as_bool().context("mount mode")?
            )?),
            "duplicate"
        );
    }
    Ok((active, expected, stamps))
}

fn replicas(
    model: &Value,
    selection: &Selection,
    seen: &BTreeMap<String, BTreeSet<usize>>,
    report: &mut Report,
) -> Result<()> {
    let services = model["services"].as_object().context("model")?;
    for (name, spec) in services {
        ident(name)?;
        let configured = spec["scale"]
            .as_u64()
            .or_else(|| spec["deploy"]["replicas"].as_u64());
        let count = configured
            .map(|n| n as usize)
            .or_else(|| selection.source.replicas.get(name).copied())
            .unwrap_or(1);
        ensure!(
            count <= 64
                && selection
                    .source
                    .replicas
                    .get(name)
                    .is_none_or(|n| *n == count),
            "replicas"
        );
        let found = seen.get(name);
        let size = found.map_or(0, BTreeSet::len);
        if count != size || found.is_some_and(|numbers| !numbers.iter().copied().eq(1..=count)) {
            report.issue(name, "replicas", &size.to_string(), &count.to_string());
        }
    }
    ensure!(
        selection
            .source
            .replicas
            .keys()
            .all(|n| services.contains_key(n)),
        "unknown"
    );
    Ok(())
}

fn normalized(rows: &mut [Value]) -> Result<()> {
    for row in rows.iter_mut() {
        if let Some(list) = row["mounts"].as_array_mut() {
            list.sort_by(|a, b| field(a, "Destination").cmp(field(b, "Destination")));
        }
        if let Some(list) = row["config"]["Env"].as_array_mut() {
            list.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
    }
    rows.sort_by(|a, b| field(a, "id").cmp(field(b, "id")));
    ensure!(rows.iter().all(|r| valid_id(field(r, "id"))), "id");
    Ok(())
}

// Compare explicit address-pool settings. Docker may choose the gateway
// when Compose specifies only a subnet. Never expose the addresses in a report.
fn ipam_matches(spec: &Value, actual: &Value) -> bool {
    let Some(fields) = spec.as_object() else {
        return spec.is_null();
    };
    fields.iter().all(|(key, value)| match key.as_str() {
        "driver" => actual["Driver"] == *value,
        "options" => actual["Options"] == *value,
        "config" => {
            let (Some(pools), Some(found)) = (value.as_array(), actual["Config"].as_array()) else {
                return false;
            };
            pools.iter().all(|pool| {
                let Some(settings) = pool.as_object() else {
                    return false;
                };
                found.iter().any(|row| {
                    settings.iter().all(|(k, v)| match k.as_str() {
                        "subnet" => row["Subnet"] == *v,
                        "gateway" => row["Gateway"] == *v,
                        "ip_range" => row["IPRange"] == *v,
                        "aux_addresses" => row["AuxiliaryAddresses"] == *v,
                        _ => false,
                    })
                })
            })
        }
        _ => false,
    })
}

fn network_matches(project: &Value, key: &str, spec: &Value, net: &Value) -> bool {
    // External networks are selected by name and ID only. Compose does not
    // define their driver, isolation, address pool or ownership labels.
    if spec["external"] == true {
        return true;
    }
    let labels = &net["labels"];
    labels[PROJECT] == *project
        && labels["com.docker.compose.network"] == key
        && net["internal"] == (spec["internal"] == true)
        && net["attachable"] == (spec["attachable"] == true)
        && spec
            .get("driver")
            .is_none_or(|driver| net["driver"] == *driver)
        && spec["labels"]
            .as_object()
            .is_none_or(|wanted| wanted.iter().all(|(k, v)| labels[k] == *v))
        && ipam_matches(&spec["ipam"], &net["ipam"])
}

async fn physical(model: &Value, rows: &[Value], stage: &mut &'static str) -> Result<Vec<Value>> {
    *stage = "data";
    let mut stamps = Vec::new();
    let mut mounts = BTreeMap::new();
    let mut networks = BTreeMap::new();
    for row in rows {
        for m in row["mounts"].as_array().context("mount list")? {
            if m["Type"] == "volume" {
                let name = docker_name(text(m, "Name")?)?;
                let path = text(m, "Source")?;
                ensure!(
                    mounts.insert(name, path).is_none_or(|v| v == path),
                    "volume"
                );
            }
        }
        for (name, net) in row["networks"].as_object().context("network")? {
            docker_name(name)?;
            let id = field(net, "NetworkID");
            ensure!(
                valid_id(id) || (row["state"] != "running" && id.is_empty()),
                "network"
            );
            let saved = networks.entry(name.as_str()).or_insert(id);
            if !id.is_empty() {
                ensure!(saved.is_empty() || *saved == id, "network");
                *saved = id;
            }
        }
    }
    let raw = objects("volume", mounts.keys(), "{{json .}}").await?;
    for v in raw {
        let name = text(&v, "Name")?;
        let (stamp, path) = crate::uninstall::local_volume(&v, name)?;
        ensure!(
            mounts.remove(name) == path.to_str() && path.canonicalize()? == path,
            "volume"
        );
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_dir(), "volume");
        let declared = model["volumes"]
            .as_object()
            .and_then(|v| v.iter().find(|(_, d)| d["name"] == name))
            .context("volume")?;
        ensure!(
            declared.1["external"] == true
                || (v["Labels"][PROJECT] == model["name"]
                    && v["Labels"]["com.docker.compose.volume"] == *declared.0),
            "owner"
        );
        stamps.push(json!([name, stamp, meta.dev(), meta.ino()]));
    }
    ensure!(mounts.is_empty(), "volume");
    *stage = "network";
    for net in objects(
        "network",
        networks.keys(),
        r#"{"name":{{json .Name}},"id":{{json .Id}},"labels":{{json .Labels}},"driver":{{json .Driver}},"internal":{{json .Internal}},"attachable":{{json .Attachable}},"ipam":{{json .IPAM}}}"#,
    )
    .await?
    {
        let key = text(&net, "name")?;
        let id = text(&net, "id")?;
        let actual = networks.remove(key).context("network")?;
        ensure!(
            valid_id(id) && (actual.is_empty() || actual == id),
            "network"
        );
        let declared = model["networks"]
            .as_object()
            .and_then(|v| v.iter().find(|(_, d)| d["name"] == key))
            .context("network")?;
        ensure!(
            network_matches(&model["name"], declared.0, declared.1, &net),
            "owner"
        );
        stamps.push(json!([key, id]));
    }
    ensure!(networks.is_empty(), "network");
    Ok(stamps)
}

fn settings_match(spec: &Value, row: &Value, base: &Value) -> bool {
    let cfg = &row["config"];
    let policy = field(&row["policy"], "Name");
    let expected = spec.get("restart").and_then(Value::as_str).unwrap_or("no");
    let (restart, count) = expected.split_once(':').unwrap_or((expected, "0"));
    let setting = |k: &str, tag: &str| {
        spec.get(k)
            .unwrap_or(&base[tag])
            .as_str()
            .unwrap_or_default()
            == field(cfg, tag)
    };
    let custom = spec
        .get("container_name")
        .is_none_or(|n| n == field(row, "name").trim_start_matches('/'));
    let labels = spec["labels"].as_object().is_none_or(|labels| {
        labels.iter().all(|(k, v)| {
            !k.starts_with("io.arivo.")
                && !k.starts_with("com.docker.compose.")
                && cfg["Labels"][k] == *v
        })
    });
    custom
        && labels
        && setting("user", "User")
        && setting("working_dir", "WorkingDir")
        && spec
            .get("hostname")
            .is_none_or(|name| cfg["Hostname"] == *name)
        && spec
            .get("init")
            .is_none_or(|enabled| row["init"] == *enabled)
        && (spec["read_only"] == true) == (row["readonly"] == true)
        && (spec["tty"] == true) == (cfg["Tty"] == true)
        && (spec["stdin_open"] == true) == (cfg["OpenStdin"] == true)
        && (policy == restart || policy.is_empty() && restart == "no")
        && count.parse::<u64>().ok() == row["policy"]["MaximumRetryCount"].as_u64()
}

pub(super) async fn compare(
    selection: &Selection,
    report: &mut Report,
    stage: &mut &'static str,
) -> Result<String> {
    *stage = "engine";
    ensure!(engine().await? == selection.engine, "engine");
    *stage = "members";
    group(selection).await?;
    let mut rows = objects("container", &selection.ids, INSPECT).await?;
    normalized(&mut rows)?;
    ensure!(
        rows.iter()
            .map(|r| field(r, "id"))
            .eq(selection.ids.iter().map(String::as_str)),
        "members"
    );
    let mut labels = None;
    let mut counts = BTreeMap::new();
    let mut image_names = BTreeSet::new();
    for row in &rows {
        *stage = "owner";
        let current = source_labels(row, selection)?;
        *stage = "origins";
        ensure!(
            labels.as_ref().is_none_or(|v| v == &current),
            "mixed sources"
        );
        labels = Some(current);
        let tag = &row["config"]["Labels"];
        *stage = "format";
        let version = text(tag, "com.docker.compose.version")?.trim_start_matches('v');
        ensure!(
            semver::Version::parse(version).is_ok_and(|v| matches!(v.major, 2 | 5)),
            "version"
        );
        *stage = "replicas";
        let number = text(tag, "com.docker.compose.container-number")?.parse::<usize>()?;
        let service = text(tag, SERVICE)?;
        ensure!(
            number > 0
                && counts
                    .entry(service.to_owned())
                    .or_insert_with(BTreeSet::new)
                    .insert(number),
            "replica"
        );
        image_names.insert(text(&row["config"], "Image")?);
    }
    let mut bundle = Bundle::load(
        selection,
        &labels.context("missing")?,
        &counts,
        report,
        stage,
    )
    .await?;
    let model = &bundle.model;
    *stage = "replicas";
    replicas(model, selection, &counts, report)?;
    *stage = "image";
    let mut images = BTreeMap::new();
    let inspected = objects(
        "image",
        &image_names,
        r#"{"id":{{json .Id}},"config":{{json .Config}}}"#,
    )
    .await?;
    for (name, image) in image_names.into_iter().zip(inspected) {
        ensure!(
            image_id(field(&image, "id")) && image["config"].is_object(),
            "image"
        );
        images.insert(name, image);
    }
    let mut binds = Vec::new();
    for row in &rows {
        let cfg = &row["config"];
        let labels = &cfg["Labels"];
        let service = text(labels, SERVICE)?;
        let spec = &model["services"][service];
        if !spec.is_object() {
            report.issue(service, "service", "present", "missing");
            continue;
        }
        let name = field(cfg, "Image");
        let image = images.get(name).context("image")?;
        if spec["image"] != name || image["id"] != row["image"] {
            report.issue(service, "image", "running", "changed");
        }
        let base = &image["config"];
        if !command_matches(base, spec, cfg) {
            report.issue(service, "command", "set", "changed");
        }
        if !settings_match(spec, row, base) {
            report.issue(service, "settings", "running", "changed");
        }
        *stage = "variable";
        let (keys, matched) = environment(base, spec, cfg)?;
        report.variables.insert(service.into(), keys);
        if !matched {
            report.issue(service, "environment", "set", "changed");
        }
        *stage = "ports";
        let (active, expected) = ports(spec, row, base)?;
        if active != expected {
            if bundle.dynamic.ports {
                report.issue(service, "ports", "set", "changed");
            } else {
                report.port_issue(
                    service,
                    Line::join(active.iter().map(Port::caption), ", "),
                    Line::join(expected.iter().map(Port::caption), ", "),
                );
            }
        }
        *stage = "network";
        let networks = row["networks"]
            .as_object()
            .context("network")?
            .keys()
            .map(|n| Ok(docker_name(n)?.to_owned()))
            .collect::<Result<BTreeSet<String>>>()?;
        let declared = network_names(model, spec, row)?;
        if networks != declared {
            if bundle.dynamic.networks {
                report.issue(service, "network", "set", "changed");
            } else {
                report.issue(service, "network", &display(&networks), &display(&declared));
            }
        }
        *stage = "data";
        let (attached, required, stamps) = storage(&bundle, spec, row)?;
        if attached != required {
            if bundle.dynamic.volumes {
                report.issue(service, "volumes", "set", "changed");
            } else {
                report.issue(service, "volumes", &display(&attached), &display(&required));
            }
        }
        binds.extend(stamps);
        let mut member = json!({"id":row["id"],"service":service,
            "replica":labels["com.docker.compose.container-number"],"state":row["state"],"image_id":row["image"]});
        let hidden = || Line::from(Msg("server.compose.substitution"));
        for (key, value) in [
            (
                "name",
                if bundle.dynamic.name {
                    hidden()
                } else {
                    field(row, "name").trim_start_matches('/').into()
                },
            ),
            (
                "image",
                if bundle.dynamic.image {
                    hidden()
                } else {
                    name.into()
                },
            ),
            ("command", runtime::deploy_review::command(&cfg["Cmd"])),
            (
                "entrypoint",
                runtime::deploy_review::command(&cfg["Entrypoint"]),
            ),
        ] {
            member[key] = json!(value.source);
            value.save(&mut member["display_labels"], key);
        }
        let mut resources = |key: &str, dynamic: bool, values: Vec<Line>| {
            // Omit interpolated names before constructing any message arguments.
            let shown = if dynamic && !values.is_empty() {
                vec![hidden()]
            } else {
                values
            };
            member[key] = json!(shown.iter().map(|line| &line.source).collect::<Vec<_>>());
            Line::join(shown, ", ").save(&mut member["display_labels"], key);
        };
        resources(
            "ports",
            bundle.dynamic.ports,
            active.iter().map(Port::caption).collect(),
        );
        resources(
            "mounts",
            bundle.dynamic.volumes,
            attached.into_iter().map(Line::from).collect(),
        );
        resources(
            "networks",
            bundle.dynamic.networks,
            networks.into_iter().map(Line::from).collect(),
        );
        report.members.push(member);
    }
    if !report.issues.is_empty() {
        return Ok(String::new());
    }
    let volumes = physical(model, &rows, stage).await?;
    *stage = "members";
    let mut final_rows = objects("container", &selection.ids, INSPECT).await?;
    normalized(&mut final_rows)?;
    ensure!(rows == final_rows, "replaced");
    // Only default mount options passed review. Keep existing link receipts
    // stable when upgrading from a projection without this extra field.
    for row in &mut rows {
        row.as_object_mut()
            .context("container")?
            .remove("host_mounts");
    }
    group(selection).await?;
    ensure!(engine().await? == selection.engine, "engine");
    *stage = "source";
    let files = bundle.folder.confirm(&selection.project)?;
    Ok(digest(serde_json::to_vec(&(
        selection,
        &report.source,
        files,
        binds,
        volumes,
        model,
        rows,
    ))?))
}

#[cfg(test)]
#[path = "../tests/cases/compose_inventory.rs"]
mod tests;
