//! Turn approved ports into service endpoints. Never use a container address
//! from a browser, a prior release or the host's public Docker bindings.
use super::*;
use crate::{
    bindings,
    broker::{output, program},
    containers::docker,
};
use std::os::fd::AsRawFd;

pub(super) fn available(item: &Deployment, protocol: &str, port: u16) -> bool {
    let c = &item.config;
    if port == 0
        || matches!(
            c.template.as_str(),
            "adminer" | "adguard-home" | "headscale"
        )
    {
        return false;
    }
    if c.port == port && protocol == "tcp" {
        return c.template != "3x-ui";
    }
    if !matches!(c.template.as_str(), "" | "3x-ui")
        || c.method == Method::Systemd
        || c.template == "3x-ui" && (port == 2053 || protocol != "tcp")
    {
        return false;
    }
    let selected = |p: &&crate::deploy::ContainerPort| {
        p.target == port
            && (if p.protocol == Protocol::Tcp {
                "tcp"
            } else {
                "udp"
            }) == protocol
    };
    c.ports.iter().filter(selected).any(|p| !p.public)
        && !c.ports.iter().filter(selected).any(|p| p.public)
}

fn identity(item: &Deployment, previous: &mut String, edit: bool) -> Result<()> {
    // Only an explicit edit can introduce a binding during resolution.
    // An approved deployment advances its own identity in refresh().
    let id = if item.config.method == Method::Compose {
        item.runtime.lineage()
    } else {
        &item.runtime.release
    };
    ensure!(!id.is_empty() && (edit || previous == id), CHANGED);
    *previous = id.to_string();
    Ok(())
}

async fn primary(item: &Deployment) -> Result<(Ipv4Addr, u32)> {
    let name = crate::util::docker_name(
        item.runtime
            .primary
            .as_deref()
            .and_then(|v| v.strip_prefix("docker:"))
            .ok_or(INELIGIBLE)?,
    )?;
    let data=output(docker().args(["container","inspect","--format",
        r#"{{index .Config.Labels "io.arivo.instance"}}|{{.State.Pid}}|{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}"#,name]),5,512).await?;
    let mut parts = std::str::from_utf8(&data)?.trim().split('|');
    ensure!(
        parts.next() == Some(item.config.runtime().as_str()),
        INELIGIBLE
    );
    let pid = parts.next().ok_or(INELIGIBLE)?.parse::<u32>()?;
    let ip = parts.next().ok_or(INELIGIBLE)?.parse::<Ipv4Addr>()?;
    ensure!(
        parts.next().is_none() && ip.is_private() && pid > 1,
        INELIGIBLE
    );
    Ok((ip, pid))
}

pub(super) async fn bridge() -> Result<Ipv4Addr> {
    // Use Docker's persistent host bridge, independent of this Compose stack.
    // The compose gateway can disappear and be reassigned on recreation.
    let gateway = output(
        docker().args([
            "network",
            "inspect",
            "bridge",
            "--format",
            "{{range .IPAM.Config}}{{.Gateway}} {{end}}",
        ]),
        5,
        512,
    )
    .await
    .map_err(|_| ORIGIN)?;
    let address = std::str::from_utf8(&gateway)?
        .split_whitespace()
        .find_map(|s| s.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or(ORIGIN)?;
    Ok(address)
}

pub(super) async fn reserve(
    root: &Path,
    all: &Table,
    old: Option<&Rule>,
    draft: &Draft,
) -> Result<Origin> {
    let host = if draft.target.starts_with("grant:") {
        Ipv4Addr::LOCALHOST
    } else {
        bridge().await?
    };
    let address = if let Some(origin) = old
        .and_then(|r| r.origin.as_ref())
        .filter(|o| o.address.ip() == host)
    {
        origin.address
    } else {
        let reservations = runtime::reservations(root)?;
        let port = (31000u16..=31999)
            .find(|port| {
                check_port(all, *port, "tcp").is_ok()
                    && !all.contains_key(&format!(":{port}"))
                    && reservations.iter().all(|r| {
                        r.host != *port
                            && r.published != *port
                            && !r.ports.iter().any(|binding| {
                                binding.protocol == Protocol::Tcp && binding.host == *port
                            })
                    })
                    && TcpListener::bind((Ipv4Addr::UNSPECIFIED, *port)).is_ok()
            })
            .ok_or(ORIGIN)?;
        SocketAddr::from((host, port))
    };
    Ok(Origin {
        address,
        client: Ipv4Addr::LOCALHOST,
        backend: String::new(),
        paths: BTreeMap::new(),
    })
}

#[derive(Clone, Copy)]
pub(super) enum Resolution<'a> {
    Review,
    Confirm,
    Refresh(Option<&'a Deployment>),
}

impl Resolution<'_> {
    pub(super) fn retains_socket(
        self,
        active: bool,
        kind: Kind,
        previous: &str,
        next: &str,
    ) -> bool {
        matches!(self, Self::Refresh(None)) && active && kind != Kind::Http && previous == next
    }
}

pub(super) async fn resolve(
    root: &Path,
    route: &mut Route,
    grants: &Grants,
    phase: Resolution<'_>,
) -> Result<()> {
    let deploy = match phase {
        Resolution::Refresh(item) => item,
        _ => None,
    };
    let edit = matches!(phase, Resolution::Review);
    let rule = route.editor.as_deref_mut().ok_or(INVALID)?;
    let s = &rule.spec;
    let mut client = Ipv4Addr::LOCALHOST;
    let mut backend = String::new();
    if let Some(id) = s.target.strip_prefix("app:") {
        let item = bindings::application(root, id, deploy).await?;
        ensure!(available(&item, s.protocol(), s.port), INELIGIBLE);
        identity(&item, &mut rule.source_identity, edit)?;
        let addr = if s.kind == Kind::Udp {
            SocketAddr::from((primary(&item).await?.0, s.port))
        } else {
            bindings::endpoint(&item, s.port)?
        };
        if s.kind == Kind::Reality {
            ensure!(
                item.config.template == "3x-ui" && item.config.method == Method::Compose,
                INELIGIBLE
            );
            let ip = primary(&item).await?.0;
            ensure!(ip == addr.ip(), INELIGIBLE);
            client = ip;
        }
        backend = addr.to_string();
    } else if let Some(id) = rule.grant() {
        let grant = grants.get(id).ok_or(INELIGIBLE)?;
        ensure!(
            grant.port == s.port
                && grant.protocol == s.protocol()
                && (s.kind != Kind::Reality || grant.is_xray()),
            INELIGIBLE
        );
        ensure!(
            crate::local_policy::route_targets_enabled(),
            Msg("server.route_guard.invalid")
        );
        // The socket stays reserved during a target restart. Removing a
        // dedicated listener or private return path would restart the entire
        // gateway. Keep only the already bound transport on that same socket.
        // The relay verifies the actual owner before forwarding each flow.
        // An HTTP path still gets a blocking router if its service disappears.
        backend = format!("127.0.0.1:{}", grant.listen);
        if !phase.retains_socket(route.enabled, s.kind, &route.target, &backend) {
            route_guard::check(grant).await?;
        }
        ensure!(
            route_guard::listening(grant).await,
            Msg("server.route_guard.service")
        );
    } else {
        ensure!(s.kind == Kind::Dashboard || !s.redirect.is_empty(), INVALID);
    }
    if s.kind == Kind::Reality {
        let origin = rule.origin.as_mut().ok_or(ORIGIN)?;
        let landing = bindings::application(root, &s.landing, deploy).await?;
        ensure!(
            landing.config.template != "3x-ui" && landing.config.port != 0,
            INELIGIBLE
        );
        identity(&landing, &mut rule.landing_identity, edit)?;
        origin.backend = bindings::endpoint(&landing, landing.config.port)?.to_string();
        origin.paths.clone_from(&landing.runtime.path_targets);
        if !client.is_loopback() {
            ensure!(origin.address.ip() == bridge().await?, ORIGIN);
        }
        origin.client = client;
    }
    route.target = backend;
    route.enabled = s.enabled;
    Ok(())
}

async fn namespace(root: &Path, rule: &Rule, origin: &Origin) -> Result<fs::File> {
    let id = rule.spec.target.strip_prefix("app:").ok_or(ORIGIN)?;
    let item = bindings::application(root, id, None).await?;
    ensure!(
        item.config.template == "3x-ui" && item.runtime.lineage() == rule.source_identity,
        ORIGIN
    );
    let (ip, pid) = primary(&item).await?;
    ensure!(ip == origin.client, ORIGIN);
    // Keep an open descriptor across the second check. Reuse of a PID
    // cannot redirect nsenter to a different process after this point.
    let handle = fs::File::open(format!("/proc/{pid}/ns/net"))?;
    ensure!(primary(&item).await? == (ip, pid), ORIGIN);
    Ok(handle)
}

pub(super) async fn verify_origin(root: &Path, rule: &Rule) -> Result<()> {
    let origin = rule.origin.as_ref().ok_or(ORIGIN)?;
    let host = hostname(&rule.spec.host)?;
    let port = origin.address.port();
    let namespace = if origin.client.is_loopback() {
        None
    } else {
        Some(namespace(root, rule, origin).await?)
    };
    let mut command = if let Some(ns) = &namespace {
        // Only the network namespace changes. Run the host curl with a fixed
        // argument list, no container executable, DNS, shell or proxy.
        let mut cmd = program("/usr/bin/nsenter");
        cmd.arg(format!(
            "--net=/proc/{}/fd/{}",
            std::process::id(),
            ns.as_raw_fd()
        ))
        .args(["--", "/usr/bin/curl"]);
        cmd
    } else {
        program("/usr/bin/curl")
    };
    command.args([
        "-q",
        "--silent",
        "--noproxy",
        "*",
        "--max-time",
        "3",
        "--proto",
        "=https",
        "--http2",
        "--tlsv1.3",
        "--head",
        "--output",
        "/dev/null",
        "--write-out",
        "%{http_version} %{http_code}",
        "--resolve",
        &format!("{host}:{port}:{}", origin.address.ip()),
    ]);
    let authority;
    if host.ends_with(".test") {
        use std::io::Write;
        let mut ca = tempfile::NamedTempFile::new_in(root)?;
        ca.write_all(crate::gateway_tls::authority(root)?.as_bytes())?;
        authority = ca;
        command.arg("--cacert").arg(authority.path());
    } else if std::env::var_os("ARIVO_TRAEFIK_CA_SERVER").is_some()
        && let Some(file) = std::env::var_os("ARIVO_PROXY_CA_CERT")
    {
        command.arg("--cacert").arg(file);
    }
    command.arg(format!("https://{host}:{port}/"));
    let until = tokio::time::Instant::now() + Duration::from_secs(45);
    loop {
        if let Ok(raw) = output(&mut command, 5, 64).await
            && let Some(status) = std::str::from_utf8(&raw)?
                .strip_prefix("2 ")
                .and_then(|s| s.parse::<u16>().ok())
            && (200..500).contains(&status)
            && status != 403
        {
            return Ok(());
        }
        ensure!(tokio::time::Instant::now() < until, ORIGIN);
        tokio::time::sleep(Duration::from_millis(650)).await;
    }
}
