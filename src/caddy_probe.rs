//! Compare Caddy's live HTTP application with the same renderer used to deploy
//! it. A single admin request covers every listener, host, path and upstream.
use crate::{
    broker::{output, program},
    routes::{self, Route},
    traefik::candidate_unit,
    util::write_atomic,
};
#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    time::{Duration, Instant},
};

const MAX: usize = 32 * 1024 * 1024;
type Routes = BTreeMap<String, Route>;

fn active(all: &Routes) -> Result<bool> {
    let mut routes = all.values().filter(|r| r.enabled && !r.external).peekable();
    let any = routes.peek().is_some();
    ensure!(
        !routes.any(|r| r.tcp),
        crate::language::Msg("server.gateway.tcp_in_use")
    );
    Ok(any)
}

async fn adapt(binary: &str, dir: &Path, all: &Routes) -> Result<Value> {
    if binary == routes::PROXY {
        let exe = fs::symlink_metadata(binary)?;
        ensure!(
            exe.uid() == 0 && exe.is_file() && exe.mode() & 0o022 == 0,
            crate::language::Msg("server.gateway.caddy_binary")
        );
    }
    let path = dir.join("Caddyfile");
    let mut text = routes::render(all)?;
    // The local renewal/uninstall CLI does not necessarily inherit the
    // broker's port overrides. Reuse just the validated numeric pair.
    if std::env::var_os("ARIVO_PROXY_HTTP_PORT").is_none()
        && std::env::var_os("ARIVO_PROXY_HTTPS_PORT").is_none()
        && let Ok(old) = fs::read_to_string(routes::FILE)
        && let Some((head, _)) = old.split_once("\n}\n")
    {
        let (http, https) = routes::listener_ports()?;
        for (key, current) in [("http_port", http), ("https_port", https)] {
            if let Some(port) = head
                .lines()
                .find_map(|s| s.trim().strip_prefix(&format!("{key} ")))
            {
                let port = port.parse::<u16>()?;
                ensure!(port > 0, crate::language::Msg("server.gateway.caddy_port"));
                text = text.replacen(
                    &format!("  {key} {current}\n"),
                    &format!("  {key} {port}\n"),
                    1,
                );
            }
        }
    }
    write_atomic(&path, text, 0o600)?;
    let bytes = output(
        program(binary)
            .env("HOME", dir)
            .current_dir(dir)
            .args(["adapt", "--adapter", "caddyfile", "--config"])
            .arg(&path),
        15,
        MAX,
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.caddy_rejected").because(e))?;
    let mut config: Value = serde_json::from_slice(&bytes)?;
    let http = config["apps"]["http"].take();
    ensure!(
        http["servers"].as_object().is_some_and(|s| !s.is_empty()),
        crate::language::Msg("server.gateway.caddy_listen")
    );
    Ok(http)
}

fn isolate(mut http: Value, dir: &Path) -> Result<Value> {
    let mut sockets = Vec::new();
    let servers = http["servers"]
        .as_object_mut()
        .ok_or(crate::language::Msg("server.gateway.caddy_servers"))?;
    for server in servers.values_mut() {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let routes = server["routes"].take();
        // Copy only the HTTP handlers, never TLS policies, issuers, storage or
        // live admin settings. No real backend calls are needed for validation.
        *server = json!({"listen":[socket.local_addr()?],"routes":routes,
                       "automatic_https":{"disable":true}});
        sockets.push(socket);
    }
    Ok(json!({
        "admin":{"listen":format!("unix/{}",dir.join("admin.sock").display()),"config":{"persist":false}},
        "storage":{"module":"file_system","root":dir.join("data")},
        "apps":{"http":{"servers":servers}}
    }))
}

fn listeners(http: &Value) -> Result<BTreeMap<&str, &Value>> {
    let mut map = BTreeMap::new();
    let web = format!(":{}", http["http_port"].as_u64().unwrap_or(80));
    for server in http["servers"]
        .as_object()
        .ok_or(crate::language::Msg("server.gateway.caddy_servers"))?
        .values()
    {
        let addresses = server["listen"]
            .as_array()
            .ok_or(crate::language::Msg("server.gateway.caddy_address"))?;
        ensure!(
            addresses.len() == 1,
            crate::language::Msg("server.gateway.caddy_unexpected")
        );
        let address = addresses[0]
            .as_str()
            .ok_or(crate::language::Msg("server.gateway.caddy_address_bad"))?;
        let routes = &server["routes"];
        ensure!(
            routes.as_array().is_some_and(|r| !r.is_empty()),
            crate::language::Text {
                key: "server.checks.caddy",
                args: serde_json::json!({"address": address.to_string()})
            }
        );
        // HTTP-01 handlers for the panel IP and transferred certificates
        // are probed by a request with an unpredictable token before renewal.
        if address == web
            && routes.as_array().is_some_and(|items| {
                items.iter().all(|route| {
                    route["match"][0]["host"][0].as_str().is_some_and(|host| {
                        host.trim_matches(['[', ']'])
                            .parse::<std::net::IpAddr>()
                            .is_ok()
                            || (!host.ends_with(".test")
                                && crate::util::hostname(host).is_ok()
                                && http["servers"].as_object().is_some_and(|servers| {
                                    servers.values().any(|site| {
                                        site["listen"][0] != web
                                            && site["routes"].as_array().is_some_and(|rules| {
                                                rules
                                                    .iter()
                                                    .any(|rule| rule["match"][0]["host"][0] == host)
                                            })
                                    })
                                }))
                    }) && route["handle"][0]["routes"][0]["match"][0]["path"][0]
                        == "/.well-known/acme-challenge/*"
                })
            })
        {
            continue;
        }
        ensure!(
            map.insert(address, routes).is_none(),
            crate::language::Msg("server.gateway.caddy_duplicate")
        );
    }
    Ok(map)
}

fn accepted(expected: &Value, actual: &Value) -> Result<()> {
    let expected = listeners(expected)?;
    let active = listeners(actual)?;
    ensure!(
        !expected.is_empty() && active.len() == expected.len(),
        crate::language::Msg("server.gateway.caddy_unconfirmed")
    );
    for (address, rules) in expected {
        ensure!(
            active.get(address) == Some(&rules),
            crate::language::Text {
                key: "server.checks.caddy_routes",
                args: serde_json::json!({"address": address.to_string()})
            }
        );
    }
    Ok(())
}

fn admin_client(socket: &Path) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .unix_socket(socket.to_path_buf())
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?)
}

async fn confirm(socket: &Path, expected: &Value, timeout: Duration) -> Result<()> {
    let client = admin_client(socket)?;
    let deadline = Instant::now() + timeout;
    loop {
        let result = async {
            let mut response = client
                .get("http://localhost/config/apps/http")
                .send()
                .await?
                .error_for_status()?;
            let mut data = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    data.len() + chunk.len() <= MAX,
                    crate::language::Msg("server.gateway.caddy_size")
                );
                data.extend_from_slice(&chunk);
            }
            accepted(expected, &serde_json::from_slice(&data)?)
        }
        .await;
        if result.is_ok() || Instant::now() >= deadline {
            return result
                .map_err(|e| crate::language::Msg("server.gateway.caddy_routes").because(e));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn managed_socket() -> Result<&'static Path> {
    let socket = Path::new("/run/arivo-caddy/admin.sock");
    let meta = fs::symlink_metadata(socket)
        .map_err(|e| crate::language::Msg("server.gateway.caddy_admin").because(e))?;
    let parent = fs::symlink_metadata(socket.parent().unwrap())?;
    ensure!(
        routes::owned_unit()
            && parent.is_dir()
            && parent.mode() & 0o077 == 0
            && meta.file_type().is_socket()
            && meta.uid() != 0
            && meta.uid() == parent.uid(),
        crate::language::Msg("server.gateway.caddy_socket_owner")
    );
    Ok(socket)
}

pub(crate) async fn verify(all: &Routes) -> Result<()> {
    if !active(all)? {
        return Ok(());
    }
    let socket = managed_socket()?;
    let temp = tempfile::tempdir()?;
    let expected = adapt(routes::PROXY, temp.path(), all).await?;
    confirm(socket, &expected, Duration::from_secs(3)).await
}

const GRACE: &str = "http://localhost/config/apps/http/grace_period";

// Caddy 2.11.9 also bounds outstanding requests from previous configurations
// by the current grace period on exit. persist_config off keeps the change
// in memory. An interrupted handover may leave the old process running.
async fn set_grace(socket: &Path, marker: &Path, undo: bool) -> Result<()> {
    use reqwest::header::{ETAG, IF_MATCH};
    let client = admin_client(socket)?;
    // Refuse to save a temporary limit into an unexpected autosave config.
    let persist: Value = client
        .get("http://localhost/config/admin/config/persist")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if persist != false {
        return Ok(());
    }
    let response = client.get(GRACE).send().await?.error_for_status()?;
    let tag = response
        .headers()
        .get(ETAG)
        .ok_or(crate::language::Msg("server.gateway.caddy_etag"))?
        .clone();
    let current: Value = response.json().await?;
    let change = if undo {
        if current != "5s" || !marker.is_file() {
            return Ok(());
        }
        client.delete(GRACE)
    } else {
        if !current.is_null() {
            return Ok(());
        }
        write_atomic(marker, "5s", 0o600)?;
        client.post(GRACE).json("5s")
    };
    let response = change.header(IF_MATCH, tag).send().await?;
    if response.status() == reqwest::StatusCode::PRECONDITION_FAILED && !undo {
        // The value belongs to a concurrent writer. Do not undo it later.
        fs::remove_file(marker)?;
    }
    response.error_for_status()?;
    let active: Value = client
        .get(GRACE)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    ensure!(
        if undo {
            active.is_null()
        } else {
            active == "5s"
        },
        crate::language::Msg("server.gateway.caddy_timeout")
    );
    Ok(())
}

pub(crate) async fn handover_grace(folder: &Path, undo: bool) {
    let marker = folder.join("caddy-grace");
    if undo && !marker.is_file() {
        return;
    }
    // Older builds or a trial already offline must still be stoppable.
    if let Ok(socket) = managed_socket()
        && let Err(error) = set_grace(socket, &marker, undo).await
    {
        eprintln!(
            "{}: {error}",
            crate::language::Msg("server.network.caddy_timeout")
        );
    }
}

pub(crate) async fn candidate(root: &Path, all: &Routes) -> Result<()> {
    if !active(all)? {
        return Ok(());
    }
    let temp = tempfile::tempdir_in(root)?;
    let http = adapt(routes::PROXY, temp.path(), all).await?;
    let dir = candidate_unit::runtime();
    let config = isolate(http, &dir)?;
    let file = temp.path().join("candidate.json");
    write_atomic(&file, serde_json::to_vec(&config)?, 0o444)?;
    let mounted = dir.join("candidate.json");
    candidate_unit::run(
        &dir,
        &file,
        "candidate.json",
        &[
            routes::PROXY,
            "run",
            "--config",
            mounted
                .to_str()
                .ok_or(crate::language::Msg("server.gateway.caddy_path"))?,
        ],
        confirm(
            &dir.join("admin.sock"),
            &config["apps"]["http"],
            Duration::from_secs(8),
        ),
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.caddy_test").because(e))
}

#[cfg(test)]
#[path = "../tests/cases/caddy_probe.rs"]
mod tests;
