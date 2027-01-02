//! OpenSSH accepts multiple Port directives. Edit exactly one original
//! numeric value, or use the managed prefix when the default is implicit.
//! A single dual-stack socket override can follow the same port. Never
//! change listen addresses, socket options, the base unit or a firewall.
use super::*;
use std::net::{IpAddr, SocketAddr};
use std::ops::Range;

const DIR: &str = "/etc/ssh/sshd_config.d";
const AMBIGUOUS: crate::language::Msg = crate::language::Msg("server.ssh.port_ambiguous");
const SOCKET: crate::language::Msg = crate::language::Msg("server.ssh.socket_custom");
const GENERATOR: &str = "/usr/lib/systemd/system-generators/sshd-socket-generator";
const GENERATED: &str = "/run/systemd/generator/ssh.socket.d/addresses.conf";
const SOCKET_DIR: &str = "/etc/systemd/system/ssh.socket.d";
pub(super) const SOCKET_QUERY: &[&str] = &[
    "show",
    "--no-pager",
    "--property=Id,LoadState,ActiveState,UnitFileState,Listen,Triggers,Accept,BindIPv6Only,NeedDaemonReload,FragmentPath,DropInPaths",
    "--",
    "ssh.socket",
];

fn conf_name(name: &str) -> bool {
    name.ends_with(".conf")
        && !name.starts_with('.')
        && name.len() <= 255
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

pub(super) fn path(name: &str) -> Result<PathBuf> {
    ensure!(conf_name(name), AMBIGUOUS);
    Ok(host::path(DIR).join(name))
}

// Locate the argument without changing indentation, comments, quoting,
// line endings, or the order of the administrator's other directives.
fn argument(raw: &str, key: &str) -> Option<Range<usize>> {
    let line = raw.trim_start();
    if !line
        .split([' ', '\t', '='])
        .next()?
        .trim()
        .eq_ignore_ascii_case(key)
    {
        return None;
    }
    let rest = line[key.len()..].trim_start_matches([' ', '\t', '=']);
    let start = raw.len() - rest.len();
    let value = rest.split('#').next()?.trim_end();
    let range = start..start + value.len();
    Some(
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            range.start + 1..range.end - 1
        } else {
            range
        },
    )
}

#[derive(Default)]
pub(super) enum Source {
    #[default]
    Managed,
    Main(Range<usize>),
    Included(String, Range<usize>),
}

pub(super) struct Edit {
    pub name: String,
    pub before: host::Document,
    pub after: host::Document,
}

impl Source {
    pub fn inspect(base: &str, includes: &host::Includes, port: u16) -> Result<Self> {
        let mut found = Self::Managed;
        for (name, doc) in std::iter::once(("", base)).chain(
            includes
                .files
                .iter()
                .map(|(name, file)| (name.as_str(), file.text.as_str())),
        ) {
            let mut offset = 0;
            for line in doc.split_inclusive('\n') {
                ensure!(argument(line, "listenaddress").is_none(), AMBIGUOUS);
                if let Some(span) = argument(line, "port") {
                    ensure!(
                        matches!(found, Self::Managed) && line[span.clone()] == port.to_string(),
                        AMBIGUOUS
                    );
                    let value = offset + span.start..offset + span.end;
                    found = if name.is_empty() {
                        Self::Main(value)
                    } else {
                        path(name)?;
                        Self::Included(name.into(), value)
                    };
                }
                offset += line.len();
            }
        }
        Ok(found)
    }

    pub fn label(&self) -> String {
        match self {
            Self::Included(name, _) => format!("{DIR}/{name}"),
            _ => host::MAIN.into(),
        }
    }

    pub fn edit(
        &self,
        current: &Snapshot,
        candidate: &mut String,
        port: u16,
    ) -> Result<Option<Edit>> {
        let number = port.to_string();
        match self {
            Self::Managed => Ok(None),
            Self::Main(range) => {
                let (overlay, body) = Overlay::extract(candidate)?;
                ensure!(body == current.base, DRIFT);
                let mut next = body.to_owned();
                next.replace_range(range.clone(), &number);
                *candidate = overlay.render(&next)?;
                Ok(None)
            }
            Self::Included(name, range) => {
                let before = current.includes.files.get(name).ok_or(DRIFT)?.clone();
                let mut after = before.clone();
                after.text.replace_range(range.clone(), &number);
                ensure!(
                    after.text.len() <= host::MAX as usize,
                    crate::language::Msg("server.ssh.port_file")
                );
                Ok(Some(Edit {
                    name: name.clone(),
                    before,
                    after,
                }))
            }
        }
    }
}

// For a drop-in trial, point a private validation copy of the main file at
// the checked set of includes. sshd must see the candidate instead of the
// live port. No file outside this temporary directory is written.
pub(super) fn validation_file(
    dir: &Path,
    main: &str,
    edit: Option<(&str, &host::Document)>,
) -> Result<PathBuf> {
    let file = dir.join("sshd_config");
    let Some((name, replacement)) = edit else {
        write_atomic(&file, main, 0o600)?;
        return Ok(file);
    };
    path(name)?;
    let (overlay, base) = Overlay::extract(main)?;
    let includes = host::includes(base, None)?;
    ensure!(includes.files.contains_key(name), DRIFT);
    let shadow = dir.join("parts");
    fs::create_dir(&shadow)?;
    for (entry, doc) in includes.files {
        let chosen = if entry == name { replacement } else { &doc };
        write_atomic(&shadow.join(entry), &chosen.text, 0o600)?;
    }
    let include = shadow.join("*.conf");
    let include = include.to_str().ok_or(AMBIGUOUS)?;
    ensure!(
        include
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_/.-*".contains(&c)),
        AMBIGUOUS
    );
    let mut rewritten = String::new();
    let mut found = false;
    for raw in base.split_inclusive('\n') {
        let mut line = raw.to_owned();
        if let Some(span) = argument(raw, "include") {
            ensure!(!found && &raw[span.clone()] == policy::INCLUDE, AMBIGUOUS);
            line.replace_range(span, include);
            found = true;
        }
        rewritten.push_str(&line);
    }
    ensure!(found, DRIFT);
    write_atomic(&file, overlay.render(&rewritten)?, 0o600)?;
    Ok(file)
}

// Match both the manager's effective drop-ins and the directory on disk.
// A file added since the last daemon-reload must not acquire control as a
// side effect of arming recovery. Never accept a path from the request.
fn socket_directory(expected: Option<&str>) -> Result<PathBuf> {
    let dir = host::path(SOCKET_DIR);
    if expected.is_none() && !dir.is_symlink() && !dir.try_exists()? {
        return Ok(dir);
    }
    host::trusted(dir.parent().ok_or(SOCKET)?, true)?;
    host::trusted(&dir, true)?;
    let mut found = false;
    for (index, item) in fs::read_dir(&dir)?.enumerate() {
        ensure!(index < 128, SOCKET);
        let name = item?.file_name();
        if name.as_encoded_bytes().ends_with(b".conf") {
            ensure!(!found && expected.is_some_and(|s| name == s), SOCKET);
            found = true;
        }
    }
    ensure!(found == expected.is_some(), SOCKET);
    Ok(dir)
}

pub(super) fn socket_path(name: &str) -> Result<PathBuf> {
    ensure!(conf_name(name) && name != "addresses.conf", SOCKET);
    Ok(socket_directory(Some(name))?.join(name))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DropIn {
    name: String,
    file: host::Document,
}

impl DropIn {
    // This deliberately isn't a general-purpose systemd parser. Require one
    // reset, one explicit wildcard per family and the separate IPv6 binding.
    // Even formatting, comments and trailing newlines survive the edit.
    fn retarget(&self, before: u16, after: u16) -> Result<Self> {
        ensure!(
            before != 0
                && after != 0
                && self.file.mode & 0o111 == 0
                && self.file.text.len() <= 16 * 1024,
            SOCKET
        );
        let mut section = false;
        let mut reset = false;
        let mut separate = false;
        let mut families = BTreeSet::new();
        let mut out = String::new();
        let old = before.to_string();
        for raw in self.file.text.split_inclusive('\n') {
            let line = raw.trim_end_matches(['\n', '\r', ' ', '\t']);
            ensure!(!line.ends_with('\\') && !line.contains('\r'), SOCKET);
            let body = line.trim_start_matches([' ', '\t']);
            if body.is_empty() || body.starts_with(['#', ';']) {
                out.push_str(raw);
                continue;
            }
            if !section {
                ensure!(body == "[Socket]", SOCKET);
                section = true;
            } else {
                let (key, value) = body.split_once('=').ok_or(SOCKET)?;
                match (
                    key.trim_end_matches([' ', '\t']),
                    value.trim_start_matches([' ', '\t']),
                ) {
                    ("BindIPv6Only", "ipv6-only") if !separate => separate = true,
                    ("ListenStream", "") if !reset => reset = true,
                    ("ListenStream", stream) if reset => {
                        let address = stream.strip_suffix(&old).ok_or(SOCKET)?;
                        ensure!(
                            matches!(address, "0.0.0.0:" | "[::]:") && families.insert(address),
                            SOCKET
                        );
                        out.push_str(&line[..line.len() - old.len()]);
                        out.push_str(&after.to_string());
                        out.push_str(&raw[line.len()..]);
                        continue;
                    }
                    _ => bail!(SOCKET),
                }
            }
            out.push_str(raw);
        }
        ensure!(
            separate && families.len() == 2 && out.len() <= 16 * 1024,
            SOCKET
        );
        Ok(Self {
            name: self.name.clone(),
            file: host::Document {
                text: out,
                mode: self.file.mode,
            },
        })
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Socket {
    pub port: u16,
    addresses: BTreeSet<IpAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    drop_in: Option<DropIn>,
}

impl Socket {
    pub fn dual_stack(&self) -> bool {
        self.addresses.len() == 2
    }

    pub fn source(&self) -> Option<String> {
        self.drop_in
            .as_ref()
            .map(|d| format!("{SOCKET_DIR}/{}", d.name))
    }

    pub fn edit(&self, port: u16) -> Result<Option<Edit>> {
        let Some(drop_in) = &self.drop_in else {
            return Ok(None);
        };
        let revised = drop_in.retarget(self.port, port)?;
        Ok(Some(Edit {
            name: revised.name,
            before: drop_in.file.clone(),
            after: revised.file,
        }))
    }

    pub fn expect(&self, actual: &Self, port: u16) -> Result<()> {
        let drop_in = self
            .drop_in
            .as_ref()
            .map(|d| d.retarget(self.port, port))
            .transpose()?;
        ensure!(
            actual.port == port && actual.addresses == self.addresses && actual.drop_in == drop_in,
            crate::language::Msg("server.ssh.generator")
        );
        Ok(())
    }

    pub fn parse(raw: &str, active: bool) -> Result<Self> {
        let field = |name| host::property(raw, name).unwrap_or("");
        ensure!(
            field("Id") == "ssh.socket"
                && field("LoadState") == "loaded"
                && field("UnitFileState") == "enabled"
                && (!active || field("ActiveState") == "active")
                && field("NeedDaemonReload") == "no"
                && field("Triggers") == "ssh.service"
                && field("Accept") == "no"
                && matches!(
                    field("FragmentPath"),
                    "/usr/lib/systemd/system/ssh.socket" | "/lib/systemd/system/ssh.socket"
                ),
            SOCKET
        );
        let mut port = 0;
        let mut addresses = BTreeSet::new();
        for line in raw.lines().filter_map(|v| v.strip_prefix("Listen=")) {
            let addr = line
                .strip_suffix(" (Stream)")
                .and_then(|v| v.parse::<SocketAddr>().ok())
                .ok_or(SOCKET)?;
            ensure!(
                addr.ip().is_unspecified()
                    && addr.port() != 0
                    && (port == 0 || port == addr.port())
                    && addresses.insert(addr.ip()),
                SOCKET
            );
            port = addr.port();
        }
        ensure!(port > 0, SOCKET);
        ensure!(
            host::trusted(&host::path(GENERATOR), false).is_ok_and(|m| m.mode() & 0o111 != 0),
            SOCKET
        );
        for prefix in ["/etc", "/run", "/usr/local/lib"] {
            let custom = host::path(&format!(
                "{prefix}/systemd/system-generators/sshd-socket-generator"
            ));
            ensure!(
                matches!(fs::symlink_metadata(custom),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                SOCKET
            );
        }
        let paths = field("DropInPaths")
            .split_ascii_whitespace()
            .collect::<Vec<_>>();
        let drop_in = match paths.as_slice() {
            [] | [GENERATED] => {
                socket_directory(None)?;
                None
            }
            [custom] | [GENERATED, custom] => {
                ensure!(
                    addresses.len() == 2 && field("BindIPv6Only") == "ipv6-only",
                    SOCKET
                );
                let name = custom
                    .strip_prefix(SOCKET_DIR)
                    .and_then(|v| v.strip_prefix('/'))
                    .ok_or(SOCKET)?;
                let file = host::read(&socket_path(name)?)?;
                let drop_in = DropIn {
                    name: name.into(),
                    file,
                };
                drop_in.retarget(port, port)?;
                Some(drop_in)
            }
            _ => bail!(SOCKET),
        };
        Ok(Self {
            port,
            addresses,
            drop_in,
        })
    }

    // daemon-reload can change Listen in systemd before the kernel has
    // switched ports. Verify every expected listener and its actual owners.
    pub fn bound(&self, lines: &str, pid: Option<u32>) -> Result<()> {
        let mut found = BTreeSet::new();
        for line in lines.lines() {
            let Some(address) = line
                .split_ascii_whitespace()
                .nth(3)
                .and_then(|s| s.parse::<SocketAddr>().ok())
                .filter(|s| s.port() == self.port)
            else {
                continue;
            };
            ensure!(
                line.contains("\"systemd\",pid=1,")
                    && pid.is_none_or(|id| line.contains(&format!("\"sshd\",pid={id},")))
                    && found.insert(address.ip()),
                crate::language::Msg("server.ssh.socket_owner")
            );
        }
        ensure!(
            found == self.addresses,
            crate::language::Msg("server.ssh.socket_drift")
        );
        Ok(())
    }

    // Prove both the effective addresses and the exact local file after
    // generator execution, before restarting. Return whether the socket
    // must keep listening, including when PID 1 alone owns it at boot.
    pub async fn activate(
        &self,
        port: u16,
        service_live: bool,
        recover_inactive: bool,
    ) -> Result<bool> {
        host::run(host::CTL, &["daemon-reload"], 30, 8192)
            .await
            .map_err(|error| crate::language::Msg("server.ssh.socket_update").because(error))?;
        let current = host::system_status(SOCKET_QUERY).await?;
        let actual = Self::parse(&current, false)?;
        self.expect(&actual, port)?;
        if service_live {
            let service = host::service().await?;
            ensure!(service.activation.as_ref() == Some(&actual), SOCKET);
            host::run(
                host::CTL,
                &["restart", "ssh.socket", "ssh.service"],
                35,
                8192,
            )
            .await
            .map_err(|error| crate::language::Msg("server.ssh.socket_switch").because(error))?;
            let started = host::wait_ready(port).await?;
            ensure!(started.activation.as_ref() == Some(&actual), SOCKET);
            let lines = host::run("/usr/bin/ss", &["-H", "-ltnp"], 8, 2 * 1024 * 1024).await?;
            actual.bound(&lines, Some(started.pid))?;
        } else if recover_inactive || host::property(&current, "ActiveState") == Some("active") {
            // Startup recovery is ordered before ssh.service. Restore only
            // socket activation here; never wait for the service that waits on us.
            host::run(host::CTL, &["restart", "ssh.socket"], 30, 8192)
                .await
                .map_err(|error| {
                    crate::language::Msg("server.ssh.socket_restore").because(error)
                })?;
            let lines = host::run("/usr/bin/ss", &["-H", "-ltnp"], 8, 2 * 1024 * 1024).await?;
            actual.bound(&lines, None)?;
        } else {
            ensure!(
                host::property(&current, "ActiveState") == Some("inactive"),
                SOCKET
            );
            return Ok(false);
        }
        Ok(true)
    }
}
