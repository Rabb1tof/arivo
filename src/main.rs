mod access;
mod advisories;
mod api;
mod auth;
mod backups;
mod bindings;
mod bridge;
mod broker;
mod caddy_probe;
mod catalog;
mod cert;
mod chart;
mod cleanup;
mod client_access;
mod code_profiles;
mod compose;
mod compose_link;
mod connections;
mod containers;
mod dependencies;
mod dependency_edit;
mod dependency_update;
mod deploy;
mod deploy_tools;
mod diagnosis;
mod disks;
mod docker_events;
mod docker_inventory;
mod external;
mod fleet;
mod gateway;
mod gateway_tls;
mod install;
mod keys;
mod lan;
pub mod language;
mod linux_accounts;
mod local_policy;
mod logs;
mod metrics;
mod netchange;
mod network_templates;
mod node;
mod notify;
mod observation;
mod packages;
mod peer;
mod permission;
mod personal;
mod placement;
mod ports;
mod problem;
mod recipes;
mod requests;
mod review_text;
mod rollout;
mod routes;
mod runtime;
mod schedule;
mod services;
mod software;
mod sources;
mod ssh_access;
mod ssh_admin;
mod ssh_config;
mod ssh_diagnostics;
mod ssh_identity;
mod ssh_protection;
mod ssh_terminal;
mod startup;
mod store;
mod systemd;
mod tasks;
mod template_update;
mod templates;
mod timeline;
mod topology;
mod trace;
mod traefik;
mod uninstall;
mod update;
mod util;
mod versions;

use crate::{node::Node, store::Store};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};
use tokio::sync::watch;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(
        long,
        env = "ARIVO_HOME",
        global = true,
        default_value = "/var/lib/arivo"
    )]
    home: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Install a verified binary and its systemd units
    Install {
        #[command(flatten)]
        permissions: local_policy::Choice,
        /// Install missing Docker Engine, Compose, Buildx, Git, SSH client, restic and smartmontools.
        #[arg(long)]
        with_tools: bool,
        /// HTTP gateway for this server, installed only on demand.
        #[arg(long, value_enum)]
        proxy: Option<gateway::Engine>,
        /// Explicitly allow unencrypted HTTP at this host IP (requires --proxy none).
        #[arg(long, conflicts_with_all=["local","public_ip","accept_acme","agent","lan_host"])]
        http_ip: Option<std::net::Ipv4Addr>,
        #[arg(long, default_value_t = 8731)]
        port: u16,
        #[arg(long, conflicts_with = "public_ip")]
        local: bool,
        #[arg(long)]
        public_ip: Option<std::net::IpAddr>,
        /// Additional private IP of the host forwarding to this installation.
        #[arg(long, conflicts_with_all=["local","public_ip","agent","accept_acme"])]
        lan_host: Option<std::net::Ipv4Addr>,
        #[arg(long)]
        agent: bool,
        #[arg(long)]
        accept_acme: bool,
        /// Run the panel as an unprivileged container on the server's Docker Engine.
        #[arg(long, conflicts_with_all=["native","agent"])]
        docker: bool,
        /// Run the panel directly as a system service.
        #[arg(long, conflicts_with_all=["docker","agent"])]
        native: bool,
    },
    /// Resume an interrupted return to the saved installation locally as root.
    RecoverReinstall,
    /// Inspect or change the allowed actions locally as root.
    Settings {
        /// Display the current permissions without prompting.
        #[arg(long)]
        show: bool,
        #[command(flatten)]
        choice: local_policy::Choice,
    },
    /// Enable private HTTPS for a local panel and show its addresses.
    Lan {
        /// Include this private IPv4 address of a forwarding host in the certificate.
        #[arg(long, conflicts_with_all=["off","status"])]
        host: Option<std::net::Ipv4Addr>,
        /// Remove the private listener and keep localhost.
        #[arg(long, conflicts_with = "status")]
        off: bool,
        /// Only print current addresses and the local certificate fingerprint.
        #[arg(long)]
        status: bool,
    },
    /// Inspect interrupted removals on this machine, or finish a reviewed removal.
    Removals {
        /// Full instance ID from the local list.
        #[arg(long, requires = "expected")]
        finish: Option<String>,
        /// The exact review ID returned by arivo removals.
        #[arg(long, requires = "finish")]
        expected: Option<String>,
        #[arg(long, requires = "finish", conflicts_with = "delete_data")]
        keep_data: bool,
        #[arg(long, requires = "finish")]
        delete_data: bool,
    },
    /// Remove Arivo and local Arivo deployments. Requires confirmation.
    Uninstall {
        /// Leave managed workloads, their data and their app routes running.
        #[arg(long)]
        keep_apps: bool,
        /// List the affected resources without making changes.
        #[arg(long)]
        dry_run: bool,
        /// Confirm the displayed plan non-interactively.
        #[arg(long)]
        yes: bool,
    },
    #[command(hide = true)]
    Certificate { ip: std::net::IpAddr },
    #[command(hide = true)]
    Health {
        #[arg(long)]
        config: PathBuf,
    },
    /// Verify the signed release channel, show status, or apply an upgrade
    Update {
        #[arg(value_enum,default_value_t=update::Op::Apply)]
        action: update::Op,
        /// Choose a signed release source without rewriting the installation channel.
        #[arg(long,value_enum,default_value_t=update::Track::Installed)]
        track: update::Track,
        #[arg(long)]
        expected: Option<String>,
        #[arg(long, hide = true)]
        request_id: Option<uuid::Uuid>,
    },
    /// Restore a compatible previous binary while keeping current data
    Rollback,
    /// Register the local agent using a one-time invitation on stdin
    Join {
        #[arg(long)]
        control: bool,
        #[arg(long, requires = "control")]
        updates: bool,
        #[arg(long)]
        yes: bool,
        /// Replace an old, revoked invitation only after the new handshake succeeds
        #[arg(long)]
        replace: bool,
    },
    /// Connect to the hub as an agent
    Agent {
        #[arg(long, env = "ARIVO_BROKER")]
        broker: Option<PathBuf>,
    },
    /// Start the unprivileged web panel
    Serve {
        #[arg(long, default_value = "127.0.0.1:8731", env = "ARIVO_LISTEN")]
        listen: SocketAddr,
        /// Explicit opt-in for a plain HTTP listener on a specific IPv4 address.
        #[arg(long, env="ARIVO_HTTP_IP", conflicts_with_all=["lan","origin","cert","internal_port"])]
        http_ip: Option<std::net::Ipv4Addr>,
        #[arg(long, env = "ARIVO_LAN", conflicts_with_all=["cert","origin","internal_port"])]
        lan: Option<String>,
        #[arg(long, env = "ARIVO_INTERNAL_PORT")]
        internal_port: Option<u16>,
        /// External origin (for a TLS reverse proxy)
        #[arg(long, env = "ARIVO_ORIGIN")]
        origin: Option<String>,
        #[arg(long, env = "ARIVO_CERT", requires = "key")]
        cert: Option<PathBuf>,
        #[arg(long, env = "ARIVO_KEY", requires = "cert")]
        key: Option<PathBuf>,
        #[arg(long, env = "ARIVO_BROKER")]
        broker: Option<PathBuf>,
    },
    /// Print a ten-minute one-time owner activation code on the local console
    SetupCode {
        #[arg(long)]
        recover: bool,
    },
    #[command(hide = true)]
    PasswordWorker,
    #[command(hide = true)]
    AptWorker,
    #[command(hide = true)]
    Bridge,
    #[command(hide = true)]
    SshConfigRecover {
        #[arg(long, conflicts_with = "ticket")]
        boot: bool,
        #[arg(long, required_unless_present = "boot")]
        ticket: Option<String>,
    },
    #[command(hide = true)]
    NetworkRecover {
        #[arg(long, conflicts_with = "ticket")]
        boot: bool,
        #[arg(long, required_unless_present = "boot")]
        ticket: Option<String>,
    },
    #[command(hide = true)]
    SshPublic {
        #[arg(long)]
        user: String,
    },
    #[command(hide = true)]
    GatewayRenew,
    #[command(hide = true)]
    Broker {
        #[arg(long)]
        uid: u32,
        #[arg(long, default_value = "/var/lib/arivo-executor")]
        root: PathBuf,
    },
}
fn database(home: &Path) -> Result<Store> {
    std::fs::create_dir_all(home)?;
    let meta = std::fs::symlink_metadata(home)?;
    use std::os::unix::fs::MetadataExt;
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0,
        crate::language::Msg("server.installer.data")
    );
    Store::open(&home.join("arivo.sqlite"))
}

fn main() -> Result<()> {
    // SAFETY: process initialization, before creating any threads.
    unsafe { libc::umask(0o077) };
    let args = Cli::parse();
    if matches!(args.command, Command::PasswordWorker) {
        return auth::password_worker();
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(4)
        .thread_keep_alive(std::time::Duration::from_secs(8))
        .build()?
        .block_on(start(args))
}

async fn start(args: Cli) -> Result<()> {
    match args.command {
        Command::PasswordWorker => unreachable!(),
        Command::AptWorker => packages::apt_worker().await?,
        Command::Settings { choice, show } => local_policy::settings(choice, show)?,
        Command::Removals {
            finish,
            expected,
            keep_data,
            delete_data,
        } => {
            ensure!(
                install::root() && args.home == Path::new("/var/lib/arivo"),
                crate::language::Msg("server.installer.admin")
            );
            let root = Path::new(gateway::ROOT);
            let result = if let (Some(id), Some(expected)) = (finish, expected) {
                ensure!(
                    keep_data != delete_data,
                    crate::language::Msg("server.installer.confirm")
                );
                local_policy::authorize(&broker::Task::FinishRemoval {
                    id: id.clone(),
                    expected: expected.clone(),
                    delete_data,
                })?;
                uninstall::recovery::finish(root, &id, &expected, delete_data).await?
            } else {
                local_policy::authorize(&broker::Task::PendingRemovals)?;
                uninstall::recovery::list(root)?
            };
            util::print_line(serde_json::to_string_pretty(&result)?)?;
        }
        Command::Uninstall {
            keep_apps,
            dry_run,
            yes,
        } => {
            ensure!(
                args.home == Path::new("/var/lib/arivo"),
                crate::language::Msg("server.installer.system")
            );
            uninstall::uninstall(keep_apps, dry_run, yes).await?;
        }
        Command::Update {
            action,
            track,
            expected,
            request_id,
        } => {
            let out = update::perform(action, expected.as_deref(), request_id, track).await?;
            util::print_line(serde_json::to_string_pretty(&out)?)?;
        }
        Command::RecoverReinstall => {
            update::reinstall::resume().await?;
        }
        Command::Rollback => {
            update::perform(update::Op::Rollback, None, None, update::Track::Installed).await?;
        }
        Command::Join {
            control,
            updates,
            yes,
            replace,
        } => fleet::join(&args.home, control, updates, yes, replace).await?,
        Command::Agent { broker } => {
            ensure!(
                !install::root(),
                crate::language::Msg("server.installer.agent_root")
            );
            let db = database(&args.home)?;
            let node = Node::new(db, args.home, broker);
            node.requests
                .start(node.db.clone(), node.broker.clone())
                .await?;
            let (stop, rx) = watch::channel(false);
            let sampler = tokio::spawn(node.metrics.clone().run(rx));
            tokio::spawn(node.clone().discovery());
            tokio::spawn(node.clone().maintenance_loop());
            let mut sig =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            tokio::select! {r=fleet::run_agent(node)=>r?,_=tokio::signal::ctrl_c()=>(),_=sig.recv()=>()}
            let _ = stop.send(true);
            sampler.await?;
        }
        Command::Install {
            permissions,
            with_tools,
            proxy,
            http_ip,
            port,
            local,
            public_ip,
            lan_host,
            agent,
            accept_acme,
            docker,
            native,
        } => {
            let mode = if docker {
                Some("docker")
            } else if native {
                Some("native")
            } else {
                None
            };
            install::install(install::Options {
                permissions,
                with_tools,
                port,
                local,
                public_ip,
                agent,
                accept_acme,
                lan_host,
                requested: mode,
                proxy,
                http_ip,
            })
            .await?;
        }
        Command::SshPublic { user } => ssh_access::read_public(&user).await?,
        Command::Bridge => bridge::serve().await?,
        Command::SshConfigRecover { boot, ticket } => {
            ensure!(
                install::root(),
                crate::language::Msg("server.installer.ssh_admin")
            );
            ssh_config::recover(gateway::ROOT.as_ref(), ticket.as_deref(), boot).await?
        }
        Command::NetworkRecover { boot, ticket } => {
            netchange::recover(gateway::ROOT.as_ref(), ticket.as_deref(), boot).await?
        }
        Command::GatewayRenew => gateway_tls::renew(gateway::ROOT.as_ref()).await?,
        Command::Lan { host, off, status } => lan::configure(host, off, status).await?,
        Command::Certificate { ip } => cert::renew(&args.home, ip).await?,
        Command::Health { config } => install::health(&config).await?,
        Command::Broker { uid, root } => broker::serve(uid, &root).await?,
        Command::SetupCode { recover } => {
            if install::root() && args.home == Path::new("/var/lib/arivo") {
                let mut cmd = std::process::Command::new("/usr/sbin/runuser");
                cmd.args(["-u", "arivo", "--", "/usr/local/bin/arivo", "setup-code"]);
                if recover {
                    cmd.arg("--recover");
                }
                ensure!(
                    cmd.status()?.success(),
                    crate::language::Msg("server.installer.code")
                );
                return Ok(());
            }
            let code = auth::issue(&database(&args.home)?, recover).await?;
            util::print_line(code)?;
        }
        Command::Serve {
            http_ip,
            listen,
            lan,
            origin,
            cert,
            key,
            broker,
            internal_port,
        } => {
            // SAFETY: geteuid has no arguments.
            ensure!(
                unsafe { libc::geteuid() } != 0,
                crate::language::Msg("server.installer.root")
            );
            ensure!(
                listen.ip().is_loopback() || cert.is_some(),
                crate::language::Msg("server.installer.certificate")
            );
            let db = database(&args.home)?;
            let (stop, rx) = watch::channel(false);
            let node = Node::new(db.clone(), args.home, broker);
            let sampler = tokio::spawn(node.metrics.clone().run(rx.clone()));
            tokio::spawn(node.clone().discovery());
            tokio::spawn(node.clone().maintenance_loop());
            let endpoint = if let Some(option) = lan {
                ensure!(
                    listen.ip() == std::net::Ipv4Addr::LOCALHOST,
                    crate::language::Msg("server.installer.loopback")
                );
                match lan::prepare(&db, listen.port(), &option, None).await {
                    Ok(endpoint) => Some(endpoint),
                    Err(e) => {
                        eprintln!("Вход по IP не активирован: {e}");
                        None
                    }
                }
            } else {
                None
            };
            let http_listener = if let Some(ip) = http_ip {
                install::plain_address(ip)?;
                ensure!(
                    listen.ip().is_loopback() && listen.port() >= 1024,
                    crate::language::Msg("server.installer.localhost")
                );
                Some(tokio::net::TcpListener::bind((ip, listen.port())).await?)
            } else {
                None
            };
            let app = api::router(
                node.clone(),
                listen,
                http_ip
                    .map(|ip| format!("http://{ip}:{}", listen.port()))
                    .or(origin),
                cert.is_some(),
                internal_port,
                endpoint,
            )
            .await?;
            if let Some(listener) = http_listener {
                let expected = listener.local_addr()?.to_string();
                let external = app
                    .clone()
                    .layer(axum::Extension(api::HttpIpListener(expected)));
                tokio::spawn(async move {
                    let _ = axum::serve(
                        listener,
                        external.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .await;
                });
            }
            if cert.is_some()
                && let Some(port) = internal_port
            {
                let local = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
                let local_app = app.clone();
                tokio::spawn(async move {
                    let _ = axum::serve(
                        local,
                        local_app.into_make_service_with_connect_info::<peer::Connection>(),
                    )
                    .await;
                });
            }
            let handle = axum_server::Handle::new();
            let shutdown = handle.clone();
            tokio::spawn(async move {
                let mut sig =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("signal");
                tokio::select! { _=tokio::signal::ctrl_c()=>(),_=sig.recv()=>() }
                shutdown.graceful_shutdown(Some(std::time::Duration::from_secs(2)));
            });
            eprintln!("Arivo {} · {listen}", env!("CARGO_PKG_VERSION"));
            let result = if let (Some(cert), Some(key)) = (cert, key) {
                let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key).await?;
                let reload = tls.clone();
                tokio::spawn(async move {
                    let mut sig =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
                            .unwrap();
                    while sig.recv().await.is_some() {
                        if let Err(e) = reload.reload_from_pem_file(&cert, &key).await {
                            eprintln!("TLS: {e}")
                        }
                    }
                });
                axum_server::bind_rustls(listen, tls)
                    .handle(handle)
                    .serve(
                        app.layer(axum::Extension(api::TlsListener))
                            .into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .await
            } else {
                axum_server::bind(listen)
                    .handle(handle)
                    .serve(app.into_make_service_with_connect_info::<peer::Connection>())
                    .await
            };
            let _ = stop.send(true);
            sampler.await.context("collector")?;
            result?;
        }
    }
    Ok(())
}
