//! Only validated addresses, DNS names and path segments reach the File Provider.
//! The private API is also a generation marker: verify the entire @file namespace.
use super::*;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::net::{IpAddr, TcpListener, UdpSocket};

pub(super) struct Settings {
    pub dir: PathBuf,
    pub preview: bool,
    pub ip: Option<IpAddr>,
    pub ports: (u16, u16),
    pub bridge: SocketAddr,
    pub secret: String,
    pub probe: String,
}

pub(super) struct Config {
    pub startup: Value,
    pub rules: Value,
    pub assets: BTreeMap<String, Vec<u8>>,
    pub leaves: BTreeMap<String, Vec<u8>>,
}

impl Config {
    pub fn render(all: &Routes, certs: &Certificates, settings: &Settings) -> Result<Self> {
        let (http, https) = settings.ports;
        // The atomic file already includes all routers and certificates. A
        // throttle on the first event can expose Traefik's generated certificate
        // before the file provider has installed the per-host TLS rules.
        let mut config = Self {
            startup: json!({
                "global":{"sendAnonymousUsage":false, "checkNewVersion":false},
                "log":{"level":"ERROR"},
                "entryPoints":{"control":{"address":format!("127.0.0.1:{API_PORT}")}},
                "api":{"dashboard":false,"insecure":false},
                "providers":{"file":{"directory":settings.dir.join("rules"),"watch":true},
                             "providersThrottleDuration":"0s"}
            }),
            // The File Provider rejects empty maps of named objects. With only
            // SNI passthrough left, HTTP has just the private control router.
            rules: json!({"http":{"routers":{}},"tls":{}}),
            assets: BTreeMap::new(),
            leaves: BTreeMap::new(),
        };
        let mut sites = false;
        for (index, route) in all
            .values()
            .filter(|r| r.enabled && !r.external)
            .enumerate()
        {
            let name = format!("r{index}");
            let addr = upstream(&route.target)?;
            if let Some(number) = route.host.strip_prefix(':') {
                let port = number.parse::<u16>()?;
                check_port(port)?;
                ensure!(
                    !route.tcp
                        && route.instance != "@panel"
                        && route.redirect_to.is_none()
                        && number == port.to_string()
                        && ![API_PORT, bridge::PORT, http, https].contains(&port),
                    crate::language::Msg("server.gateway.http_publish")
                );
                let entry = format!("port{port}");
                config.startup["entryPoints"][&entry] = json!({"address":route.host});
                config.application(route, &entry, "PathPrefix(`/`)", None, settings)?;
                continue;
            }

            let host = hostname(&route.host)?;
            sites = true;
            if route.tcp {
                ensure!(
                    route.redirect_to.is_none()
                        && route.paths.is_empty()
                        && route.instance != "@panel",
                    crate::language::Msg("server.gateway.tcp_http")
                );
                config.rules["tcp"]["services"][&name] =
                    json!({"loadBalancer":{"servers":[{"address":addr}]}});
                config.rules["tcp"]["routers"][&name] = json!({
                    "entryPoints":["secure"], "service":name,
                    "rule":format!("HostSNI(`{host}`)"), "tls":{"passthrough":true}
                });
                continue;
            }

            let tls = if let Some((cert, key)) = certs.get(host) {
                config.certificate(host, cert, key, &settings.dir)?;
                if !host.ends_with(".test") && !settings.preview {
                    config.bridge(settings, "transfer-check", "transferred");
                    config.rules["http"]["routers"][format!("transfer-{name}")] = json!({
                         "entryPoints":["web"], "service":"bridge", "middlewares":["transfer-check"],
                         "rule":format!("Host(`{host}`) && PathPrefix(`{}`)",bridge::CHALLENGE)
                    });
                }
                json!({})
            } else {
                ensure!(
                    !host.ends_with(".test"),
                    crate::language::Text {
                        key: "server.checks.local_cert",
                        args: serde_json::json!({"host": host.to_string()})
                    }
                );
                if settings.preview {
                    json!({})
                } else {
                    json!({"certResolver":"arivo"})
                }
            };
            let rule = format!("Host(`{host}`)");
            let destination = if let Some(primary) = &route.redirect_to {
                hostname(primary)?;
                ensure!(
                    host != primary
                        && all
                            .get(primary)
                            .is_some_and(|p| p.instance == route.instance
                                && p.enabled
                                && !p.external
                                && !p.tcp
                                && p.redirect_to.is_none()
                                && p.host == *primary),
                    crate::language::Msg("server.gateway.primary")
                );
                primary
            } else {
                host
            };
            let kind = if route.instance == "@panel" && route.redirect_to.is_some() {
                "navigation"
            } else {
                "redirect"
            };
            let middleware = format!("redirect-{name}");
            config.bridge(settings, &middleware, &format!("{kind}:{destination}"));
            config.rules["http"]["routers"][router_name(route, "web", "")] = json!({
                "entryPoints":["web"], "rule":rule, "service":"bridge", "middlewares":[middleware]
            });
            if route.redirect_to.is_some() {
                config.rules["http"]["routers"][router_name(route, "secure", "")] = json!({
                    "entryPoints":["secure"], "rule":rule, "service":"bridge",
                    "middlewares":[middleware], "tls":tls
                });
            } else {
                config.application(route, "secure", &rule, Some(&tls), settings)?;
            }
        }
        if sites {
            ensure!(
                ![http, https]
                    .iter()
                    .any(|p| [API_PORT, bridge::PORT].contains(p)),
                crate::language::Msg("server.gateway.traefik_ports")
            );
            config.startup["entryPoints"]["web"] = json!({"address":format!(":{http}")});
            config.startup["entryPoints"]["secure"] =
                json!({"address":format!(":{https}"), "http3":{"advertisedPort":443}});
            config.rules["tls"]["options"]["default"] = json!({"sniStrict":true});
            if let Some(ip) = settings.ip {
                config.bridge(settings, "challenge", "challenge");
                config.rules["http"]["routers"]["challenge"] = json!({
                    "entryPoints":["web"], "service":"bridge", "middlewares":["challenge"],
                    "rule":format!("Host(`{ip}`) && PathPrefix(`{}`)",bridge::CHALLENGE)
                });
            }
            if !settings.preview {
                config.acme(&settings.dir)?;
            }
        }
        if settings.preview {
            config.isolate()?;
        }
        config.mark(&settings.probe)?;
        Ok(config)
    }

    fn bridge(&mut self, settings: &Settings, name: &str, action: &str) {
        self.rules["http"]["services"]["bridge"] = json!({
            "loadBalancer":{"servers":[{"url":format!("http://{}",settings.bridge)}]}
        });
        self.rules["http"]["middlewares"][name] = json!({"headers":{"customRequestHeaders":{
            "X-Arivo-Bridge":settings.secret, "X-Arivo-Action":action, "Cookie":"", "Authorization":""
        }}});
    }

    fn application(
        &mut self,
        route: &Route,
        entry: &str,
        rule: &str,
        tls: Option<&Value>,
        settings: &Settings,
    ) -> Result<()> {
        let app = route.instance != "@panel";
        self.rules["http"]["middlewares"]["strip"] = json!({"headers":{"customRequestHeaders":{
            "X-Arivo-Bridge":"", "X-Arivo-Action":""
        }}});
        if app {
            // Never put credentials in the ForwardAuth URL. Auth removes the
            // private headers and the final strip also covers the panel and
            // client-supplied values, independently of cookie processing.
            self.rules["http"]["middlewares"]["authenticate"] = json!({"headers":{"customRequestHeaders":{
                "X-Arivo-Bridge":settings.secret, "X-Arivo-Action":""
            }}});
            self.rules["http"]["middlewares"]["cookies"] = json!({"forwardAuth":{
                "address":format!("http://{}/cookies",settings.bridge),
                "authRequestHeaders":["Cookie","X-Arivo-Bridge"],
                "authResponseHeaders":["Cookie","X-Arivo-Bridge","X-Arivo-Action"],
                "trustForwardHeader":false, "forwardBody":false
            }});
        }
        // The target receives the original path. Explicit priorities keep nested
        // prefixes in order regardless of Traefik's rule length heuristics.
        let targets = std::iter::once(("", &route.target))
            .chain(route.paths.iter().map(|(p, a)| (p.as_str(), a)));
        for (path, target) in targets {
            let addr = upstream(target)?;
            let id = router_name(route, entry, path);
            let predicate = if path.is_empty() {
                rule.to_string()
            } else {
                crate::deploy::validate_prefix(path)?;
                format!("{rule} && (Path(`{path}`) || PathPrefix(`{path}/`))")
            };
            let mut router = json!({"entryPoints":[entry], "rule":predicate,"priority":1 + path.len(), "service":id});
            router["middlewares"] = if app {
                json!(["authenticate", "cookies", "strip"])
            } else {
                json!(["strip"])
            };
            if let Some(tls) = tls {
                router["tls"] = tls.clone();
            }
            self.rules["http"]["routers"][&id] = router;
            self.rules["http"]["services"][&id] = json!({"loadBalancer":{
                "servers":[{"url":format!("http://{addr}")}]
            }});
        }
        Ok(())
    }

    fn certificate(&mut self, host: &str, cert: &Path, key: &Path, dir: &Path) -> Result<()> {
        let chain = fs::read(cert).map_err(|e| {
            crate::language::Text {
                key: "server.network.certificate",
                args: serde_json::json!({"host":host}),
            }
            .because(e)
        })?;
        let private = fs::read(key).map_err(|e| {
            crate::language::Text {
                key: "server.network.key",
                args: serde_json::json!({"host":host}),
            }
            .because(e)
        })?;
        let leaf = CertificateDer::from_pem_slice(&chain)
            .map_err(|e| crate::language::Msg("server.gateway.bad_cert").because(e))?;
        let material = PrivateKeyDer::from_pem_slice(&private)
            .map_err(|e| crate::language::Msg("server.gateway.bad_cert_key").because(e))?;
        let signer = rustls::crypto::ring::sign::any_supported_type(&material)
            .map_err(|e| crate::language::Msg("server.gateway.cert_key").because(e))?;
        rustls::sign::CertifiedKey::new(vec![leaf.clone()], signer)
            .keys_match()
            .map_err(|e| crate::language::Msg("server.gateway.cert_pair").because(e))?;
        self.leaves.insert(host.to_owned(), leaf.to_vec());
        let hash = digest(&chain);
        let crt = format!("{hash}.crt");
        let key = format!("{hash}.key");
        if self.assets.insert(crt.clone(), chain).is_none() {
            self.assets.insert(key.clone(), private);
            let files = self.rules["tls"]
                .as_object_mut()
                .ok_or(crate::language::Msg("server.gateway.tls_config"))?
                .entry("certificates")
                .or_insert_with(|| json!([]));
            files
                .as_array_mut()
                .ok_or(crate::language::Msg("server.gateway.cert_list"))?
                .push(json!({
                    "certFile":dir.join("tls").join(crt), "keyFile":dir.join("tls").join(key)
                }));
        }
        Ok(())
    }

    fn acme(&mut self, dir: &Path) -> Result<()> {
        let mut acme = json!({"storage":ACME,"tlsChallenge":{}});
        if let Ok(server) = std::env::var("ARIVO_TRAEFIK_CA_SERVER") {
            ensure!(
                url::Url::parse(&server)?.scheme() == "https",
                crate::language::Msg("server.gateway.acme_https")
            );
            acme["caServer"] = json!(server);
            if let Some(ca) = std::env::var_os("ARIVO_TRAEFIK_CA_CERT") {
                let pem = fs::read(ca)?;
                CertificateDer::from_pem_slice(&pem)
                    .map_err(|e| crate::language::Msg("server.gateway.bad_ca").because(e))?;
                let name = format!("{}.ca", digest(&pem));
                acme["caCertificates"] = json!([dir.join("tls").join(&name)]);
                self.assets.insert(name, pem);
            }
        }
        self.startup["certificatesResolvers"]["arivo"]["acme"] = acme;
        Ok(())
    }

    fn mark(&mut self, probe: &str) -> Result<()> {
        let name = format!(
            "control-{}",
            &digest(serde_json::to_vec(&self.rules)?)[..24]
        );
        self.rules["http"]["routers"][name] = json!({
            "entryPoints":["control"], "service":"api@internal",
            "rule":format!("Path(`/api/rawdata`) && Header(`X-Arivo-Probe`,`{probe}`)")
        });
        Ok(())
    }

    fn isolate(&mut self) -> Result<()> {
        // Reserve all ports simultaneously, including the HTTP/3 UDP socket.
        let mut sockets = Vec::new();
        let mut udp = None;
        for (name, entry) in self.startup["entryPoints"]
            .as_object_mut()
            .ok_or(crate::language::Msg("server.gateway.listeners"))?
        {
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let address = socket.local_addr()?;
            if name == "secure" {
                udp = Some(UdpSocket::bind(address)?);
                entry["http3"]["advertisedPort"] = json!(address.port());
            }
            entry["address"] = json!(address);
            sockets.push(socket);
        }
        drop(udp);
        Ok(())
    }
}

pub(super) fn accepted(expected: &Value, actual: &Value) -> Result<()> {
    for (protocol, section, raw) in [
        ("http", "routers", "routers"),
        ("http", "services", "services"),
        ("http", "middlewares", "middlewares"),
        ("tcp", "routers", "tcpRouters"),
        ("tcp", "services", "tcpServices"),
        ("tcp", "middlewares", "tcpMiddlewares"),
        ("udp", "routers", "udpRouters"),
        ("udp", "services", "udpServices"),
    ] {
        let declared = expected[protocol][section].as_object();
        let running = actual[raw].as_object();
        ensure!(
            declared.map_or(0, |v| v.len())
                == running.map_or(0, |v| v.keys().filter(|k| k.ends_with("@file")).count()),
            crate::language::Text {
                key: "server.checks.full_set",
                args: serde_json::json!({"raw": raw.to_string()})
            }
        );
        for (id, spec) in declared.into_iter().flatten() {
            let item = &actual[raw][format!("{id}@file")];
            ensure!(
                item["status"] == "enabled" && item.get("error").is_none(),
                crate::language::Text {
                    key: "server.checks.object",
                    args: serde_json::json!({"raw": raw.to_string(),"id": id.to_string()})
                }
            );
            if section == "routers" {
                for key in ["entryPoints", "rule", "service", "tls"] {
                    ensure!(
                        item[key] == spec[key],
                        crate::language::Text {
                            key: "server.checks.field",
                            args: serde_json::json!({"key": key.to_string(),"raw": raw.to_string(),"id": id.to_string()})
                        }
                    );
                }
                if let Some(priority) = spec.get("priority") {
                    ensure!(
                        item["priority"] == *priority,
                        crate::language::Text {
                            key: "server.checks.priority",
                            args: serde_json::json!({"id": id.to_string()})
                        }
                    );
                }
                let middleware = spec["middlewares"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| format!("{}@file", m.as_str().unwrap_or_default()))
                    .collect::<Vec<_>>();
                ensure!(
                    item["middlewares"]
                        .as_array()
                        .map_or(middleware.is_empty(), |v| v == &middleware),
                    crate::language::Text {
                        key: "server.checks.handlers",
                        args: serde_json::json!({"id": id.to_string()})
                    }
                );
            } else if section == "services" {
                ensure!(
                    item["loadBalancer"]["servers"] == spec["loadBalancer"]["servers"],
                    crate::language::Text {
                        key: "server.checks.address",
                        args: serde_json::json!({"id": id.to_string()})
                    }
                );
            } else if let Some(auth) = spec.get("forwardAuth") {
                for key in ["address", "authRequestHeaders", "authResponseHeaders"] {
                    ensure!(
                        auth[key] == item["forwardAuth"][key],
                        crate::language::Msg("server.gateway.cookie_update")
                    );
                }
            } else {
                ensure!(
                    item["headers"]["customRequestHeaders"]
                        == spec["headers"]["customRequestHeaders"],
                    crate::language::Text {
                        key: "server.checks.handler",
                        args: serde_json::json!({"id": id.to_string()})
                    }
                );
            }
        }
    }
    Ok(())
}
