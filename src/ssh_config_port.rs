//! OpenSSH accepts multiple Port directives. Edit exactly one original
//! numeric value, or use the managed prefix when the default is implicit.
//! Never change ListenAddress, an administrator's socket unit, or a firewall.
use super::*;
use std::net::{IpAddr, SocketAddr};
use std::ops::Range;

const DIR: &str = "/etc/ssh/sshd_config.d";
const AMBIGUOUS: &str = "Смена порта требует одного числового Port без ручного ListenAddress. Проверьте sshd_config и sshd_config.d.";
const SOCKET: &str = "Порт задаётся через ssh.socket с отдельными правилами. Проверьте systemctl cat ssh.socket. Панель меняет только стандартный сокет с генератором OpenSSH.";
const GENERATOR: &str = "/usr/lib/systemd/system-generators/sshd-socket-generator";
pub(super) const SOCKET_QUERY: &[&str] = &[
    "show",
    "--no-pager",
    "--property=Id,LoadState,ActiveState,UnitFileState,Listen,Triggers,Accept,NeedDaemonReload,FragmentPath,DropInPaths",
    "--",
    "ssh.socket",
];

pub(super) fn path(name: &str) -> Result<PathBuf> {
    ensure!(
        name.ends_with(".conf")
            && !name.starts_with('.')
            && name.len() <= 255
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        AMBIGUOUS
    );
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
                let before = current.includes.files.get(name).context(DRIFT)?.clone();
                let mut after = before.clone();
                after.text.replace_range(range.clone(), &number);
                ensure!(
                    after.text.len() <= host::MAX as usize,
                    "Файл с портом SSH слишком большой"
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
    let include = include.to_str().context(AMBIGUOUS)?;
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

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Socket {
    pub port: u16,
    addresses: BTreeSet<IpAddr>,
}

impl Socket {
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
                )
                && matches!(
                    field("DropInPaths"),
                    "" | "/run/systemd/generator/ssh.socket.d/addresses.conf"
                ),
            SOCKET
        );
        let mut port = 0;
        let mut addresses = BTreeSet::new();
        for line in raw.lines().filter_map(|v| v.strip_prefix("Listen=")) {
            let addr = line
                .strip_suffix(" (Stream)")
                .and_then(|v| v.parse::<SocketAddr>().ok())
                .context(SOCKET)?;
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
        Ok(Self { port, addresses })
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
                "Проверьте владельца и адреса слушателя ssh.socket"
            );
        }
        ensure!(
            found == self.addresses,
            "Фактические адреса ssh.socket отличаются от настроек. Сверьте адреса и порт на сервере"
        );
        Ok(())
    }

    // Only the system-supplied generator may update ssh.socket. Prove the
    // addresses are unchanged after generator execution, before restarting.
    pub async fn activate(
        &self,
        port: u16,
        service_live: bool,
        recover_inactive: bool,
    ) -> Result<()> {
        host::run(host::CTL, &["daemon-reload"], 30, 8192)
            .await
            .context("Не удалось обновить настройки ssh.socket в systemd")?;
        let current = host::system_status(SOCKET_QUERY).await?;
        let actual = Self::parse(&current, false)?;
        ensure!(
            actual.port == port && actual.addresses == self.addresses,
            "Генератор ssh.socket не подтвердил порт и прежние адреса. Проверьте настройки службы"
        );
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
            .context("Не удалось переключить ssh.socket и ssh.service")?;
            let started = host::wait_ready(port).await?;
            ensure!(started.activation.as_ref() == Some(&actual), SOCKET);
            let lines = host::run("/usr/bin/ss", &["-H", "-ltnp"], 8, 2 * 1024 * 1024).await?;
            actual.bound(&lines, Some(started.pid))?;
        } else if recover_inactive || host::property(&current, "ActiveState") == Some("active") {
            // Startup recovery is ordered before ssh.service. Restore only
            // socket activation here; never wait for the service that waits on us.
            host::run(host::CTL, &["restart", "ssh.socket"], 30, 8192)
                .await
                .context("Не удалось вернуть прежний слушатель ssh.socket")?;
            let lines = host::run("/usr/bin/ss", &["-H", "-ltnp"], 8, 2 * 1024 * 1024).await?;
            actual.bound(&lines, None)?;
        }
        Ok(())
    }
}
