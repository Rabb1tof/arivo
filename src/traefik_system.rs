//! Only the pinned proxy and Arivo's own exact systemd units may be managed.
use super::*;
use crate::broker::{output, program};
use crate::routes::file_hash as hash;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

pub(super) const ACTIVE: &str = "/etc/arivo-traefik/active";
pub(super) const TOKEN: &str = "/etc/arivo-traefik/bridge.token";
pub(crate) const PROBE: &str = "/etc/arivo-traefik/probe.token";
const CONFIG: &str = "/etc/arivo-traefik";
const STATE: &str = "/var/lib/arivo-traefik";
const PRIVATE: &str = "/var/lib/private/arivo-traefik";
const LIB: &str = "/usr/local/lib/arivo";
const BRIDGE_HASH: &str = "/etc/arivo-traefik/bridge.sha256";

pub(super) const SERVICE: &str = "[Unit]
Description=Arivo managed Traefik HTTPS and TLS gateway
Wants=network-online.target
Requires=arivo-bridge.socket
After=network-online.target arivo-bridge.socket
[Service]
Type=exec
ExecStart=/usr/local/lib/arivo/traefik --configFile=/run/arivo-traefik/config/traefik.yml
DynamicUser=yes
StateDirectory=arivo-traefik
StateDirectoryMode=0700
RuntimeDirectory=arivo-traefik
RuntimeDirectoryMode=0700
BindReadOnlyPaths=/etc/arivo-traefik/active:/run/arivo-traefik/config
InaccessiblePaths=-/run/docker.sock
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
PrivateTmp=true
PrivateDevices=true
ProtectSystem=strict
ProtectHome=true
ProtectControlGroups=true
ProtectKernelTunables=true
ProtectKernelModules=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
UMask=0077
LimitCORE=0
Restart=on-failure
RestartSec=2
TimeoutStopSec=15
[Install]
WantedBy=multi-user.target
";

const SOCKET: &str = "[Unit]
Description=Arivo private Traefik bridge socket
[Socket]
ListenStream=127.0.0.1:28731
Accept=no
";

const HELPER: &str = "[Unit]
Description=Arivo private Traefik bridge
Requires=arivo-bridge.socket
After=arivo-bridge.socket
[Service]
Type=exec
ExecStart=/usr/local/lib/arivo/bridge bridge
LoadCredential=bridge:/etc/arivo-traefik/bridge.token
DynamicUser=yes
CapabilityBoundingSet=
NoNewPrivileges=true
PrivateTmp=true
PrivateDevices=true
ProtectSystem=strict
ProtectHome=true
ProtectControlGroups=true
ProtectKernelTunables=true
ProtectKernelModules=true
RestrictAddressFamilies=AF_INET
IPAddressDeny=any
IPAddressAllow=localhost
UMask=0077
LimitCORE=0
Restart=on-failure
RestartSec=1
";

const UNITS: [(&str, &str); 3] = [
    (UNIT, SERVICE),
    (BRIDGE_SOCKET, SOCKET),
    (BRIDGE_UNIT, HELPER),
];

// The first digest pins the GitHub release archive. The second pins its one
// executable, including on subsequent runs with no archive or network access.
fn release(arch: &str) -> Result<(&'static str, &'static str, &'static str)> {
    match arch {
        "x86_64" => Ok((
            "amd64",
            "363fd1d499dd6a17b9acab8650a254f9d3581f115c0d46c8f6ad21fc98743cd1",
            "7cf1b1e1abfae88f3786b3e3aad80360d9924d181e4aae49002dc9333148a95d",
        )),
        "aarch64" => Ok((
            "arm64",
            "eba6d6d2ba625e757aa1c4eb0556aff69427939defa769199e45792d4b6dea23",
            "39eac4bf20ab938ef581c20f6b8708bff28ea382d79ee02a21867bf4b808e999",
        )),
        _ => bail!(crate::language::Msg("server.gateway.traefik_arch")),
    }
}

fn owned(path: &Path, directory: bool) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.uid() == 0
            && meta.mode() & 0o022 == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        crate::language::Text {
            key: "server.checks.path_owner",
            args: serde_json::json!({"path": (path.display()).to_string()})
        }
    );
    Ok(true)
}

fn with_guard() -> String {
    SERVICE.replace(
        "Type=exec\nExecStart=",
        "Type=exec\nExecStartPre=+/usr/local/lib/arivo/bridge check-route-guards\nExecStart=",
    )
}

fn matches_unit(path: &str, expected: &str, actual: &str) -> bool {
    actual == expected || path == UNIT && actual == with_guard()
}

// A pre-0.20 binary recognizes only the exact original service. This check
// also covers an interrupted install before routes.json was committed.
pub(crate) fn guard_installed() -> Result<bool> {
    if !owned(Path::new(UNIT), false)? {
        return Ok(false);
    }
    let text = fs::read_to_string(UNIT)?;
    ensure!(
        matches_unit(UNIT, SERVICE, &text),
        crate::language::Msg("server.gateway.unit_owner")
    );
    Ok(text != SERVICE)
}

pub fn owned_unit() -> bool {
    UNITS.iter().all(|(path, text)| {
        owned(Path::new(path), false).unwrap_or_default()
            && fs::read_to_string(path).is_ok_and(|s| matches_unit(path, text, &s))
    })
}

pub(super) fn directory(path: &Path, mode: u32) -> Result<()> {
    if !owned(path, true)? {
        fs::create_dir(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

pub(super) async fn binary(root: &Path) -> Result<()> {
    let (arch, archive_hash, exe_hash) = release(std::env::consts::ARCH)?;
    let dir = Path::new(LIB);
    directory(dir, 0o755)?;
    if owned(Path::new(PROXY), false)? {
        ensure!(
            hash(Path::new(PROXY))? == exe_hash,
            crate::language::Text {
                key: "server.checks.traefik_version",
                args: serde_json::json!({"version": VERSION.to_string()})
            }
        );
        return Ok(());
    }

    let archive = root.join("traefik.tar.gz");
    if !owned(&archive, false)? {
        let url = format!(
            "https://github.com/traefik/traefik/releases/download/v{VERSION}/traefik_v{VERSION}_linux_{arch}.tar.gz"
        );
        let temp = tempfile::NamedTempFile::new_in(root)?;
        output(
            program("/usr/bin/curl")
                .args([
                    "--disable",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--max-filesize",
                    "100663296",
                    "-o",
                ])
                .arg(temp.path())
                .arg(url),
            120,
            1024,
        )
        .await
        .map_err(|e| crate::language::Msg("server.gateway.traefik_fetch").because(e))?;
        temp.persist(&archive)?;
    }
    if hash(&archive)? != archive_hash {
        fs::remove_file(archive)?;
        bail!(crate::language::Msg("server.gateway.archive_checksum"));
    }
    let stage = tempfile::tempdir_in(dir)?;
    output(
        program("/usr/bin/tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(stage.path())
            .args(["--no-same-owner", "--", "traefik"]),
        40,
        1024,
    )
    .await?;
    let executable = stage.path().join("traefik");
    ensure!(
        owned(&executable, false)? && hash(&executable)? == exe_hash,
        crate::language::Msg("server.gateway.traefik_checksum")
    );
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
    crate::routes::publish_binary(root, &executable, Path::new(PROXY))?;
    fs::remove_file(archive)?;
    Ok(())
}

fn identity(path: &str) -> Result<String> {
    let file = Path::new(path);
    if !owned(file, false)? {
        write_atomic(file, random_token(32), 0o600)?;
    }
    let token = fs::read_to_string(file)?;
    ensure!(
        token.len() == 43
            && token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        crate::language::Msg("server.gateway.traefik_key")
    );
    Ok(token)
}

pub(super) async fn systemctl(args: &[&str]) -> Result<()> {
    output(program("/usr/bin/systemctl").args(args), 30, 8192)
        .await
        .map_err(|e| {
            crate::language::Text {
                key: "server.network.systemctl",
                args: serde_json::json!({"args":args.join(" ")}),
            }
            .because(e)
        })?;
    Ok(())
}

pub(super) async fn autostart() -> Result<bool> {
    let response = output(
        program("/usr/bin/systemctl").args([
            "show",
            "--property=UnitFileState",
            "--value",
            super::SERVICE,
        ]),
        8,
        256,
    )
    .await?;
    match std::str::from_utf8(&response)?.trim() {
        "enabled" => Ok(true),
        "disabled" => Ok(false),
        _ => bail!(crate::language::Msg("server.gateway.unit_owner")),
    }
}

pub(super) fn checked_state(status: &str, path: &str, installed: bool) -> Result<bool> {
    let name = path.rsplit('/').next().unwrap();
    let field = |key| {
        status
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .unwrap_or("")
    };
    ensure!(
        field("Id=") == name
            && field("DropInPaths=").is_empty()
            && if installed {
                field("LoadState=") == "loaded"
                    && field("FragmentPath=") == path
                    && field("NeedDaemonReload=") == "no"
            } else {
                field("LoadState=") == "not-found" && field("FragmentPath=").is_empty()
            },
        crate::language::Text {
            key: "server.checks.override",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    Ok(field("ActiveState=") == "active")
}

// Detect aliases, stale files, runtime/generated units and drop-ins before
// touching a running gateway or installing a new service.
pub(super) async fn inspect() -> Result<bool> {
    let mut running = false;
    for (path, text) in UNITS {
        let file = Path::new(path);
        let name = path.rsplit('/').next().unwrap();
        let installed = owned(file, false)?;
        if installed {
            ensure!(
                matches_unit(path, text, &fs::read_to_string(file)?),
                crate::language::Text {
                    key: "server.checks.foreign",
                    args: serde_json::json!({"name": name.to_string()})
                }
            );
        }
        let status = output(
            program("/usr/bin/systemctl").args([
                "show",
                name,
                "-p",
                "Id,LoadState,ActiveState,FragmentPath,DropInPaths,NeedDaemonReload",
            ]),
            8,
            8192,
        )
        .await?;
        let active = checked_state(std::str::from_utf8(&status)?, path, installed)?;
        if path == UNIT {
            running = active;
        }
    }
    ensure!(
        !running || owned_unit(),
        crate::language::Msg("server.gateway.unit_owner")
    );
    Ok(running)
}

// Check the target paths while the old engine is still online. In particular
// StateDirectory must never adopt data left by an unrelated process.
pub(super) fn preflight() -> Result<()> {
    let config = Path::new(CONFIG);
    if owned(config, true)? {
        ensure!(
            config.metadata()?.mode() & 0o077 == 0
                && owned(Path::new(PROBE), false)?
                && owned(Path::new(TOKEN), false)?,
            crate::language::Text {
                key: "server.checks.foreign_dir",
                args: serde_json::json!({"path": CONFIG.to_string()})
            }
        );
        for (dir, allowed) in [
            (
                config,
                &["probe.token", "bridge.token", "bridge.sha256", "active"][..],
            ),
            (Path::new(ACTIVE), &["traefik.yml", "rules", "tls"][..]),
            (Path::new(DYNAMIC).parent().unwrap(), &["routes.yml"][..]),
        ] {
            if owned(dir, true)? {
                for entry in fs::read_dir(dir)? {
                    let entry = entry?;
                    let name = entry.file_name();
                    ensure!(
                        allowed.iter().any(|k| name == *k)
                            || name.to_string_lossy().starts_with(".tmp"),
                        crate::language::Text {
                            key: "server.checks.other_files",
                            args: serde_json::json!({"path": (dir.display()).to_string()})
                        }
                    );
                }
            }
        }
        for path in [FILE, DYNAMIC, BRIDGE_HASH] {
            owned(Path::new(path), false)?;
        }
        let tls = Path::new(ACTIVE).join("tls");
        if owned(&tls, true)? {
            for entry in fs::read_dir(&tls)? {
                let path = entry?.path();
                ensure!(
                    owned(&path, false)?
                        && (path
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".tmp")
                            || (path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .is_some_and(
                                    |s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
                                )
                                && matches!(
                                    path.extension().and_then(|s| s.to_str()),
                                    Some("ca" | "crt" | "key")
                                ))),
                    crate::language::Text {
                        key: "server.checks.other_files",
                        args: serde_json::json!({"path": (tls.display()).to_string()})
                    }
                );
            }
        }
    }
    owned(Path::new(LIB), true)?;
    if owned(Path::new(BRIDGE), false)? {
        ensure!(
            owned(Path::new(BRIDGE_HASH), false)?
                && hash(Path::new(BRIDGE))? == fs::read_to_string(BRIDGE_HASH)?,
            crate::language::Text {
                key: "server.checks.foreign_file",
                args: serde_json::json!({"path": BRIDGE.to_string()})
            }
        );
    }
    let state = Path::new(STATE);
    if state.is_symlink() || state.try_exists()? || Path::new(PRIVATE).try_exists()? {
        ensure!(
            owned_unit(),
            crate::language::Msg("server.gateway.storage_owner")
        );
        if state.is_symlink() {
            ensure!(
                matches!(
                    fs::read_link(state)?.to_str(),
                    Some("private/arivo-traefik" | PRIVATE)
                ),
                crate::language::Text {
                    key: "server.checks.link",
                    args: serde_json::json!({"path": STATE.to_string()})
                }
            );
        } else {
            crate::uninstall::check_tree(state)?;
        }
        crate::uninstall::check_tree(Path::new(PRIVATE))?;
        ensure!(
            !Path::new(ACME).is_symlink(),
            crate::language::Text {
                key: "server.checks.check_file",
                args: serde_json::json!({"path": ACME.to_string()})
            }
        );
    }
    crate::uninstall::check_tree(config)
}

pub(super) fn layout() -> Result<(String, String)> {
    let dir = Path::new(CONFIG);
    directory(dir, 0o700)?;
    let probe = identity(PROBE)?;
    let token = identity(TOKEN)?;
    for path in [
        ACTIVE,
        "/etc/arivo-traefik/active/rules",
        "/etc/arivo-traefik/active/tls",
    ] {
        directory(Path::new(path), 0o755)?;
    }
    Ok((probe, token))
}

// Change only one of Arivo's two exact unit variants. Revert on failed
// reload or verification, but never overwrite an intervening replacement.
pub(super) async fn replace_guard<F: std::future::Future<Output = Result<()>>>(
    path: &Path,
    protect: bool,
    reload: impl Fn() -> F,
) -> Result<()> {
    let failure = crate::language::Msg("server.gateway.unit_owner");
    ensure!(crate::routes::trusted_file(path)?, failure);
    let prior = fs::read_to_string(path)?;
    ensure!(matches_unit(UNIT, SERVICE, &prior), failure);
    let desired = if protect {
        with_guard()
    } else {
        SERVICE.to_owned()
    };
    if prior == desired {
        return Ok(());
    }
    let result = async {
        write_atomic(path, &desired, 0o644)?;
        reload().await?;
        ensure!(
            crate::routes::trusted_file(path)? && fs::read_to_string(path)? == desired,
            failure
        );
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if let Err(error) = result {
        ensure!(crate::routes::trusted_file(path)?, failure);
        let current = fs::read_to_string(path)?;
        if current != prior {
            ensure!(current == desired, failure);
            write_atomic(path, prior, 0o644)?;
            reload().await?;
        }
        return Err(error);
    }
    Ok(())
}

pub(super) async fn set_guard(protect: bool) -> Result<()> {
    inspect().await?;
    ensure!(
        owned_unit(),
        crate::language::Msg("server.gateway.unit_owner")
    );
    replace_guard(Path::new(UNIT), protect, || async {
        systemctl(&["daemon-reload"]).await?;
        inspect().await?;
        Ok(())
    })
    .await
}

pub(super) async fn install_units(protect: bool) -> Result<()> {
    let executable = Path::new("/proc/self/exe");
    let current = executable.metadata()?;
    let normal = Path::new("/usr/local/bin/arivo");
    let retained = !owned(normal, false)?;
    let binary = if retained {
        Path::new("/usr/local/lib/arivo/renew")
    } else {
        normal
    };
    ensure!(
        owned(binary, false)?,
        crate::language::Msg("server.gateway.no_binary")
    );
    let installed = binary.metadata()?;
    // The signed standalone uninstaller runs a verified temporary copy.
    // Only the exact installed bytes may preserve an existing gateway.
    ensure!(
        (current.dev(), current.ino()) == (installed.dev(), installed.ino())
            || (!retained && owned_unit() && hash(executable)? == hash(binary)?),
        crate::language::Msg("server.gateway.installed_cli")
    );
    let bridge = Path::new(BRIDGE);
    let hash_file = Path::new(BRIDGE_HASH);
    let exists = owned(bridge, false)?;
    if retained {
        let marker = Path::new("/var/lib/arivo-executor/kept-apps");
        ensure!(
            owned_unit()
                && owned(marker, false)?
                && fs::read_to_string(marker)?.trim() == "Arivo"
                && exists
                && owned(hash_file, false)?
                && hash(bridge)? == fs::read_to_string(hash_file)?,
            crate::language::Msg("server.gateway.installed_apps")
        );
        // The retained timer may refresh routes, never install or replace code.
        return Ok(());
    }
    let previous = if exists {
        Some(fs::read_to_string(hash_file)?)
    } else {
        None
    };
    let next = hash(executable)?;
    let replace = previous.as_ref() != Some(&next);
    if replace {
        write_atomic(bridge, fs::read(executable)?, 0o755)?;
        write_atomic(hash_file, next, 0o600)?;
    }
    if !owned_unit() {
        for (path, text) in UNITS {
            if !owned(Path::new(path), false)? {
                write_atomic(Path::new(path), text, 0o644)?;
            }
        }
        systemctl(&["daemon-reload"]).await?;
        inspect().await?;
    } else if replace && exists {
        // The socket stays owned by systemd while the helper changes.
        systemctl(&["try-restart", "arivo-bridge.service"]).await?;
    }
    if protect && !guard_installed()? {
        set_guard(true).await?;
    }
    Ok(())
}

pub fn check_removal() -> Result<()> {
    if !owned_unit() {
        return Ok(());
    }
    preflight()?;
    let (_, _, exe_hash) = release(std::env::consts::ARCH)?;
    if owned(Path::new(PROXY), false)? {
        ensure!(
            hash(Path::new(PROXY))? == exe_hash,
            crate::language::Text {
                key: "server.checks.check_file",
                args: serde_json::json!({"path": PROXY.to_string()})
            }
        );
    }
    Ok(())
}

pub async fn remove() -> Result<()> {
    if !owned_unit() {
        return Ok(());
    }
    check_removal()?;
    super::stop(Path::new(crate::gateway::ROOT)).await?;
    check_removal()?;
    for path in [UNIT, BRIDGE_UNIT, BRIDGE_SOCKET, PROXY, BRIDGE] {
        if owned(Path::new(path), false)? {
            fs::remove_file(path)?;
        }
    }
    let state = Path::new(STATE);
    if state.is_symlink() {
        fs::remove_file(state)?;
    } else {
        crate::uninstall::purge_tree(state)?;
    }
    crate::uninstall::purge_tree(Path::new(PRIVATE))?;
    crate::uninstall::purge_tree(Path::new(CONFIG))?;
    let _ = fs::remove_dir(LIB);
    systemctl(&["daemon-reload"]).await
}
