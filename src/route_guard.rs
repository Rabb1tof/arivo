//! External routing grants are independent of service-management permissions.
//! Only the executor resolves a name. The relay uses the recorded owner, never
//! a container IP or a user-supplied socket address.
use crate::{
    broker::{output, program, restart_target},
    language::Msg,
    util::{digest, field, write_atomic},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{Ipv4Addr, TcpListener, UdpSocket},
    os::unix::fs::MetadataExt,
    path::Path,
    time::Duration,
};

#[path = "route_guard_owner.rs"]
mod owner;
#[path = "route_guard_relay.rs"]
mod relay;
#[path = "route_guard_units.rs"]
mod units;

const FILE: &str = "route-grants.json";
const LIMIT: usize = 32;
const INVALID: Msg = Msg("server.route_guard.invalid");
const OWNER: Msg = Msg("server.route_guard.owner");
const ISOLATION: Msg = Msg("server.route_guard.isolation");
const SERVICE: Msg = Msg("server.route_guard.service");
const POLICY: Msg = Msg("server.protocol.forbidden");
const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;

pub(crate) type Grants = BTreeMap<String, Grant>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub(crate) id: String,
    pub(crate) target: String,
    pub(crate) protocol: String,
    pub(crate) port: u16,
    pub(crate) listen: u16,
    group: String,
    container: Option<String>,
    executable: String,
    xray: bool,
}

impl Grant {
    pub(crate) fn is_xray(&self) -> bool {
        self.xray && self.container.is_none() && self.protocol == "tcp"
    }

    fn validate(&self) -> Result<()> {
        let (_, name) = validate_request(&self.id, &self.target, &self.protocol, self.port)?;
        ensure!(
            (29000..31000).contains(&self.listen)
                && self.executable.len() == 64
                && self.executable.bytes().all(|c| c.is_ascii_hexdigit()),
            INVALID
        );
        owner::validate_group(&self.group, name, self.container.as_deref(), &self.target)
    }
}

fn validate_request<'a>(
    id: &str,
    target: &'a str,
    protocol: &str,
    port: u16,
) -> Result<(&'a str, &'a str)> {
    ensure!(
        uuid::Uuid::try_parse(id).is_ok_and(|v| !v.is_nil() && v.to_string() == id)
            && matches!(protocol, "tcp" | "udp"),
        INVALID
    );
    crate::bindings::validate_target_port(port)?;
    let (kind, name) = restart_target(target)?;
    ensure!(protocol != "udp" || kind == "docker", ISOLATION);
    ensure!(
        !matches!(
            port,
            0 | 1800 | 2019 | 2053 | 2096 | 3306 | 5432 | 6379 | 9091 | 11211 | 27017 | 29000
                ..=31999
        ) && (kind != "systemd" || port >= 1024)
            && (port != 9200 || protocol == "udp")
            && !matches!(
                name,
                "traefik.service" | "caddy.service" | "xray-api.service"
            ),
        INVALID
    );
    Ok((kind, name))
}

fn validate(grants: &Grants) -> Result<()> {
    ensure!(grants.len() <= LIMIT, INVALID);
    let mut listeners = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for (id, grant) in grants {
        grant.validate()?;
        ensure!(
            id == &grant.id
                && listeners.insert(grant.listen)
                && targets.insert((&grant.target, &grant.protocol, grant.port)),
            INVALID
        );
    }
    Ok(())
}

pub(crate) fn load(root: &Path) -> Result<Grants> {
    let file = root.join(FILE);
    let info = match fs::symlink_metadata(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Grants::new()),
        other => other?,
    };
    ensure!(
        info.is_file() && info.mode() & 0o077 == 0 && info.uid() == fs::metadata(root)?.uid(),
        INVALID
    );
    let grants = serde_json::from_slice(&crate::runtime::read_limited(&file, 128 * 1024)?)
        .map_err(|e| INVALID.because(e))?;
    validate(&grants)?;
    Ok(grants)
}

fn private_port(root: &Path, current: &Grants, id: &str) -> Result<u16> {
    let mut reserved = current.values().map(|g| g.listen).collect::<BTreeSet<_>>();
    for app in crate::runtime::reservations(root)? {
        reserved.extend([app.host, app.published]);
        reserved.extend(app.ports.iter().map(|p| p.host));
    }
    let start = uuid::Uuid::parse_str(id)?.as_u128() % 2000;
    for offset in 0..2000 {
        let port = 29000 + ((start as u16 + offset) % 2000);
        if reserved.contains(&port) {
            continue;
        }
        if let Ok(_tcp) = TcpListener::bind((LOOPBACK, port))
            && UdpSocket::bind((LOOPBACK, port)).is_ok()
        {
            return Ok(port);
        }
    }
    Err(SERVICE.into())
}

pub(crate) async fn prepare(
    root: &Path,
    current: &Grants,
    id: &str,
    target: &str,
    protocol: &str,
    port: u16,
) -> Result<Grant> {
    ensure!(crate::local_policy::route_targets_enabled(), POLICY);
    let (kind, name) = validate_request(id, target, protocol, port)?;
    crate::bindings::validate_port(port)?;
    ensure!(
        current.len() < LIMIT
            && !current.contains_key(id)
            && &load(root)? == current
            && !current
                .values()
                .any(|g| g.target == target && g.port == port && g.protocol == protocol),
        INVALID
    );
    let (group, container) = owner::resolve(kind, name, protocol, port).await?;
    let mut grant = Grant {
        id: id.into(),
        target: target.into(),
        protocol: protocol.into(),
        port,
        listen: private_port(root, current, id)?,
        group,
        container,
        executable: String::new(),
        xray: false,
    };
    let proof = owner::listener(&grant)?;
    grant.executable = proof.executable;
    grant.xray = proof.xray;
    grant.validate()?;
    Ok(grant)
}

pub(crate) async fn check(grant: &Grant) -> Result<()> {
    ensure!(crate::local_policy::route_targets_enabled(), POLICY);
    grant.validate()?;
    crate::bindings::validate_port(grant.port)?;
    let (kind, name) = restart_target(&grant.target)?;
    let (group, container) = owner::resolve(kind, name, &grant.protocol, grant.port).await?;
    ensure!(group == grant.group && container == grant.container, OWNER);
    owner::listener(grant)?;
    Ok(())
}

pub(crate) async fn publish(root: &Path, next: &Grants) -> Result<()> {
    validate(next)?;
    let old = load(root)?;
    for (id, grant) in next {
        if let Some(prior) = old.get(id) {
            ensure!(prior == grant, INVALID);
        } else {
            ensure!(!old.values().any(|g| g.listen == grant.listen), INVALID);
            check(grant).await?;
        }
    }
    units::transition(root, &old, next).await
}

pub(crate) use relay::serve;
pub(crate) use units::{check_removal, listening, remove};

#[cfg(test)]
#[path = "../tests/cases/route_guard.rs"]
mod tests;
