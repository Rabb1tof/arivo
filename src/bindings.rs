//! Custom routes bind to a managed identity, never to a user-provided socket.
//! A manually parked rule stays in the inventory but stops reserving its name.
use crate::{
    broker::{output, program, restart_target},
    deploy::{Deployment, Method},
    gateway::{self, Engine},
    routes::{self, Route},
    runtime,
    util::{field, hostname, ident, text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    time::Duration,
};

pub(crate) fn custom(route: &Route) -> bool {
    route.instance.starts_with("@tcp:") || route.instance.starts_with("@http:")
}
// A project may itself be named "docker" or "systemd". These prefixes
// refer to external services only inside the custom route namespace.
fn external_target(target: &str) -> bool {
    target.starts_with("docker:") || target.starts_with("systemd:")
}
pub(crate) fn belongs_to(route: &Route, id: &str) -> bool {
    route.instance == id
        || route
            .editor
            .as_deref()
            .is_some_and(|rule| rule.belongs_to(id))
        || (custom(route)
            && !external_target(id)
            && route
                .instance
                .split_once(':')
                .is_some_and(|(_, target)| target == id))
}
pub(crate) fn name(raw: &str) -> Result<String> {
    let value = raw
        .trim()
        .strip_suffix('.')
        .unwrap_or(raw.trim())
        .to_ascii_lowercase();
    Ok(hostname(&value)?.to_owned())
}
pub fn conflicts(routes: &BTreeMap<String, Route>, host: &str, owner: &str) -> Result<()> {
    let key = name(host)?;
    crate::node_routes::conflicts(routes, &key, owner)?;
    if let Some(other) = routes.get(&key).filter(|r| r.instance != owner) {
        let message = if other.instance == "@panel" {
            "server.network.panel_conflict"
        } else if other.tcp {
            "server.network.sni_conflict"
        } else {
            "server.network.app_conflict"
        };
        bail!(crate::language::Text {
            key: message,
            args: json!({"host":key,"owner":other.instance.trim_start_matches('@')})
        })
    }
    Ok(())
}

pub fn describe(all: &BTreeMap<String, Route>) -> Vec<Value> {
    all.iter()
        .filter(|(_, r)| custom(r))
        .map(|(key, r)| {
            let target = r.instance.split_once(':').unwrap().1;
            json!({"host":r.host,"kind":if r.tcp{"tcp"}else{"http"},"target":target,
          "port":r.binding_port,
          "enabled":key==&r.host,"reachable":r.enabled})
        })
        .collect()
}

// Report only how much of a name the node editor reserves. An unavailable
// backend still owns its rule. A path can share a site, but not a panel name.
pub(crate) fn route_domains(all: &BTreeMap<String, Route>) -> BTreeMap<&str, &'static str> {
    let mut names = BTreeMap::new();
    for editor in all.values().filter_map(|r| r.editor.as_deref()) {
        let spec = &editor.spec;
        if !spec.enabled || spec.host.is_empty() {
            continue;
        }
        if spec.kind == crate::node_routes::Kind::Http && spec.path != "/" {
            names.entry(spec.host.as_str()).or_insert("path");
        } else {
            names.insert(spec.host.as_str(), "host");
        }
    }
    names
}

pub(crate) fn validate_target_port(port: u16) -> Result<()> {
    ensure!(
        port > 0
            && !matches!(
                port,
                22 | 2375 | 2376 | 2379 | 2380 | 4243 | 6443 | 8731..=8733 | 10250 | 28731 | 28732
            ),
        crate::language::Msg("server.gateway.reserved_target")
    );
    Ok(())
}
pub(crate) fn validate_port(port: u16) -> Result<()> {
    validate_target_port(port)?;
    for (path, prefixes) in [(
        "/etc/arivo/panel.env",
        &["ARIVO_LISTEN=", "ARIVO_INTERNAL_PORT="][..],
    )] {
        if let Ok(env) = std::fs::read_to_string(path) {
            for value in env
                .lines()
                .filter_map(|s| prefixes.iter().find_map(|p| s.strip_prefix(p)))
            {
                ensure!(
                    value.rsplit(':').next().and_then(|v| v.parse::<u16>().ok()) != Some(port),
                    crate::language::Msg("server.gateway.port_panel")
                );
            }
        }
    }
    Ok(())
}

async fn systemd_endpoint(unit: &str, port: u16) -> Result<SocketAddr> {
    ensure!(
        port >= 1024
            && !matches!(
                port,
                1800 | 2019 | 3306 | 5432 | 6379 | 9200 | 11211 | 27017
            ),
        crate::language::Msg("server.gateway.local_port")
    );
    let raw = output(
        program("/usr/bin/systemctl").args(["show", "--property=MainPID", "--value", "--", unit]),
        5,
        256,
    )
    .await?;
    let pid = std::str::from_utf8(&raw)?.trim().parse::<u32>()?;
    ensure!(pid > 1, crate::language::Msg("server.gateway.unit_stopped"));
    let raw = output(
        program("/usr/bin/ss").args(["-H", "-ltnp", "sport", "=", &format!(":{port}")]),
        6,
        65536,
    )
    .await?;
    let text = std::str::from_utf8(&raw)?;
    let own = format!("pid={pid},");
    let addr = format!("127.0.0.1:{port}");
    let mut listeners = text
        .lines()
        .filter(|s| s.split_ascii_whitespace().nth(3) == Some(&addr));
    ensure!(
        listeners.next().is_some_and(|s| s.contains(&own)) && listeners.next().is_none(),
        crate::language::Msg("server.gateway.unit_local")
    );
    Ok(addr.parse()?)
}

fn container_address(data: &Value, port: u16) -> Result<SocketAddr> {
    ensure!(
        data["State"]["Running"] == true,
        crate::language::Msg("server.gateway.container_stopped")
    );
    let mode = field(&data["HostConfig"], "NetworkMode");
    ensure!(
        !matches!(mode, "host" | "none")
            && !mode.starts_with("container:")
            && data["HostConfig"]["Privileged"] != true,
        crate::language::Msg("server.gateway.isolated")
    );
    // Engine 28 can retain a bare Compose expose entry in Config while
    // NetworkSettings normalizes it to N/tcp. Only TCP may omit the suffix.
    let keys = [format!("{port}/tcp"), port.to_string()];
    ensure!(
        keys.iter().any(|key| data["Config"]["ExposedPorts"]
            .get(key)
            .is_some_and(Value::is_object)),
        crate::language::Msg("server.gateway.expose")
    );
    let internal = |bindings: &Value| {
        bindings.is_null()
            || bindings.as_array().is_some_and(|a| {
                a.iter()
                    .all(|v| matches!(field(v, "HostIp"), "127.0.0.1" | "::1"))
            })
    };
    ensure!(
        data["HostConfig"]["PublishAllPorts"] != true
            && keys
                .iter()
                .all(|key| internal(&data["NetworkSettings"]["Ports"][key])
                    && internal(&data["HostConfig"]["PortBindings"][key])),
        crate::language::Msg("server.gateway.close_direct")
    );
    let networks = data["NetworkSettings"]["Networks"]
        .as_object()
        .ok_or(crate::language::Msg("server.gateway.networks"))?;
    let ip = networks
        .values()
        .find_map(|n| {
            field(n, "IPAddress")
                .parse::<Ipv4Addr>()
                .ok()
                .filter(|ip| ip.is_private() && ip.to_string() != field(n, "Gateway"))
        })
        .ok_or(crate::language::Msg("server.gateway.own_ip"))?;
    Ok(SocketAddr::from((ip, port)))
}

async fn resolve(
    root: &Path,
    target: &str,
    port: u16,
    deploy: Option<&Deployment>,
) -> Result<SocketAddr> {
    validate_port(port)?;
    if external_target(target) {
        let (kind, id) = restart_target(target)?;
        if kind == "docker" {
            let item = crate::external::find(id).await?;
            crate::external::allowed(root, &item)?;
            return container_address(&item, port);
        }
        ensure!(
            crate::external::granted(root, target, target),
            crate::language::Msg("server.gateway.enable_management")
        );
        return systemd_endpoint(id, port).await;
    }
    let item = application(root, target, deploy).await?;
    endpoint(&item, port)
}

pub(crate) async fn application(
    root: &Path,
    target: &str,
    deploy: Option<&Deployment>,
) -> Result<Deployment> {
    let (project, instance) = target
        .split_once(':')
        .ok_or(crate::language::Msg("server.gateway.choose_instance"))?;
    ident(project)?;
    ident(instance)?;
    let item = if let Some(it) = deploy.filter(|it| it.config.id() == target) {
        it.clone()
    } else {
        let mut current = runtime::active(root, target)?;
        if current.config.method != Method::Systemd {
            crate::containers::resolve_endpoints(&mut current).await?;
        } else if current.runtime.running {
            let unit = format!("{}.service", current.config.runtime());
            output(
                program("/usr/bin/systemctl").args(["is-active", "--quiet", &unit]),
                5,
                512,
            )
            .await
            .map_err(|e| crate::language::Msg("server.gateway.service_stopped").because(e))?;
        }
        current
    };
    ensure!(
        item.runtime.running && !item.runtime.publication_pending,
        crate::language::Msg("server.gateway.not_published")
    );
    ensure!(
        !matches!(
            item.config.template.as_str(),
            "adminer" | "adguard-home" | "headscale"
        ),
        crate::language::Msg("server.gateway.no_extra")
    );
    Ok(item)
}

pub(crate) fn endpoint(item: &Deployment, port: u16) -> Result<SocketAddr> {
    validate_port(port)?;
    if let Some(target) = item.runtime.tcp_targets.get(&port) {
        let endpoint = routes::upstream(target)?;
        ensure!(
            endpoint.port() == port && !endpoint.ip().is_loopback(),
            crate::language::Msg("server.gateway.tcp_changed")
        );
        return Ok(endpoint);
    }
    ensure!(
        item.config.port == port && item.config.template != "3x-ui",
        crate::language::Msg("server.gateway.check_instance")
    );
    let endpoint = routes::upstream(
        item.runtime
            .endpoint
            .as_deref()
            .ok_or(crate::language::Msg("server.gateway.address_missing"))?,
    )?;
    ensure!(
        endpoint.port() == port
            || (endpoint.ip().is_loopback() && item.config.host_port() == endpoint.port()),
        crate::language::Msg("server.gateway.app_port_changed")
    );
    Ok(endpoint)
}

async fn reachable(addr: SocketAddr) -> bool {
    tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(addr))
        .await
        .is_ok_and(|v| v.is_ok())
}
fn key(host: &str, enabled: bool) -> String {
    if enabled {
        host.to_owned()
    } else {
        format!("~{host}")
    }
}

pub async fn refresh(root: &Path, all: &mut BTreeMap<String, Route>, item: Option<&Deployment>) {
    crate::node_routes::refresh(root, all, item).await;
    for (k, r) in all.iter_mut().filter(|(k, r)| custom(r) && *k == &r.host) {
        let Some((_, target)) = r.instance.split_once(':') else {
            continue;
        };
        if item.is_some_and(|v| !belongs_to(r, &v.config.id())) {
            continue;
        }
        let Some(port) = r.binding_port else {
            r.enabled = false;
            continue;
        };
        if let Ok(addr) = resolve(root, target, port, item).await {
            r.target = addr.to_string();
            r.enabled = true;
        } else {
            r.enabled = false;
        }
        debug_assert_eq!(k, &r.host);
    }
}

pub async fn dispatch(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let host = name(text(data, "host")?)?;
    let mut all = routes::list(root)?;
    let previous = if op == "route-save" {
        field(data, "previous")
    } else {
        &host
    };
    let mut old = None;
    let mut is_enabled = false;
    if !previous.is_empty() {
        let previous = name(previous)?;
        let slot = [previous.clone(), key(&previous, false)]
            .into_iter()
            .find(|k| all.get(k).is_some_and(custom))
            .ok_or(crate::language::Msg("server.gateway.extra_missing"))?;
        is_enabled = slot == previous;
        old = all.remove(&slot);
    }
    let summary = match op {
        "route-check" => {
            let r = old.ok_or(crate::language::Msg("server.gateway.route_missing"))?;
            let target = r.instance.split_once(':').unwrap().1;
            let resolved = resolve(
                root,
                target,
                r.binding_port
                    .ok_or(crate::language::Msg("server.gateway.port"))?,
                None,
            )
            .await;
            let available = match &resolved {
                Ok(addr) => reachable(*addr).await,
                Err(_) => false,
            };
            let reason = resolved
                .err()
                .map(|e| crate::problem::short_detail(&e, 360));
            return Ok(
                json!({"host":host,"target":target,"enabled":is_enabled,"reachable":available,
                "reason":reason.as_ref().map(ToString::to_string),"labels":{"reason":reason}}),
            );
        }
        "route-delete" => {
            if let Some(expected) = data.get("expected") {
                let r = old.ok_or(crate::language::Msg("server.gateway.route_missing"))?;
                ensure!(
                    expected
                        == &json!({
                            "kind": if r.tcp { "tcp" } else { "http" },
                            "target":r.instance.split_once(':').unwrap().1,
                            "port":r.binding_port, "enabled":is_enabled,
                        }),
                    crate::language::Msg("server.gateway.route_changed")
                );
            }
            crate::language::Text {
                key: "server.network.deleted",
                args: serde_json::json!({"host":host}),
            }
        }
        "route-save" => {
            let tcp = match text(data, "kind")? {
                "http" => false,
                "tcp" => true,
                _ => bail!(crate::language::Msg("server.gateway.sni")),
            };
            let target = text(data, "target")?;
            let port = serde_json::from_value::<u16>(data["port"].clone())?;
            let enabled = data["enabled"]
                .as_bool()
                .ok_or(crate::language::Msg("server.gateway.route_state"))?;
            let engine = gateway::engine(root)?;
            ensure!(
                !enabled || engine != Engine::None,
                crate::language::Msg("server.gateway.enable_proxy")
            );
            ensure!(
                !(tcp && enabled) || engine == Engine::Traefik,
                crate::language::Msg("server.gateway.tls_sni")
            );
            ensure!(
                tcp || target.starts_with("systemd:") || target.starts_with("docker:"),
                crate::language::Msg("server.gateway.app_domain")
            );
            ensure!(
                !all.contains_key(&key(&host, false)),
                crate::language::Msg("server.gateway.route_saved")
            );
            if enabled {
                conflicts(&all, &host, "")?;
                ensure!(
                    routes::managed_listener(&all)?,
                    crate::language::Msg("server.gateway.ports_busy")
                );
            }
            ensure!(
                all.values().filter(|r| custom(r)).count() < 128,
                crate::language::Msg("server.gateway.route_limit")
            );
            let instance = format!("@{}:{target}", if tcp { "tcp" } else { "http" });
            let addr = if !enabled
                && old
                    .as_ref()
                    .is_some_and(|r| r.instance == instance && r.binding_port == Some(port))
            {
                old.unwrap().target
            } else {
                let addr = resolve(root, target, port, None).await?;
                ensure!(
                    reachable(addr).await,
                    crate::language::Msg("server.gateway.not_accepting")
                );
                addr.to_string()
            };
            all.insert(
                key(&host, enabled),
                Route {
                    host: host.clone(),
                    instance,
                    target: addr,
                    redirect_to: None,
                    paths: Default::default(),
                    external: false,
                    enabled,
                    tcp,
                    binding_port: Some(port),
                    editor: None,
                },
            );
            crate::language::Text {
                key: if enabled {
                    "server.network.enabled"
                } else {
                    "server.network.disabled"
                },
                args: json!({"host":host,"target":target,"port":port.to_string()}),
            }
        }
        _ => bail!(crate::language::Msg("server.gateway.route_action")),
    };
    routes::apply(root, &all).await?;
    write_atomic(&root.join("routes.json"), serde_json::to_vec(&all)?, 0o600)?;
    routes::firewall::prune(std::path::Path::new("/etc/arivo"), &all).await;
    Ok(json!({"summary":summary.to_string(),"labels":{"summary":summary},"host":host}))
}

/// Management revocation parks the rule. A different container reusing the
/// old name cannot reactivate it, even after a later explicit grant.
pub async fn park(root: &Path, target: &str) -> Result<()> {
    let mut all = routes::list(root)?;
    let names = all
        .iter()
        .filter(|(k, r)| {
            custom(r)
                && *k == &r.host
                && r.instance
                    .split_once(':')
                    .is_some_and(|(_, id)| id == target)
        })
        .map(|(k, _)| k.clone())
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Ok(());
    }
    for host in names {
        let mut r = all.remove(&host).unwrap();
        r.enabled = false;
        all.insert(key(&host, false), r);
    }
    routes::apply(root, &all).await?;
    write_atomic(&root.join("routes.json"), serde_json::to_vec(&all)?, 0o600)?;
    routes::firewall::prune(Path::new("/etc/arivo"), &all).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_domain_reservations_follow_enabled_rules_without_sharing_destinations() {
        use crate::node_routes::{Kind, tests::example};
        let mut offline = example(Kind::Sni, "vpn.test", "", 9443, 0);
        offline.enabled = false;
        let mut parked = example(Kind::Sni, "parked.test", "", 9443, 0);
        parked.enabled = false;
        parked.editor.as_mut().unwrap().spec.enabled = false;
        let routes = BTreeMap::from([
            ("a".into(), example(Kind::Http, "one.test", "/", 8080, 0)),
            ("b".into(), example(Kind::Http, "one.test", "/api", 8081, 0)),
            (
                "c".into(),
                example(Kind::Http, "other.test", "/ws", 8082, 0),
            ),
            ("d".into(), example(Kind::Dashboard, "dash.test", "", 0, 0)),
            ("e".into(), example(Kind::Reality, "site.test", "", 9443, 0)),
            ("f".into(), example(Kind::Udp, "", "", 8083, 8443)),
            ("g".into(), parked),
            ("h".into(), offline),
        ]);
        assert_eq!(
            route_domains(&routes),
            BTreeMap::from([
                ("one.test", "host"),
                ("other.test", "path"),
                ("vpn.test", "host"),
                ("site.test", "host"),
                ("dash.test", "host"),
            ])
        );
        assert!(describe(&routes).is_empty());
    }

    #[tokio::test]
    async fn stale_delete_cannot_remove_a_reassigned_or_parked_route() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let host = "app.test";
        let item = Route {
            host: host.into(),
            target: "127.0.0.1:8000".into(),
            instance: "@http:docker:api".into(),
            binding_port: Some(8000),
            editor: None,
            tcp: false,
            external: false,
            enabled: false,
            redirect_to: None,
            paths: BTreeMap::new(),
        };
        let file = root.join("routes.json");
        let initial = BTreeMap::from([(key(host, false), item)]);
        write_atomic(&file, serde_json::to_vec(&initial)?, 0o600)?;
        for (field, stale) in [
            ("kind", json!("tcp")),
            ("target", json!("docker:other")),
            ("port", json!(8080)),
            ("enabled", json!(true)),
        ] {
            let mut expected =
                json!({"kind":"http","target":"docker:api","port":8000,"enabled":false});
            expected[field] = stale;
            let err = dispatch(
                root,
                "route-delete",
                &json!({"host":host,"expected":expected}),
            )
            .await
            .unwrap_err();
            assert!(err.to_string().contains("The route changed"), "{err}");
            for (tag, label) in [
                ("de", "Die Route wurde geändert"),
                ("ru", "Маршрут изменился"),
            ] {
                let view = crate::language::resolve("panel", tag)
                    .scope(async { err.to_string() })
                    .await;
                assert!(view.contains(label));
            }
            assert_eq!(routes::list(root)?, initial);
        }
        Ok(())
    }

    #[test]
    fn compose_tcp_declarations_accept_both_spellings_without_opening_other_ports() -> Result<()> {
        let mut item = json!({"State":{"Running":true},
          "HostConfig":{"NetworkMode":"bridge","Privileged":false},
          "Config":{"ExposedPorts":{"8090":{},"8091/tcp":{},"8092/udp":{}}},
          "NetworkSettings":{"Ports":{"8090/tcp":null,"8091/tcp":null,"8092/udp":null},
            "Networks":{"compose":{"IPAddress":"172.23.0.2","Gateway":"172.23.0.1"}}}});
        for port in [8090, 8091] {
            assert_eq!(container_address(&item, port)?.port(), port);
        }
        for port in [8092, 8093] {
            assert!(container_address(&item, port).is_err());
        }
        for key in ["8090", "8090/tcp"] {
            for loc in [["NetworkSettings", "Ports"], ["HostConfig", "PortBindings"]] {
                let mut other = item.clone();
                other[loc[0]][loc[1]][key] = json!([{"HostIp":"0.0.0.0","HostPort":"19000"}]);
                assert!(container_address(&other, 8090).is_err());
            }
        }
        item["HostConfig"]["PublishAllPorts"] = json!(true);
        assert!(container_address(&item, 8090).is_err());
        Ok(())
    }

    #[test]
    fn a_container_route_requires_an_isolated_unpublished_declared_service() -> Result<()> {
        let isolated = json!({"State":{"Running":true}, "Config":{"ExposedPorts":{"8080/tcp":{}}},
            "HostConfig":{"NetworkMode":"bridge","Privileged":false},
            "NetworkSettings":{"Networks":{"test":{"IPAddress":"172.17.0.7","Gateway":"172.17.0.1"}}}});
        assert_eq!(
            container_address(&isolated, 8080)?.to_string(),
            "172.17.0.7:8080"
        );
        assert!(container_address(&isolated, 8090).is_err());
        for (field, value) in [
            ("/State/Running", json!(false)),
            ("/HostConfig/Privileged", json!(true)),
            ("/HostConfig/NetworkMode", json!("host")),
            ("/HostConfig/NetworkMode", json!("container:gateway")),
            (
                "/NetworkSettings/Networks/test/IPAddress",
                json!("172.17.0.1"),
            ),
            ("/NetworkSettings/Networks/test/IPAddress", json!("::1")),
            (
                "/NetworkSettings/Networks/test/IPAddress",
                json!("169.254.169.254"),
            ),
            (
                "/NetworkSettings/Networks/test/IPAddress",
                json!("127.0.0.1"),
            ),
            (
                "/NetworkSettings/Networks/test/IPAddress",
                json!("203.0.113.1"),
            ),
        ] {
            let mut item = isolated.clone();
            *item.pointer_mut(field).unwrap() = value;
            assert!(container_address(&item, 8080).is_err(), "{field}");
        }
        let mut published = isolated;
        published["NetworkSettings"]["Ports"] = json!({"8080/tcp":[{"HostIp":"0.0.0.0"}]});
        assert!(container_address(&published, 8080).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn private_targets_forbidden_names_and_stopped_workloads_are_not_routed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for port in [0, 22, 2375, 2376, 8731, 28731, 28732] {
            assert!(validate_port(port).is_err());
        }
        for port in [22, 2019, 5432, 6379] {
            assert!(systemd_endpoint("sample.service", port).await.is_err());
        }
        for raw in [
            "*.example.org",
            "::1",
            "router.example.org:443",
            "invalid",
            "bad/host.test",
        ] {
            assert!(name(raw).is_err());
        }
        let cfg = serde_json::from_value(
            json!({"project":"app","instance":"prod","method":"docker","direct":true,"port":80,"source":"app:one"}),
        )?;
        let mut it = Deployment {
            config: cfg,
            runtime: Default::default(),
        };
        it.runtime.endpoint = Some("127.0.0.1:18080".into());
        assert!(
            resolve(dir.path(), "app:prod", 80, Some(&it))
                .await
                .is_err()
        );
        it.runtime.running = true;
        for template in ["adminer", "adguard-home", "headscale"] {
            it.config.template = template.into();
            assert!(
                resolve(dir.path(), "app:prod", 80, Some(&it))
                    .await
                    .is_err()
            );
        }
        it.config.template.clear();
        it.runtime
            .tcp_targets
            .insert(9443, "172.19.0.3:9443".into());
        assert_eq!(
            resolve(dir.path(), "app:prod", 9443, Some(&it))
                .await?
                .to_string(),
            "172.19.0.3:9443"
        );
        assert!(
            resolve(dir.path(), "app:prod", 9444, Some(&it))
                .await
                .is_err()
        );
        it.runtime.tcp_targets.insert(9443, "127.0.0.1:9443".into());
        assert!(
            resolve(dir.path(), "app:prod", 9443, Some(&it))
                .await
                .is_err()
        );
        assert_eq!(
            resolve(dir.path(), "app:prod", 80, Some(&it))
                .await?
                .to_string(),
            "127.0.0.1:18080"
        );
        it.runtime.endpoint = Some("172.17.0.3:18080".into());
        assert!(
            resolve(dir.path(), "app:prod", 80, Some(&it))
                .await
                .is_err()
        );
        let route = Route {
            host: "app.example.org".into(),
            instance: "@tcp:app:prod".into(),
            target: "127.0.0.1:18080".into(),
            paths: BTreeMap::new(),
            redirect_to: None,
            binding_port: Some(80),
            editor: None,
            tcp: true,
            enabled: false,
            external: false,
        };
        let mut routes = BTreeMap::from([(route.host.clone(), route.clone())]);
        let msg = conflicts(&routes, "APP.EXAMPLE.Org.", "other:prod")
            .unwrap_err()
            .to_string();
        assert!(msg.contains("app:prod") && msg.contains("SNI"));
        routes.clear();
        routes.insert(key(&route.host, false), route);
        conflicts(&routes, "APP.EXAMPLE.ORG.", "other:prod")?;
        assert_eq!(describe(&routes)[0]["enabled"], false);
        Ok(())
    }
}
