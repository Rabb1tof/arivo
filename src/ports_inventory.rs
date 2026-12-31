//! Listening sockets and Docker's published bindings are separate facts. A
//! published port may be forwarded by the kernel without a host socket.
use crate::{
    broker::{output, program},
    deploy::Deployment,
    language::{Msg, Text},
    routes::{Route, listener_ports},
    runtime::read_limited,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{IpAddr, SocketAddr},
    path::Path,
};

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(super) struct Listener {
    pub port: u16,
    pub protocol: String,
    pub family: usize,
    pub address: String,
    pub process: String,
    pub service: String,
    pub container: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub container_id: String,
    pub target: u16,
}

impl Listener {
    pub fn ip(&self) -> Option<IpAddr> {
        self.address.split('%').next()?.parse().ok()
    }

    pub fn label(&self) -> Text {
        if !self.container.is_empty() {
            Text::literal(format!("Docker · {} → {}", self.container, self.target))
        } else if !self.service.is_empty() {
            Text::literal(&self.service)
        } else if !self.process.is_empty() {
            Text::literal(&self.process)
        } else {
            Msg("server.port.unknown").into()
        }
    }
}

pub(super) fn socket(line: &str, family: usize, proc_dir: &Path) -> Option<Listener> {
    let mut fields = line.split_ascii_whitespace();
    let protocol = fields.next()?;
    if !matches!(protocol, "tcp" | "udp") {
        return None;
    }
    let (host, port) = fields.nth(3)?.rsplit_once(':')?;
    let host = host.trim_matches(['[', ']']);
    let address = if host == "*" {
        ["0.0.0.0", "::"][family]
    } else {
        host
    };
    let mut entry = Listener {
        port: port.parse().ok()?,
        protocol: protocol.into(),
        family,
        address: address.into(),
        ..Default::default()
    };
    if entry.port == 0 || usize::from(entry.ip()?.is_ipv6()) != family {
        return None;
    }
    if let Some((_, users)) = line.split_once("users:") {
        let mut owners = BTreeSet::new();
        for process in users.split("(\"").skip(1) {
            if let Some((name, rest)) = process.split_once("\",pid=") {
                owners.insert(name);
                if entry.service.is_empty()
                    && let Some(pid) = rest.split(',').next().and_then(|s| s.parse::<u32>().ok())
                    && let Ok(cgroup) =
                        fs::read_to_string(proc_dir.join(pid.to_string()).join("cgroup"))
                    && let Some(service) =
                        cgroup.split(['/', '\n']).find(|s| s.ends_with(".service"))
                {
                    entry.service = service.into();
                }
            }
        }
        entry.process = owners.into_iter().collect::<Vec<_>>().join(", ");
    }
    Some(entry)
}

pub(super) fn published(text: &str) -> Result<Vec<Listener>> {
    let mut result = Vec::new();
    for line in text.lines() {
        let (name, json) = line
            .split_once('\t')
            .ok_or(crate::language::Msg("server.gateway.container_name"))?;
        let (container_id, json) = json.split_once('\t').unwrap_or(("", json));
        ensure!(
            container_id.is_empty() || crate::docker_inventory::valid_id(container_id),
            crate::language::Msg("server.gateway.container_id")
        );
        let ports: Value = serde_json::from_str(json)?;
        if ports.is_null() {
            continue;
        }
        for (port, bindings) in ports
            .as_object()
            .ok_or(crate::language::Msg("server.gateway.docker_bindings"))?
        {
            let (target, proto) = port
                .split_once('/')
                .ok_or(crate::language::Msg("server.gateway.docker_unknown"))?;
            if !matches!(proto, "tcp" | "udp") || bindings.is_null() {
                continue;
            }
            for binding in bindings
                .as_array()
                .ok_or(crate::language::Msg("server.gateway.docker_address"))?
            {
                let address = binding["HostIp"]
                    .as_str()
                    .ok_or(crate::language::Msg("server.gateway.docker_ip"))?
                    .parse::<IpAddr>()?;
                result.push(Listener {
                    port: binding["HostPort"]
                        .as_str()
                        .ok_or(crate::language::Msg("server.gateway.docker_port"))?
                        .parse()?,
                    protocol: proto.into(),
                    family: usize::from(address.is_ipv6()),
                    address: address.to_string(),
                    container: name.trim_start_matches('/').into(),
                    container_id: container_id.to_owned(),
                    target: target.parse()?,
                    ..Default::default()
                });
            }
        }
    }
    Ok(result)
}

async fn docker(system: &Path) -> Result<Vec<Listener>> {
    if !system.join("var/run/docker.sock").exists() {
        return Ok(Vec::new());
    }
    let binary = system.join("usr/bin/docker");
    let binary = binary
        .to_str()
        .context(crate::language::Msg("server.gateway.docker"))?;
    let raw = output(
        program(binary).args(["ps", "-q", "--no-trunc"]),
        6,
        128 * 1024,
    )
    .await?;
    let ids: Vec<_> = std::str::from_utf8(&raw)?.lines().collect();
    let mut result = Vec::new();
    for batch in ids.chunks(128) {
        ensure!(
            batch
                .iter()
                .all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())),
            crate::language::Msg("server.gateway.container_id")
        );
        let out = output(
            program(binary)
                .args([
                    "inspect",
                    "--type",
                    "container",
                    "--format",
                    "{{.Name}}\t{{.Id}}\t{{json .NetworkSettings.Ports}}",
                ])
                .args(batch),
            8,
            1024 * 1024,
        )
        .await?;
        result.extend(published(std::str::from_utf8(&out)?)?);
    }
    Ok(result)
}

#[derive(Default)]
pub(super) struct Inventory {
    pub listeners: Vec<Listener>,
    pub apps: BTreeMap<u16, Vec<Text>>,
    pub udp_apps: BTreeMap<u16, BTreeSet<String>>,
    pub warnings: Vec<Text>,
}

impl Inventory {
    fn app(&mut self, port: u16, name: impl Into<Text>) {
        if port != 0 {
            self.apps.entry(port).or_default().push(name.into());
        }
    }

    pub fn dependencies(&mut self, root: &Path, panel: &str, ssh: &str) -> Result<()> {
        self.app(22, Msg("server.port.ssh"));
        self.app(28731, Msg("server.port.internal"));
        self.app(28732, Msg("server.port.internal"));
        self.app(8731, Msg("server.port.default_panel"));
        self.app(8732, Msg("server.port.default_agent"));
        let (http, https) = listener_ports()?;
        for port in [80, 443, http, https] {
            self.app(port, Msg("server.port.sites"));
        }
        for line in panel.lines() {
            if let Some(port) = line
                .strip_prefix("ARIVO_LISTEN=")
                .and_then(|s| s.parse::<SocketAddr>().ok())
                .map(|s| s.port())
                .or_else(|| {
                    line.strip_prefix("ARIVO_INTERNAL_PORT=")
                        .and_then(|s| s.parse().ok())
                })
            {
                self.app(port, Msg("server.port.panel"));
            }
        }
        for line in ssh.lines() {
            if let Some(port) = line
                .strip_prefix("port ")
                .and_then(|s| s.parse().ok())
                .or_else(|| {
                    line.trim_end()
                        .strip_suffix(" (Stream)")
                        .and_then(|s| s.rsplit(':').next()?.parse().ok())
                })
            {
                self.app(port, Text::literal("SSH"));
            }
        }
        let mut involved = Vec::new();
        for l in &self.listeners {
            if l.protocol != "tcp" {
                continue;
            }
            if l.process.contains("sshd")
                || matches!(l.service.as_str(), "sshd.service" | "ssh.service")
            {
                involved.push((l.port, Text::literal("SSH")));
            }
            if l.process.split(", ").any(|name| name == "arivo")
                || matches!(l.service.as_str(), "arivo.service" | "arivo-agent.service")
            {
                involved.push((l.port, Msg("server.port.agent_or_panel").presentation()));
            }
        }
        let routes = root.join("routes.json");
        if routes.exists() {
            let all: BTreeMap<String, Route> =
                serde_json::from_slice(&read_limited(&routes, 4 * 1024 * 1024)?)?;
            for r in all.values().filter(|r| r.enabled) {
                let panel = r.instance == "@panel";
                if let Some(port) = r.host.strip_prefix(':').and_then(|p| p.parse().ok()) {
                    self.app(
                        port,
                        if panel {
                            Msg("server.port.panel").presentation()
                        } else {
                            Text::literal(&r.instance)
                        },
                    );
                } else {
                    for port in [http, https] {
                        self.app(
                            port,
                            if panel {
                                Text {
                                    key: "server.port.panel_host",
                                    args: json!({"host":r.host}),
                                }
                            } else {
                                Text::literal(format!("{} · {}", r.instance, r.host))
                            },
                        );
                    }
                }
            }
        }
        let instances = root.join("instances");
        if instances.exists() {
            for entry in fs::read_dir(instances)? {
                let entry = entry?;
                let file = entry.path().join("active.json");
                if !entry.file_type()?.is_dir() || !file.exists() {
                    continue;
                }
                let item: Deployment =
                    serde_json::from_slice(&read_limited(&file, 2 * 1024 * 1024)?)?;
                if !item.runtime.running {
                    continue;
                }
                let id = item.config.id();
                for binding in &item.config.ports {
                    if binding.protocol == crate::deploy::Protocol::Udp {
                        self.udp_apps
                            .entry(binding.host)
                            .or_default()
                            .insert(id.clone());
                    } else {
                        self.app(binding.host, Text::literal(&id));
                    }
                }
                if let Some(addr) = item
                    .runtime
                    .endpoint
                    .and_then(|s| s.parse::<SocketAddr>().ok())
                    .filter(|a| a.ip().is_loopback())
                {
                    self.app(addr.port(), Text::literal(&id));
                }
                for l in &self.listeners {
                    if item.runtime.targets.iter().any(|t| {
                        t.strip_prefix("docker:") == Some(&l.container)
                            || t.strip_prefix("systemd:") == Some(&l.service)
                    }) {
                        if l.protocol == "tcp" {
                            involved.push((l.port, Text::literal(&id)));
                        } else if l.protocol == "udp" {
                            self.udp_apps.entry(l.port).or_default().insert(id.clone());
                        }
                    }
                }
            }
        }
        for (port, name) in involved {
            self.app(port, name);
        }
        Ok(())
    }
}

pub(super) async fn inspect(root: &Path, system: &Path) -> Inventory {
    let mut info = Inventory::default();
    let command = |name: &str| program(&system.join(name).to_string_lossy());
    let proc_dir = system.join("proc");
    for (family, flag) in ["-4", "-6"].into_iter().enumerate() {
        match output(
            command("usr/bin/ss").args(["-H", "-lntup", flag]),
            5,
            2 * 1024 * 1024,
        )
        .await
        {
            Ok(raw) => {
                let mut missing = false;
                for line in String::from_utf8_lossy(&raw).lines() {
                    if let Some(l) = socket(line, family, &proc_dir) {
                        info.listeners.push(l);
                    } else {
                        missing = true;
                    }
                }
                if missing {
                    info.warnings.push(Msg("server.port.incomplete").into());
                }
            }
            Err(_) => info.warnings.push(Text {
                key: "server.port.sockets",
                args: json!({"family":if family==0 {"4"} else {"6"}}),
            }),
        }
    }
    match docker(system).await {
        Ok(entries) => info.listeners.extend(entries),
        Err(_) => info.warnings.push(Msg("server.port.docker").into()),
    }
    info.listeners.sort();
    info.listeners.dedup();
    let panel = fs::read_to_string(system.join("etc/arivo/panel.env")).unwrap_or_default();
    let mut ssh = String::new();
    if system.join("usr/sbin/sshd").exists() {
        if let Ok(out) = output(command("usr/sbin/sshd").arg("-T"), 4, 256 * 1024).await {
            ssh.push_str(&String::from_utf8_lossy(&out));
        }
        if let Ok(out) = output(
            command("usr/bin/systemctl").args([
                "show",
                "ssh.socket",
                "sshd.socket",
                "--property=Listen",
                "--value",
            ]),
            4,
            32 * 1024,
        )
        .await
        {
            ssh.push('\n');
            ssh.push_str(&String::from_utf8_lossy(&out));
        }
    }
    if info.dependencies(root, &panel, &ssh).is_err() {
        info.warnings.push(Msg("server.port.dependencies").into());
    }
    info
}
